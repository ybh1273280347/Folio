//! Native GPUI interactive knowledge graph canvas: state, camera/physics animation,
//! filtering, hit-testing, and pointer interactions.

mod controls;
mod geometry;
mod labels;
mod render;
use labels::GraphLabelCache;

use geometry::{
    Camera, EdgeScreenCurve, GraphDotGridCache, compute_edge_screen_curve,
    edge_coarse_hit_possible, fnv_hash, mix_color, point_to_cubic_bezier_dist_sq,
    segment_intersects_rect, with_alpha,
};

use folio_graph::{
    GraphColorMode, GraphEdgeKind, GraphFilter, GraphNode, GraphNodeKind, GraphSimulation,
    GraphSnapshot, VisibleGraph, canonical_key,
};
use crate::{
    files,
    i18n::graph as i18n_graph,
    markdown::links::format_root_link_url,
    theme::{Palette, palette as active_palette},
    ui::{
        FolioContextMenuExt, FolioMenuItem, RADIUS, SPACING, SharedSelectionIndicator, TAG_COLORS,
        ToggleSwitch, toggle_switch_colors,
    },
};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::Path,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const GRAPH_MIN_ZOOM: f32 = 0.14;
const GRAPH_MAX_ZOOM: f32 = 3.2;
const ZOOM_STEP: f32 = 1.18;
const WHEEL_ZOOM_STEP: f32 = 1.10;
const EDGE_HIT_DISTANCE_PX: f32 = 7.5;

// Restrained, theme-harmonized categorical colors for folder clustering.
const FOLDER_COLORS_LIGHT: &[u32] = &[
    0xc26547, // terracotta
    0x3b729f, // slate blue
    0x2f8569, // sage green
    0x845ec2, // muted plum
    0xb87b28, // warm ochre
    0x2c8299, // ocean teal
    0xa84b6f, // dusty rose
    0x5d6e7e, // cool slate
];

const FOLDER_COLORS_DARK: &[u32] = &[
    0xe08669,
    0x66a3d2,
    0x55b896,
    0xa989e2,
    0xd89f4e,
    0x56b2ca,
    0xd27598,
    0x8899aa,
];

#[derive(Clone, Debug)]
pub enum GraphPaneEvent {
    OpenFile {
        rel_path: String,
        split: bool,
    },
    OpenSourceLocation {
        source_rel: String,
        label: String,
        line: Option<usize>,
        node_id: Option<String>,
        split: bool,
    },
    CreateMarkdown {
        rel_path: String,
    },
    AppendLink {
        source_rel: String,
        target_rel: String,
        target_title: String,
    },
    CopyLink {
        markdown_link: String,
        title: String,
    },
    RevealInTree {
        rel_path: String,
    },
    RefreshRequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GraphRelationFilter {
    All,
    Connected,
    Orphans,
}

#[derive(Clone, Debug)]
enum DragMode {
    None,
    Panning {
        button: MouseButton,
        last_screen: Point<Pixels>,
        moved: bool,
    },
    DraggingNode {
        node_idx: usize,
        start_screen: Point<Pixels>,
        moved: bool,
    },
}

#[derive(Clone, Debug)]
struct CameraLerp {
    target_pan_x: f32,
    target_pan_y: f32,
    target_zoom: f32,
}


pub struct GraphPane {
    local_mode: bool,
    snapshot: Arc<GraphSnapshot>,
    filter: GraphFilter,
    visible: Arc<VisibleGraph>,
    sim: GraphSimulation,
    camera: Camera,
    camera_lerp: Option<CameraLerp>,
    needs_initial_fit: bool,
    user_camera_touched: bool,
    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    dot_grid_cache: Rc<RefCell<GraphDotGridCache>>,
    label_cache: Rc<RefCell<GraphLabelCache>>,
    hovered_node: Option<usize>,
    hovered_edge: Option<usize>,
    edge_badge_shown: Option<usize>,
    edge_badge_display: Option<usize>,
    edge_badge_clock: crate::ui::HoverIntentClock,
    edge_badge_warm_until: Option<Instant>,
    edge_badge_presence: std::cell::RefCell<crate::ui::MotionPresence>,
    selected_node: Option<usize>,
    linking_from: Option<usize>,
    linking_cursor: Point<Pixels>,
    active_doc_path: String,
    drag_mode: DragMode,
    space_pressed: bool,
    last_click: Option<(usize, Instant)>,
    search_input: Entity<InputState>,
    search_cycle: usize,
    view_settings_open: bool,
    relation_selection: SharedSelectionIndicator<GraphRelationFilter>,
    color_selection: SharedSelectionIndicator<GraphColorMode>,
    focus_handle: FocusHandle,
    anim_running: bool,
    _anim_task: Task<()>,
    layout_epoch: u64,
    _warmup_task: Task<()>,
}

impl EventEmitter<GraphPaneEvent> for GraphPane {}

impl Focusable for GraphPane {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl GraphPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(false, window, cx)
    }

    pub fn new_local(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(true, window, cx)
    }

    fn build(local_mode: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_graph::SEARCH_PLACEHOLDER.get())
        });
        cx.subscribe_in(
            &search_input,
            window,
            |pane, input, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    pane.set_search_query(query, cx);
                }
                InputEvent::PressEnter { .. } => {
                    pane.cycle_search_focus(cx);
                }
                _ => {}
            },
        )
        .detach();

        let snapshot = Arc::new(GraphSnapshot::default());
        let filter = GraphFilter::default();
        let visible = Arc::new(snapshot.compute_visible(&filter));
        let sim = GraphSimulation::new(&snapshot, &visible, filter.color_mode);

        Self {
            local_mode,
            snapshot,
            filter,
            visible,
            sim,
            camera: Camera::default(),
            camera_lerp: None,
            needs_initial_fit: true,
            user_camera_touched: false,
            viewport_bounds: Rc::new(Cell::new(Bounds::default())),
            dot_grid_cache: Rc::new(RefCell::new(GraphDotGridCache::default())),
            label_cache: Rc::new(RefCell::new(GraphLabelCache::default())),
            hovered_node: None,
            hovered_edge: None,
            edge_badge_shown: None,
            edge_badge_display: None,
            edge_badge_clock: crate::ui::HoverIntentClock::new(),
            edge_badge_warm_until: None,
            edge_badge_presence: std::cell::RefCell::new(crate::ui::MotionPresence::default()),
            selected_node: None,
            linking_from: None,
            linking_cursor: Point::default(),
            active_doc_path: String::new(),
            drag_mode: DragMode::None,
            space_pressed: false,
            last_click: None,
            search_input,
            search_cycle: 0,
            view_settings_open: false,
            relation_selection: SharedSelectionIndicator::default(),
            color_selection: SharedSelectionIndicator::default(),
            focus_handle: cx.focus_handle(),
            anim_running: false,
            _anim_task: Task::ready(()),
            layout_epoch: 0,
            _warmup_task: Task::ready(()),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_graph::SEARCH_PLACEHOLDER.get(), window, cx);
        });
    }

    pub fn focus_depth(&self) -> u8 {
        self.filter.focus_depth
    }

    pub fn set_focus_depth(&mut self, depth: u8, cx: &mut Context<Self>) {
        let next = depth.clamp(1, 2);
        if self.filter.focus_depth == next {
            return;
        }
        self.filter.focus_depth = next;
        self.visible = Arc::new(self.snapshot.compute_visible(&self.filter));
        self.apply_layout_for_mode(false, cx);
        cx.notify();
    }

    pub fn has_local_target(&self) -> bool {
        self.visible.focus_center.is_some()
    }

    pub fn set_active_document(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        let changed = self.active_doc_path != rel_path;
        if changed {
            self.active_doc_path = rel_path.to_owned();
        }
        if self.local_mode {
            let next_center = (!rel_path.is_empty()).then(|| canonical_key(rel_path));
            if changed || self.filter.focus_center != next_center {
                self.filter.focus_center = next_center;
                self.selected_node = None;
                self.hovered_node = None;
                self.hovered_edge = None;
                self.linking_from = None;
                self.drag_mode = DragMode::None;
                self.last_click = None;
                self.visible = Arc::new(self.snapshot.compute_visible(&self.filter));
                self.apply_layout_for_mode(false, cx);
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub fn set_snapshot(
        &mut self,
        snapshot: Arc<GraphSnapshot>,
        reset_fit: bool,
        cx: &mut Context<Self>,
    ) {
        let prev = std::mem::replace(&mut self.snapshot, snapshot);
        let selected_id = self
            .selected_node
            .and_then(|idx| prev.nodes.get(idx).map(|n| n.id.clone()));
        let hovered_id = self
            .hovered_node
            .and_then(|idx| prev.nodes.get(idx).map(|n| n.id.clone()));

        if self.local_mode {
            self.filter.focus_center = (!self.active_doc_path.is_empty())
                .then(|| canonical_key(&self.active_doc_path));
        } else if let Some(center_id) = &self.filter.focus_center
            && self.snapshot.node_index(center_id).is_none()
        {
            self.filter.focus_center = None;
        }

        self.visible = Arc::new(self.snapshot.compute_visible(&self.filter));
        self.layout_epoch = self.layout_epoch.wrapping_add(1);
        let needs_bg_warmup = if self.local_mode {
            self.sim.apply_radial_ego_layout(&self.snapshot, &self.visible);
            false
        } else {
            self.sim.sync_snapshot(
                &prev,
                &self.snapshot,
                &self.visible,
                self.filter.color_mode,
            )
        };

        self.selected_node = selected_id.and_then(|id| self.snapshot.node_index(&id));
        self.hovered_node = hovered_id.and_then(|id| self.snapshot.node_index(&id));
        self.hovered_edge = None;
        self.linking_from = None;
        // An in-progress gesture holds indices from the previous snapshot.
        self.drag_mode = DragMode::None;
        self.last_click = None;
        if reset_fit || prev.nodes.is_empty() || (self.local_mode && !self.user_camera_touched) {
            self.needs_initial_fit = true;
            self.user_camera_touched = false;
        }
        if needs_bg_warmup {
            self.spawn_background_warmup(cx);
        } else {
            self._warmup_task = Task::ready(());
        }
        self.ensure_animating(cx);
        cx.notify();
    }

    pub(super) fn reset_layout(&mut self, cx: &mut Context<Self>) {
        self.layout_epoch = self.layout_epoch.wrapping_add(1);
        self.user_camera_touched = false;
        self.needs_initial_fit = true;
        let needs_bg = self
            .sim
            .reset_positions(&self.snapshot, &self.visible, self.filter.color_mode);
        if needs_bg && !self.local_mode {
            self.spawn_background_warmup(cx);
        } else {
            self._warmup_task = Task::ready(());
        }
        self.ensure_animating(cx);
        cx.notify();
    }

    fn spawn_background_warmup(&mut self, cx: &mut Context<Self>) {
        let epoch = self.layout_epoch;
        let snapshot = self.snapshot.clone();
        let visible = self.visible.clone();
        let color_mode = self.filter.color_mode;
        let mut bg_sim = self.sim.clone();
        let work = cx.background_executor().spawn(async move {
            bg_sim.warmup_steps(
                &snapshot,
                &visible,
                color_mode,
                folio_graph::DEFAULT_WARMUP_STEPS,
            );
            bg_sim
        });
        self._warmup_task = cx.spawn(async move |this, cx| {
            let warmed = work.await;
            let _ = this.update(cx, |pane, cx| {
                if pane.layout_epoch != epoch {
                    return;
                }
                pane.sim = warmed;
                if !pane.user_camera_touched {
                    pane.fit_view(cx);
                }
                pane.ensure_animating(cx);
                cx.notify();
            });
        });
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.layout_epoch = self.layout_epoch.wrapping_add(1);
        self._warmup_task = Task::ready(());
        self.snapshot = Arc::new(GraphSnapshot::default());
        self.visible = Arc::new(VisibleGraph::default());
        self.filter.focus_center = None;
        self.sim = GraphSimulation::new(&self.snapshot, &self.visible, self.filter.color_mode);
        self.hovered_node = None;
        self.hovered_edge = None;
        self.selected_node = None;
        self.linking_from = None;
        self.drag_mode = DragMode::None;
        self.last_click = None;
        self.camera_lerp = None;
        self.needs_initial_fit = true;
        self.user_camera_touched = false;
        cx.notify();
    }

    fn apply_layout_for_mode(&mut self, reheat_global: bool, cx: &mut Context<Self>) {
        if self.local_mode {
            if let Some(center_idx) = self.visible.focus_center {
                self.sim.apply_radial_ego_layout(&self.snapshot, &self.visible);
                if !self.user_camera_touched {
                    self.needs_initial_fit = true;
                } else if !self.needs_initial_fit {
                    // Pan center node to viewport center while preserving user's current zoom.
                    self.center_on_node(center_idx, None, cx);
                }
            }
        } else if reheat_global {
            self.sim.reheat(0.55);
            self.ensure_animating(cx);
        }
    }

    fn set_search_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.filter.search_query = query;
        self.search_cycle = 0;
        self.visible = Arc::new(self.snapshot.compute_visible(&self.filter));
        cx.notify();
    }

    fn cycle_search_focus(&mut self, cx: &mut Context<Self>) {
        if self.visible.ordered_matches.is_empty() {
            return;
        }
        let idx = self.visible.ordered_matches[self.search_cycle % self.visible.ordered_matches.len()];
        self.search_cycle = (self.search_cycle + 1) % self.visible.ordered_matches.len();
        self.selected_node = Some(idx);
        self.center_on_node(idx, None, cx);
    }

    fn focus_local_neighborhood(&mut self, node_idx: usize, depth: u8, cx: &mut Context<Self>) {
        let Some(node) = self.snapshot.nodes.get(node_idx) else {
            return;
        };
        self.filter.only_orphans = false;
        self.filter.only_connected = false;
        self.filter.focus_center = Some(node.id.clone());
        self.filter.focus_depth = depth.clamp(1, 2);
        self.selected_node = Some(node_idx);
        self.hovered_edge = None;
        self.visible = Arc::new(self.snapshot.compute_visible(&self.filter));
        self.sim.reheat(0.55);
        self.center_on_node(node_idx, None, cx);
        self.ensure_animating(cx);
        cx.notify();
    }

    fn clear_local_focus(&mut self, cx: &mut Context<Self>) {
        if self.filter.focus_center.is_none() {
            return;
        }
        self.filter.focus_center = None;
        self.hovered_edge = None;
        self.visible = Arc::new(self.snapshot.compute_visible(&self.filter));
        self.sim.reheat(0.45);
        self.ensure_animating(cx);
        cx.notify();
    }

    fn center_on_node(&mut self, node_idx: usize, target_zoom: Option<f32>, cx: &mut Context<Self>) {
        let Some(&(wx, wy)) = self.sim.positions.get(node_idx) else {
            return;
        };
        let viewport = self.viewport_bounds.get();
        let vw = f32::from(viewport.size.width);
        let vh = f32::from(viewport.size.height);
        if vw <= 10.0 || vh <= 10.0 {
            return;
        }
        let zoom = target_zoom
            .unwrap_or(self.camera.zoom)
            .clamp(GRAPH_MIN_ZOOM, GRAPH_MAX_ZOOM);
        self.camera_lerp = Some(CameraLerp {
            target_pan_x: vw * 0.5 - wx * zoom,
            target_pan_y: vh * 0.5 - wy * zoom,
            target_zoom: zoom,
        });
        self.ensure_animating(cx);
        cx.notify();
    }

    fn relation_filter(&self) -> GraphRelationFilter {
        if self.filter.only_connected {
            GraphRelationFilter::Connected
        } else if self.filter.only_orphans {
            GraphRelationFilter::Orphans
        } else {
            GraphRelationFilter::All
        }
    }

    fn has_custom_view_settings(&self) -> bool {
        let default = GraphFilter::default();
        self.filter.show_canvas != default.show_canvas
            || self.filter.show_unresolved != default.show_unresolved
            || self.filter.show_attachments != default.show_attachments
            || self.filter.only_orphans != default.only_orphans
            || self.filter.only_connected != default.only_connected
            || self.filter.color_mode != default.color_mode
    }

    fn set_relation_filter(&mut self, mode: GraphRelationFilter, cx: &mut Context<Self>) {
        if self.relation_filter() == mode {
            return;
        }
        match mode {
            GraphRelationFilter::All => {
                self.filter.only_connected = false;
                self.filter.only_orphans = false;
            }
            GraphRelationFilter::Connected => {
                self.filter.only_connected = true;
                self.filter.only_orphans = false;
                self.filter.focus_center = None;
            }
            GraphRelationFilter::Orphans => {
                self.filter.only_orphans = true;
                self.filter.only_connected = false;
                self.filter.focus_center = None;
            }
        }
        self.apply_filter_change(true, cx);
    }

    fn set_color_mode(&mut self, mode: GraphColorMode, cx: &mut Context<Self>) {
        if self.filter.color_mode == mode {
            return;
        }
        self.filter.color_mode = mode;
        // The simulation groups nodes by color mode during warmup.
        self.layout_epoch = self.layout_epoch.wrapping_add(1);
        self.sim.reheat(0.35);
        self.ensure_animating(cx);
        cx.notify();
    }

    fn reset_view_settings(&mut self, cx: &mut Context<Self>) {
        if !self.has_custom_view_settings() {
            return;
        }
        let default = GraphFilter::default();
        self.filter.show_canvas = default.show_canvas;
        self.filter.show_unresolved = default.show_unresolved;
        self.filter.show_attachments = default.show_attachments;
        self.filter.only_orphans = default.only_orphans;
        self.filter.only_connected = default.only_connected;
        self.filter.color_mode = default.color_mode;
        self.apply_filter_change(true, cx);
    }

    fn apply_filter_change(&mut self, reheat: bool, cx: &mut Context<Self>) {
        self.layout_epoch = self.layout_epoch.wrapping_add(1);
        self.visible = Arc::new(self.snapshot.compute_visible(&self.filter));
        if let Some(sel) = self.selected_node
            && !self.visible.node_visible.get(sel).copied().unwrap_or(false)
        {
            self.selected_node = None;
        }
        if let Some(hov) = self.hovered_node
            && !self.visible.node_visible.get(hov).copied().unwrap_or(false)
        {
            self.hovered_node = None;
        }
        self.hovered_edge = None;
        if reheat && !self.local_mode {
            self.sim.reheat(0.55);
            self.ensure_animating(cx);
        }
        cx.notify();
    }

    fn fit_view(&mut self, cx: &mut Context<Self>) {
        let viewport = self.viewport_bounds.get();
        if f32::from(viewport.size.width) <= 10.0 || f32::from(viewport.size.height) <= 10.0 {
            self.needs_initial_fit = true;
            return;
        }
        if let Some(bounds) = self.sim.bounding_box(&self.visible) {
            let vw = f32::from(viewport.size.width);
            let vh = f32::from(viewport.size.height);
            let (min_x, min_y, max_x, max_y) = bounds;
            let cw = (max_x - min_x).max(140.0);
            let ch = (max_y - min_y).max(110.0);
            let mut radius = 0.0f32;
            let mut outer_width = 0.0f32;
            for &i in &self.visible.visible_nodes {
                radius = radius.max(self.node_radius_world(i));
                let (x, _) = self.sim.positions[i];
                if (x - min_x).min(max_x - x) < 32. {
                    let width = self.snapshot.nodes[i].label.chars()
                        .map(|ch| if ch.is_ascii() { 7. } else { 12. })
                        .sum::<f32>();
                    outer_width = outer_width.max(width.min(204.));
                }
            }
            // Reserve screen space for perimeter labels without shrinking narrow sidebars.
            let pad_x = (outer_width + 24.).min(vw * if self.local_mode { 0.24 } else { 0.30 });
            let pad_y = 96.0f32.min(vh * 0.30);
            let zoom = ((vw - pad_x) / (cw + radius * 2.))
                .min((vh - pad_y) / (ch + radius * 2.))
                .clamp(GRAPH_MIN_ZOOM, 1.35);
            let cx_world = (min_x + max_x) * 0.5;
            let cy_world = (min_y + max_y) * 0.5;
            self.camera.zoom = zoom;
            self.camera.pan_x = vw * 0.5 - cx_world * zoom;
            self.camera.pan_y = vh * 0.5 - cy_world * zoom;
            self.camera_lerp = None;
            self.needs_initial_fit = false;
            cx.notify();
        }
    }

    fn zoom_around(&mut self, screen: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let viewport = self.viewport_bounds.get();
        let next_zoom = (self.camera.zoom * factor).clamp(GRAPH_MIN_ZOOM, GRAPH_MAX_ZOOM);
        if (next_zoom - self.camera.zoom).abs() < 0.0001 {
            return;
        }
        let lx = f32::from(screen.x - viewport.origin.x);
        let ly = f32::from(screen.y - viewport.origin.y);
        let (wx, wy) = (
            (lx - self.camera.pan_x) / self.camera.zoom,
            (ly - self.camera.pan_y) / self.camera.zoom,
        );
        self.camera.zoom = next_zoom;
        self.camera.pan_x = lx - wx * next_zoom;
        self.camera.pan_y = ly - wy * next_zoom;
        self.camera_lerp = None;
        self.user_camera_touched = true;
        cx.notify();
    }

    fn ensure_animating(&mut self, cx: &mut Context<Self>) {
        if self.anim_running || (self.sim.settled && self.camera_lerp.is_none()) {
            return;
        }
        self.anim_running = true;
        self._anim_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this
                    .update(cx, |pane, cx| pane.step_animation(cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });
    }

    fn step_animation(&mut self, cx: &mut Context<Self>) -> bool {
        let sim_active = if self.local_mode {
            false
        } else {
            self.sim.step(
                &self.snapshot,
                &self.visible,
                self.filter.color_mode,
                0.016,
            )
        };
        let mut cam_active = false;
        if let Some(lerp) = &self.camera_lerp {
            let t = 0.22;
            self.camera.pan_x += (lerp.target_pan_x - self.camera.pan_x) * t;
            self.camera.pan_y += (lerp.target_pan_y - self.camera.pan_y) * t;
            self.camera.zoom += (lerp.target_zoom - self.camera.zoom) * t;
            let done = (lerp.target_pan_x - self.camera.pan_x).abs() < 0.4
                && (lerp.target_pan_y - self.camera.pan_y).abs() < 0.4
                && (lerp.target_zoom - self.camera.zoom).abs() < 0.002;
            if done {
                self.camera.pan_x = lerp.target_pan_x;
                self.camera.pan_y = lerp.target_pan_y;
                self.camera.zoom = lerp.target_zoom;
                self.camera_lerp = None;
            } else {
                cam_active = true;
            }
        }
        let active = sim_active || cam_active;
        if !active {
            self.anim_running = false;
        }
        cx.notify();
        active
    }

    fn node_radius_world(&self, node_idx: usize) -> f32 {
        self.visible.node_radius(node_idx, self.snapshot.nodes[node_idx].kind)
    }

    fn hit_test_node(&self, screen: Point<Pixels>) -> Option<usize> {
        let viewport = self.viewport_bounds.get();
        let (wx, wy) = self.camera.screen_to_world(screen, viewport);
        let hit_pad = 6.0 / self.camera.zoom.max(0.25);

        let mut best: Option<(usize, f32)> = None;
        for &ni in &self.visible.visible_nodes {
            let Some(&(nx, ny)) = self.sim.positions.get(ni) else {
                continue;
            };
            let r = self.node_radius_world(ni) * 1.5 + hit_pad;
            let dx = wx - nx;
            if dx.abs() > r {
                continue;
            }
            let dy = wy - ny;
            if dy.abs() > r {
                continue;
            }
            let dist_sq = dx * dx + dy * dy;
            if dist_sq <= r * r {
                let score = dist_sq - if Some(ni) == self.selected_node { 20.0 } else { 0.0 };
                if best.is_none_or(|(_, best_score)| score < best_score) {
                    best = Some((ni, score));
                }
            }
        }
        best.map(|(ni, _)| ni)
    }

    fn hit_test_edge(&self, screen: Point<Pixels>) -> Option<usize> {
        let viewport = self.viewport_bounds.get();
        if f32::from(viewport.size.width) <= 4.0 {
            return None;
        }
        let focus_node = self.hovered_node.or(self.selected_node);
        let mut best: Option<(usize, f32)> = None;

        for &ei in &self.visible.visible_edges {
            let edge = &self.snapshot.edges[ei];
            if let Some(fn_idx) = focus_node
                && edge.source != fn_idx
                && edge.target != fn_idx
            {
                continue;
            }
            let Some(&p0_w) = self.sim.positions.get(edge.source) else {
                continue;
            };
            let Some(&p1_w) = self.sim.positions.get(edge.target) else {
                continue;
            };
            if !edge_coarse_hit_possible(
                screen,
                p0_w,
                p1_w,
                &self.camera,
                viewport,
                EDGE_HIT_DISTANCE_PX,
            ) {
                continue;
            }
            let bidirectional = self.visible.directed_pairs.contains(&(edge.target, edge.source));
            let Some(curve) = compute_edge_screen_curve(p0_w, p1_w, bidirectional, &self.camera, viewport) else {
                continue;
            };
            if let Some(dist_sq) =
                point_to_cubic_bezier_dist_sq(screen, &curve, EDGE_HIT_DISTANCE_PX)
                && best.is_none_or(|(_, d)| dist_sq < d)
            {
                best = Some((ei, dist_sq));
            }
        }
        best.map(|(ei, _)| ei)
    }

    fn open_node(&self, node_idx: usize, split: bool, cx: &mut Context<Self>) {
        let Some(node) = self.snapshot.nodes.get(node_idx) else {
            return;
        };
        if node.kind == GraphNodeKind::Unresolved {
            cx.emit(GraphPaneEvent::CreateMarkdown {
                rel_path: node.rel_path.clone(),
            });
        } else {
            cx.emit(GraphPaneEvent::OpenFile {
                rel_path: node.rel_path.clone(),
                split,
            });
        }
    }

    fn open_edge_source(&self, edge_idx: usize, split: bool, cx: &mut Context<Self>) {
        let Some(edge) = self.snapshot.edges.get(edge_idx) else {
            return;
        };
        let Some(source) = self.snapshot.nodes.get(edge.source) else {
            return;
        };
        cx.emit(GraphPaneEvent::OpenSourceLocation {
            source_rel: source.rel_path.clone(),
            label: edge.label.clone(),
            line: edge.first_line,
            node_id: edge.first_node_id.clone(),
            split,
        });
    }

    fn emit_copy_link(&self, node_idx: usize, cx: &mut Context<Self>) {
        let Some(node) = self.snapshot.nodes.get(node_idx) else {
            return;
        };
        let url = format_root_link_url(&node.rel_path);
        let markdown_link = format!("[{}]({})", node.label, url);
        cx.emit(GraphPaneEvent::CopyLink {
            markdown_link,
            title: node.label.clone(),
        });
    }

    fn complete_link_to(&mut self, target_idx: usize, cx: &mut Context<Self>) {
        let Some(source_idx) = self.linking_from.take() else {
            return;
        };
        if source_idx == target_idx {
            cx.notify();
            return;
        }
        let (Some(src), Some(dst)) = (
            self.snapshot.nodes.get(source_idx),
            self.snapshot.nodes.get(target_idx),
        ) else {
            cx.notify();
            return;
        };
        if src.kind != GraphNodeKind::Markdown || dst.kind == GraphNodeKind::Attachment {
            cx.notify();
            return;
        }
        cx.emit(GraphPaneEvent::AppendLink {
            source_rel: src.rel_path.clone(),
            target_rel: dst.rel_path.clone(),
            target_title: dst.label.clone(),
        });
        cx.notify();
    }

    fn handle_mouse_down(
        &mut self,
        button: MouseButton,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus(window, cx);
        self.camera_lerp = None;
        if self.view_settings_open {
            self.view_settings_open = false;
            cx.notify();
        }

        if self.linking_from.is_some() {
            if button == MouseButton::Left {
                if let Some(target_idx) = self.hit_test_node(event.position) {
                    self.complete_link_to(target_idx, cx);
                } else {
                    self.linking_from = None;
                    cx.notify();
                }
            } else {
                self.linking_from = None;
                cx.notify();
            }
            return;
        }

        if button == MouseButton::Middle || (button == MouseButton::Left && self.space_pressed) {
            self.drag_mode = DragMode::Panning {
                button,
                last_screen: event.position,
                moved: false,
            };
            cx.notify();
            return;
        }
        if button != MouseButton::Left {
            return;
        }

        if let Some(ni) = self.hit_test_node(event.position) {
            // The node is pinned on press, before the first drag motion.
            self.layout_epoch = self.layout_epoch.wrapping_add(1);
            self.drag_mode = DragMode::DraggingNode {
                node_idx: ni,
                start_screen: event.position,
                moved: false,
            };
            if ni < self.sim.pinned.len() {
                self.sim.pinned[ni] = true;
            }
            cx.notify();
        } else {
            self.drag_mode = DragMode::Panning {
                button: MouseButton::Left,
                last_screen: event.position,
                moved: false,
            };
            cx.notify();
        }
    }

    fn handle_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.linking_from.is_some() {
            self.linking_cursor = event.position;
            let hit_node = self.hit_test_node(event.position);
            if hit_node != self.hovered_node {
                self.hovered_node = hit_node;
            }
            cx.notify();
            return;
        }

        match self.drag_mode.clone() {
            DragMode::Panning {
                button,
                last_screen,
                mut moved,
            } => {
                let dx = f32::from(event.position.x - last_screen.x);
                let dy = f32::from(event.position.y - last_screen.y);
                if dx.hypot(dy) > 1.5 {
                    moved = true;
                    self.user_camera_touched = true;
                }
                self.camera.pan_x += dx;
                self.camera.pan_y += dy;
                self.drag_mode = DragMode::Panning {
                    button,
                    last_screen: event.position,
                    moved,
                };
                cx.notify();
            }
            DragMode::DraggingNode {
                node_idx,
                start_screen,
                mut moved,
            } => {
                let dist = ((f32::from(event.position.x - start_screen.x)).powi(2)
                    + (f32::from(event.position.y - start_screen.y)).powi(2))
                .sqrt();
                if dist > 3.0 {
                    moved = true;
                }
                if moved {
                    let viewport = self.viewport_bounds.get();
                    let (wx, wy) = self.camera.screen_to_world(event.position, viewport);
                    if let Some(pos) = self.sim.positions.get_mut(node_idx) {
                        *pos = (wx, wy);
                    }
                    if !self.local_mode {
                        self.sim.reheat(0.35);
                        self.ensure_animating(cx);
                    }
                }
                self.drag_mode = DragMode::DraggingNode {
                    node_idx,
                    start_screen,
                    moved,
                };
                cx.notify();
            }
            DragMode::None => {
                let hit_node = self.hit_test_node(event.position);
                let hit_edge = if hit_node.is_none() {
                    self.hit_test_edge(event.position)
                } else {
                    None
                };
                if hit_node != self.hovered_node || hit_edge != self.hovered_edge {
                    let edge_changed = hit_edge != self.hovered_edge;
                    self.hovered_node = hit_node;
                    self.hovered_edge = hit_edge;
                    if edge_changed {
                        let instant = crate::ui::is_instant_hover_modifier(event.modifiers);
                        self.update_edge_badge_intent(hit_edge, instant, cx);
                    }
                    cx.notify();
                }
            }
        }
    }

    fn handle_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.drag_mode, DragMode::None) {
            DragMode::DraggingNode {
                node_idx,
                moved,
                ..
            } => {
                if node_idx < self.sim.pinned.len() && !self.local_mode {
                    self.sim.pinned[node_idx] = false;
                }
                if !moved {
                    let now = Instant::now();
                    let is_double = self.last_click.is_some_and(|(prev_idx, prev_t)| {
                        prev_idx == node_idx && now.duration_since(prev_t) < Duration::from_millis(360)
                    });
                    self.selected_node = Some(node_idx);
                    self.last_click = Some((node_idx, now));
                    if is_double || event.modifiers.control {
                        self.open_node(node_idx, event.modifiers.alt, cx);
                    }
                } else if !self.local_mode {
                    self.sim.reheat(0.25);
                    self.ensure_animating(cx);
                }
                cx.notify();
            }
            DragMode::Panning { button, moved, .. } => {
                if button == MouseButton::Left && !moved && !self.space_pressed {
                    if let Some(edge_idx) = self.hit_test_edge(event.position) {
                        self.open_edge_source(edge_idx, event.modifiers.alt, cx);
                    } else if self.hit_test_node(event.position).is_none() && self.selected_node.is_some() {
                        self.selected_node = None;
                        cx.notify();
                    }
                }
            }
            DragMode::None => {}
        }
    }

    fn handle_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta_y = f32::from(event.delta.pixel_delta(px(24.0)).y);
        if delta_y.abs() < 0.01 {
            return;
        }
        let steps = (delta_y / 24.0).clamp(-3.0, 3.0);
        let factor = WHEEL_ZOOM_STEP.powf(steps);
        self.zoom_around(event.position, factor, cx);
    }

    fn update_edge_badge_intent(
        &mut self,
        edge: Option<usize>,
        instant: bool,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        match edge {
            Some(ei) => {
                let warm = instant
                    || self.edge_badge_shown.is_some()
                    || self.edge_badge_warm_until.is_some_and(|until| now <= until);
                if warm {
                    self.edge_badge_clock.cancel();
                    self.edge_badge_shown = Some(ei);
                    self.edge_badge_display = Some(ei);
                    self.edge_badge_warm_until = None;
                } else {
                    self.edge_badge_clock.arm(|token| {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(folio_ui::LABEL_OPEN_DELAY_MS))
                                .await;
                            let _ = this.update(cx, |pane, cx| {
                                if !pane.edge_badge_clock.is_current(token)
                                    || pane.hovered_edge != Some(ei)
                                {
                                    return;
                                }
                                pane.edge_badge_shown = Some(ei);
                                pane.edge_badge_display = Some(ei);
                                pane.edge_badge_warm_until = None;
                                cx.notify();
                            });
                        })
                    });
                }
            }
            None => {
                self.edge_badge_clock.cancel();
                if self.edge_badge_shown.take().is_some() {
                    self.edge_badge_warm_until =
                        Some(now + Duration::from_millis(folio_ui::LABEL_WARM_WINDOW_MS));
                }
            }
        }
    }

    pub(super) fn flush_pending_edge_badge(&mut self, cx: &mut Context<Self>) {
        let Some(ei) = self.hovered_edge else {
            return;
        };
        if self.edge_badge_shown == Some(ei) {
            return;
        }
        self.edge_badge_clock.cancel();
        self.edge_badge_shown = Some(ei);
        self.edge_badge_display = Some(ei);
        self.edge_badge_warm_until = None;
        cx.notify();
    }

    fn clear_hover_if_idle(&mut self, cx: &mut Context<Self>) {
        if matches!(self.drag_mode, DragMode::None)
            && self.linking_from.is_none()
            && (self.hovered_node.is_some() || self.hovered_edge.is_some())
        {
            self.hovered_node = None;
            self.hovered_edge = None;
            self.update_edge_badge_intent(None, false, cx);
            cx.notify();
        }
    }

    fn occlude_overlay(el: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        el.occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                if *hovered {
                    pane.clear_hover_if_idle(cx);
                }
            }))
    }

    fn node_color(&self, node: &GraphNode, palette: Palette) -> Rgba {
        node_color_for(self.filter.color_mode, node, palette)
    }
}

pub(super) fn node_color_for(mode: GraphColorMode, node: &GraphNode, palette: Palette) -> Rgba {
    let folder_palette = if palette.is_dark() {
        FOLDER_COLORS_DARK
    } else {
        FOLDER_COLORS_LIGHT
    };
    match mode {
        GraphColorMode::Folder => {
            if node.kind == GraphNodeKind::Unresolved {
                return gpui_kit::rgb(palette.muted);
            }
            if node.folder.is_empty() {
                return gpui_kit::rgb(palette.accent);
            }
            let h = fnv_hash(&node.folder) as usize;
            gpui_kit::rgb(folder_palette[h % folder_palette.len()])
        }
        GraphColorMode::Tag => {
            if let Some((_, color_idx)) = node.tags.first() {
                let entry = TAG_COLORS.get(*color_idx as usize).unwrap_or(&TAG_COLORS[0]);
                let hex = if palette.is_dark() { entry.1 } else { entry.2 };
                gpui_kit::rgb(hex)
            } else if node.kind == GraphNodeKind::Unresolved {
                gpui_kit::rgb(palette.muted)
            } else {
                gpui_kit::rgb(if palette.is_dark() { 0x6b7280 } else { 0x9ca3af })
            }
        }
        GraphColorMode::Kind => match node.kind {
            GraphNodeKind::Markdown => gpui_kit::rgb(palette.accent),
            GraphNodeKind::Canvas => gpui_kit::rgb(if palette.is_dark() { 0x56b2ca } else { 0x2c8299 }),
            GraphNodeKind::Unresolved => gpui_kit::rgb(palette.muted),
            GraphNodeKind::Attachment => gpui_kit::rgb(if palette.is_dark() { 0xd89f4e } else { 0xb87b28 }),
        },
    }
}
