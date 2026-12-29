//! Deterministic seeding and Barnes-Hut force-directed layout for the knowledge graph.

use crate::{GraphColorMode, GraphNodeKind, GraphSnapshot, VisibleGraph};
use std::collections::HashMap;

pub const DEFAULT_WARMUP_STEPS: usize = 48;
/// Graphs up to this visible node count warm up synchronously. Larger graphs
/// run warmup asynchronously or progressively so opening the graph never blocks the UI thread.
pub const SYNC_WARMUP_MAX_NODES: usize = 160;
const BARNES_HUT_THETA_SQ: f32 = 0.75 * 0.75;
const BARNES_HUT_MAX_DEPTH: u8 = 20;
const BODY_EMPTY: i32 = -2;
const BODY_INTERNAL: i32 = -1;
const BODY_STACKED: i32 = -3;

#[derive(Clone, Copy, Debug)]
struct QuadNode {
    cx: f32,
    cy: f32,
    half: f32,
    mass: f32,
    com_x: f32,
    com_y: f32,
    body: i32,
    children: [u32; 4],
}

impl QuadNode {
    #[inline]
    fn empty(cx: f32, cy: f32, half: f32) -> Self {
        Self {
            cx,
            cy,
            half,
            mass: 0.0,
            com_x: 0.0,
            com_y: 0.0,
            body: BODY_EMPTY,
            children: [0; 4],
        }
    }

    #[inline]
    fn quadrant(&self, x: f32, y: f32) -> usize {
        usize::from(x >= self.cx) | (usize::from(y >= self.cy) << 1)
    }

    #[inline]
    fn child_center(&self, q: usize) -> (f32, f32, f32) {
        let qh = self.half * 0.5;
        let cx = if (q & 1) != 0 {
            self.cx + qh
        } else {
            self.cx - qh
        };
        let cy = if (q & 2) != 0 {
            self.cy + qh
        } else {
            self.cy - qh
        };
        (cx, cy, qh)
    }
}

fn bh_build(nodes: &mut Vec<QuadNode>, positions: &[(f32, f32)], active: &[usize]) {
    nodes.clear();
    if active.is_empty() {
        return;
    }
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &ni in active {
        let (x, y) = positions[ni];
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let half = ((max_x - min_x).max(max_y - min_y) * 0.5 + 8.0).max(32.0);
    nodes.push(QuadNode::empty(cx, cy, half));

    for &ni in active {
        let (px, py) = positions[ni];
        bh_insert(nodes, 0, ni as i32, px, py, 0);
    }

    for node in nodes.iter_mut() {
        if node.mass > 0.0 {
            let inv = 1.0 / node.mass;
            node.com_x *= inv;
            node.com_y *= inv;
        }
    }
}

fn bh_insert(
    nodes: &mut Vec<QuadNode>,
    mut cur: usize,
    body_idx: i32,
    px: f32,
    py: f32,
    mut depth: u8,
) {
    loop {
        nodes[cur].mass += 1.0;
        nodes[cur].com_x += px;
        nodes[cur].com_y += py;

        let cur_body = nodes[cur].body;
        if cur_body == BODY_EMPTY {
            nodes[cur].body = body_idx;
            return;
        }
        if cur_body == BODY_STACKED || depth >= BARNES_HUT_MAX_DEPTH || nodes[cur].half < 1e-2 {
            nodes[cur].body = BODY_STACKED;
            return;
        }
        if cur_body >= 0 {
            // Split leaf: push the existing single body down first.
            let old_body = cur_body;
            let old_x = nodes[cur].com_x - px;
            let old_y = nodes[cur].com_y - py;
            if (old_x - px).abs() < 1e-3 && (old_y - py).abs() < 1e-3 {
                nodes[cur].body = BODY_STACKED;
                return;
            }
            nodes[cur].body = BODY_INTERNAL;
            let old_q = nodes[cur].quadrant(old_x, old_y);
            let old_child = ensure_child(nodes, cur, old_q);
            bh_insert(nodes, old_child, old_body, old_x, old_y, depth + 1);
        }

        let q = nodes[cur].quadrant(px, py);
        cur = ensure_child(nodes, cur, q);
        depth += 1;
    }
}

#[inline]
fn ensure_child(nodes: &mut Vec<QuadNode>, parent: usize, q: usize) -> usize {
    let existing = nodes[parent].children[q];
    if existing != 0 {
        return existing as usize;
    }
    let (cx, cy, half) = nodes[parent].child_center(q);
    let idx = nodes.len();
    nodes.push(QuadNode::empty(cx, cy, half));
    nodes[parent].children[q] = idx as u32;
    idx
}

fn fnv1a(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn initial_seed_position(index: usize, id: &str, group_key: &str, total: usize) -> (f32, f32) {
    let group_angle = ((fnv1a(group_key) % 3600) as f32 / 3600.0) * std::f32::consts::TAU;
    let node_hash = fnv1a(id);
    let jitter_angle = ((node_hash % 1024) as f32 / 1024.0 - 0.5) * 1.15;
    let angle = group_angle + jitter_angle + (index as f32) * 0.27;
    let base_radius = 90.0 + ((total as f32).sqrt() * 34.0);
    let radial_factor = 0.28 + ((node_hash >> 12) % 1000) as f32 / 1000.0 * 0.72;
    let r = base_radius * radial_factor;
    (r * angle.cos(), r * angle.sin())
}

#[derive(Clone, Debug)]
pub struct GraphSimulation {
    pub positions: Vec<(f32, f32)>,
    pub velocities: Vec<(f32, f32)>,
    pub pinned: Vec<bool>,
    pub temperature: f32,
    pub settled: bool,
    forces: Vec<(f32, f32)>,
    quad_nodes: Vec<QuadNode>,
    bh_stack: Vec<u32>,
    cluster_sums: HashMap<u64, (f32, f32, usize)>,
    collision_heads: HashMap<(i32, i32), usize>,
    collision_next: Vec<Option<usize>>,
}

impl GraphSimulation {
    pub fn new(
        snapshot: &GraphSnapshot,
        visible: &VisibleGraph,
        color_mode: GraphColorMode,
    ) -> Self {
        let n = snapshot.nodes.len();
        let mut positions = Vec::with_capacity(n);
        let velocities = vec![(0.0, 0.0); n];
        let pinned = vec![false; n];
        for (i, node) in snapshot.nodes.iter().enumerate() {
            let group_key = group_key_for(node, color_mode);
            positions.push(initial_seed_position(i, &node.id, group_key, n.max(1)));
        }
        let mut sim = Self {
            positions,
            velocities,
            pinned,
            temperature: 1.0,
            settled: visible.visible_nodes.is_empty(),
            forces: Vec::with_capacity(n),
            quad_nodes: Vec::new(),
            bh_stack: Vec::with_capacity(64),
            cluster_sums: HashMap::new(),
            collision_heads: HashMap::new(),
            collision_next: Vec::new(),
        };
        if visible.visible_nodes.len() <= SYNC_WARMUP_MAX_NODES {
            sim.warmup_steps(snapshot, visible, color_mode, DEFAULT_WARMUP_STEPS);
        }
        sim
    }

    /// Returns `true` when the new snapshot was freshly seeded (0 reused positions) and has
    /// more than [`SYNC_WARMUP_MAX_NODES`] visible nodes, so the caller can run warmup off the UI thread.
    pub fn sync_snapshot(
        &mut self,
        old_snapshot: &GraphSnapshot,
        new_snapshot: &GraphSnapshot,
        visible: &VisibleGraph,
        color_mode: GraphColorMode,
    ) -> bool {
        let n = new_snapshot.nodes.len();
        let mut positions = Vec::with_capacity(n);
        let mut reused = 0usize;
        for (i, node) in new_snapshot.nodes.iter().enumerate() {
            if let Some(&old) = old_snapshot.id_lookup.get(&node.id) {
                positions.push(self.positions[old]);
                reused += 1;
            } else {
                let group_key = group_key_for(node, color_mode);
                positions.push(initial_seed_position(i, &node.id, group_key, n.max(1)));
            }
        }
        self.positions = positions;
        self.velocities = vec![(0.0, 0.0); n];
        self.pinned = vec![false; n];
        if reused == 0 {
            self.temperature = 1.0;
            self.settled = visible.visible_nodes.is_empty();
            if visible.visible_nodes.len() <= SYNC_WARMUP_MAX_NODES {
                self.warmup_steps(new_snapshot, visible, color_mode, DEFAULT_WARMUP_STEPS);
                false
            } else {
                true
            }
        } else {
            self.reheat(0.45);
            false
        }
    }

    pub fn reheat(&mut self, temperature: f32) {
        self.temperature = self.temperature.max(temperature).clamp(0.05, 1.0);
        self.settled = false;
    }

    /// Resets positions to deterministic seeds. Returns `true` if the caller should run
    /// background warmup (`visible_nodes.len() > SYNC_WARMUP_MAX_NODES`).
    pub fn reset_positions(
        &mut self,
        snapshot: &GraphSnapshot,
        visible: &VisibleGraph,
        color_mode: GraphColorMode,
    ) -> bool {
        let n = snapshot.nodes.len();
        self.positions.clear();
        for (i, node) in snapshot.nodes.iter().enumerate() {
            let group_key = group_key_for(node, color_mode);
            self.positions
                .push(initial_seed_position(i, &node.id, group_key, n.max(1)));
        }
        self.velocities.resize(n, (0.0, 0.0));
        self.velocities.fill((0.0, 0.0));
        self.pinned.resize(n, false);
        self.pinned.fill(false);
        self.temperature = 1.0;
        self.settled = visible.visible_nodes.is_empty();
        if visible.visible_nodes.len() <= SYNC_WARMUP_MAX_NODES {
            self.warmup_steps(snapshot, visible, color_mode, DEFAULT_WARMUP_STEPS);
            false
        } else {
            true
        }
    }

    /// Places a centered concentric radial layout for narrow local-graph panels.
    pub fn apply_radial_ego_layout(&mut self, snapshot: &GraphSnapshot, visible: &VisibleGraph) {
        let Some(center_idx) = visible.focus_center else {
            return;
        };
        let n = snapshot.nodes.len();
        if self.positions.len() != n {
            self.positions.resize(n, (0.0, 0.0));
        }
        if self.velocities.len() != n {
            self.velocities.resize(n, (0.0, 0.0));
        }
        if self.pinned.len() != n {
            self.pinned.resize(n, false);
        }
        self.velocities.fill((0.0, 0.0));
        self.pinned.fill(false);

        if !visible.node_visible[center_idx] {
            self.settled = true;
            return;
        }

        let parent = &visible.focus_parent;

        self.positions[center_idx] = (0.0, 0.0);
        self.pinned[center_idx] = true;

        let mut ring1: Vec<usize> = visible
            .visible_nodes
            .iter()
            .copied()
            .filter(|&i| parent[i] == Some(center_idx))
            .collect();
        ring1.sort_by(|&a, &b| snapshot.nodes[a].id.cmp(&snapshot.nodes[b].id));

        let r1 = (96.0 + (ring1.len() as f32) * 7.0).clamp(96.0, 152.0);
        let mut ring1_angle: HashMap<usize, f32> = HashMap::with_capacity(ring1.len());
        let count1 = ring1.len().max(1);
        for (k, &ni) in ring1.iter().enumerate() {
            let angle =
                -std::f32::consts::FRAC_PI_2 + (k as f32 / count1 as f32) * std::f32::consts::TAU;
            self.positions[ni] = (r1 * angle.cos(), r1 * angle.sin());
            ring1_angle.insert(ni, angle);
        }

        let mut ring2: Vec<usize> = visible
            .visible_nodes
            .iter()
            .copied()
            .filter(|&i| parent[i].is_some_and(|p| p != center_idx))
            .collect();
        ring2.sort_by(|&a, &b| {
            let pa = parent[a]
                .and_then(|p| ring1_angle.get(&p))
                .copied()
                .unwrap_or(0.0);
            let pb = parent[b]
                .and_then(|p| ring1_angle.get(&p))
                .copied()
                .unwrap_or(0.0);
            pa.total_cmp(&pb)
                .then_with(|| snapshot.nodes[a].id.cmp(&snapshot.nodes[b].id))
        });

        let r2 = r1 + 92.0;
        let mut by_parent: HashMap<usize, Vec<usize>> = HashMap::new();
        for ni in ring2 {
            let p = parent[ni].unwrap_or(center_idx);
            by_parent.entry(p).or_default().push(ni);
        }
        let sector_span = (std::f32::consts::TAU / count1 as f32).min(1.05);
        for (p, children) in by_parent {
            let base = ring1_angle.get(&p).copied().unwrap_or(0.0);
            let m = children.len();
            for (idx, child) in children.into_iter().enumerate() {
                let offset = if m == 1 {
                    0.0
                } else {
                    let frac = (idx as f32 / (m - 1) as f32) - 0.5;
                    frac * sector_span * 0.82
                };
                let angle = base + offset;
                self.positions[child] = (r2 * angle.cos(), r2 * angle.sin());
            }
        }

        self.temperature = 0.0;
        self.settled = true;
    }

    /// Run `steps` warmup iterations (safe to invoke on a background worker thread).
    pub fn warmup_steps(
        &mut self,
        snapshot: &GraphSnapshot,
        visible: &VisibleGraph,
        color_mode: GraphColorMode,
        steps: usize,
    ) {
        if visible.visible_nodes.is_empty() {
            self.settled = true;
            return;
        }
        for _ in 0..steps {
            if !self.step(snapshot, visible, color_mode, 0.032) {
                break;
            }
        }
    }

    /// Advances simulation by one tick using reusable scratch buffers and Barnes-Hut
    /// quadtree repulsion for > 160 visible nodes. Returns `true` if still active.
    pub fn step(
        &mut self,
        snapshot: &GraphSnapshot,
        visible: &VisibleGraph,
        color_mode: GraphColorMode,
        dt: f32,
    ) -> bool {
        if self.settled || visible.visible_nodes.is_empty() {
            self.settled = true;
            return false;
        }
        let n = snapshot.nodes.len();
        if self.positions.len() != n {
            return false;
        }

        self.forces.resize(n, (0.0f32, 0.0f32));
        self.forces.fill((0.0f32, 0.0f32));
        let active = &visible.visible_nodes;
        let repulsion_k = 9000.0;

        // Exact pairwise repulsion for <= 160 visible nodes; Barnes-Hut quadtree beyond that.
        if active.len() <= SYNC_WARMUP_MAX_NODES {
            for (idx_a, &a) in active.iter().enumerate() {
                let (ax, ay) = self.positions[a];
                for &b in &active[(idx_a + 1)..] {
                    let (bx, by) = self.positions[b];
                    let dx = ax - bx;
                    let dy = ay - by;
                    let dist_sq = dx * dx + dy * dy + 32.0;
                    let inv_dist = 1.0 / dist_sq.sqrt();
                    let mag = repulsion_k / dist_sq;
                    let fx = dx * inv_dist * mag;
                    let fy = dy * inv_dist * mag;
                    self.forces[a].0 += fx;
                    self.forces[a].1 += fy;
                    self.forces[b].0 -= fx;
                    self.forces[b].1 -= fy;
                }
            }
        } else {
            bh_build(&mut self.quad_nodes, &self.positions, active);
            let qnodes = &self.quad_nodes;
            let stack = &mut self.bh_stack;
            for &a in active {
                let (ax, ay) = self.positions[a];
                let mut fx = 0.0f32;
                let mut fy = 0.0f32;
                stack.clear();
                stack.push(0);
                while let Some(ni) = stack.pop() {
                    let node = qnodes[ni as usize];
                    if node.mass <= 0.0 {
                        continue;
                    }
                    if node.body == a as i32 {
                        continue;
                    }
                    let mut dx = ax - node.com_x;
                    let mut dy = ay - node.com_y;
                    let dist_sq_raw = dx * dx + dy * dy;
                    let width = node.half * 2.0;
                    let is_leaf = node.body >= 0 || node.body == BODY_STACKED;
                    if is_leaf || width * width < BARNES_HUT_THETA_SQ * dist_sq_raw {
                        let effective_mass = if node.body == BODY_STACKED {
                            (node.mass - 1.0).max(0.0)
                        } else {
                            node.mass
                        };
                        if effective_mass <= 0.0 {
                            continue;
                        }
                        if dist_sq_raw < 1e-4 {
                            // Deterministic nudge to separate coincident stacked nodes.
                            let angle = ((a as f32) * 2.399_963_2).rem_euclid(std::f32::consts::TAU);
                            dx = angle.cos() * 0.5;
                            dy = angle.sin() * 0.5;
                        }
                        let dist_sq = dx * dx + dy * dy + 36.0;
                        let inv_dist = 1.0 / dist_sq.sqrt();
                        let mag = (repulsion_k * effective_mass) / dist_sq;
                        fx += dx * inv_dist * mag;
                        fy += dy * inv_dist * mag;
                    } else {
                        for &child in &node.children {
                            if child != 0 {
                                stack.push(child);
                            }
                        }
                    }
                }
                self.forces[a].0 += fx;
                self.forces[a].1 += fy;
            }
        }

        // Edge spring attraction.
        for &ei in &visible.visible_edges {
            let edge = &snapshot.edges[ei];
            let a = edge.source;
            let b = edge.target;
            let (ax, ay) = self.positions[a];
            let (bx, by) = self.positions[b];
            let dx = bx - ax;
            let dy = by - ay;
            let dist = (dx * dx + dy * dy).sqrt().max(1.0);
            let deg_sum = visible.visible_in_degree[a]
                + visible.visible_out_degree[a]
                + visible.visible_in_degree[b]
                + visible.visible_out_degree[b];
            let rest_len = 130.0 + (deg_sum as f32).sqrt() * 18.0;
            let stiffness = 0.055 * (1.0 + ((edge.weight.min(4) - 1) as f32) * 0.15);
            let pull = (dist - rest_len) * stiffness;
            let inv_dist = 1.0 / dist;
            let fx = dx * inv_dist * pull;
            let fy = dy * inv_dist * pull;
            self.forces[a].0 += fx;
            self.forces[a].1 += fy;
            self.forces[b].0 -= fx;
            self.forces[b].1 -= fy;
        }

        // Subtle folder/tag cluster pull + center gravity (reuses HashMap allocation).
        self.cluster_sums.clear();
        for &ni in active {
            let key = group_key_for(&snapshot.nodes[ni], color_mode);
            if key.is_empty() {
                continue;
            }
            let h = fnv1a(key);
            let (x, y) = self.positions[ni];
            self.cluster_sums
                .entry(h)
                .and_modify(|(sx, sy, cnt)| {
                    *sx += x;
                    *sy += y;
                    *cnt += 1;
                })
                .or_insert((x, y, 1));
        }

        for &ni in active {
            let (x, y) = self.positions[ni];
            let deg = visible.visible_in_degree[ni] + visible.visible_out_degree[ni];
            let center_pull = if deg == 0 { 0.006 } else { 0.008 };
            self.forces[ni].0 -= x * center_pull;
            self.forces[ni].1 -= y * center_pull;

            let key = group_key_for(&snapshot.nodes[ni], color_mode);
            if !key.is_empty()
                && let Some(&(sx, sy, cnt)) = self.cluster_sums.get(&fnv1a(key))
                && cnt > 1
            {
                let cx = sx / cnt as f32;
                let cy = sy / cnt as f32;
                self.forces[ni].0 += (cx - x) * 0.008;
                self.forces[ni].1 += (cy - y) * 0.008;
            }
        }

        let step_scale = (dt * 28.0).clamp(0.4, 1.4);
        for &ni in active {
            if self.pinned[ni] {
                self.velocities[ni] = (0.0, 0.0);
                continue;
            }
            let (fx, fy) = self.forces[ni];
            let vx = (self.velocities[ni].0 + fx * step_scale) * 0.82;
            let vy = (self.velocities[ni].1 + fy * step_scale) * 0.82;
            let speed = (vx * vx + vy * vy).sqrt();
            let max_speed = 36.0 * self.temperature.max(0.25);
            let (vx, vy) = if speed > max_speed && speed > 1e-4 {
                let s = max_speed / speed;
                (vx * s, vy * s)
            } else {
                (vx, vy)
            };
            let dx = vx * step_scale;
            let dy = vy * step_scale;
            // Reuse the force buffer for the pre-projection positions.
            self.forces[ni] = self.positions[ni];
            self.positions[ni].0 += dx;
            self.positions[ni].1 += dy;
        }

        // One cell covers the largest pair of radii plus the 32-unit gap.
        self.collision_heads.clear();
        self.collision_next.resize(n, None);
        let radius = |i: usize| visible.node_radius(i, snapshot.nodes[i].kind);
        for &a in active {
            let (x, y) = self.positions[a];
            let col = (x / 64.).floor() as i32;
            let row = (y / 64.).floor() as i32;
            for cx in col - 1..=col + 1 {
                for cy in row - 1..=row + 1 {
                    let mut next = self.collision_heads.get(&(cx, cy)).copied();
                    while let Some(b) = next {
                        next = self.collision_next[b];
                        let dx = self.positions[a].0 - self.positions[b].0;
                        let dy = self.positions[a].1 - self.positions[b].1;
                        let gap = radius(a) + radius(b) + 32.;
                        let d2 = dx * dx + dy * dy;
                        if d2 >= gap * gap { continue; }
                        let d = d2.sqrt();
                        let (ux, uy) = if d == 0. { (1., 0.) } else { (dx / d, dy / d) };
                        let push = (gap - d) * if self.pinned[a] || self.pinned[b] { 1. } else { 0.5 };
                        if !self.pinned[a] {
                            self.positions[a].0 += ux * push;
                            self.positions[a].1 += uy * push;
                        }
                        if !self.pinned[b] {
                            self.positions[b].0 -= ux * push;
                            self.positions[b].1 -= uy * push;
                        }
                    }
                }
            }
            self.collision_next[a] = self.collision_heads.insert((col, row), a);
        }
        let mut max_move = 0.0f32;
        for &i in active {
            if self.pinned[i] { continue; }
            let dx = self.positions[i].0 - self.forces[i].0;
            let dy = self.positions[i].1 - self.forces[i].1;
            self.velocities[i] = (dx / step_scale, dy / step_scale);
            max_move = max_move.max((dx * dx + dy * dy).sqrt());
        }
        self.temperature *= 0.985;
        if max_move < 0.07 && self.temperature < 0.03 {
            self.settled = true;
            return false;
        }
        true
    }

    pub fn bounding_box(&self, visible: &VisibleGraph) -> Option<(f32, f32, f32, f32)> {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &ni in &visible.visible_nodes {
            let (x, y) = self.positions[ni];
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        if !min_x.is_finite() {
            return None;
        }
        Some((min_x, min_y, max_x, max_y))
    }
}

fn group_key_for(node: &crate::GraphNode, mode: GraphColorMode) -> &str {
    match mode {
        GraphColorMode::Folder => node.folder.as_str(),
        GraphColorMode::Tag => node
            .tags
            .first()
            .map(|(name, _)| name.as_str())
            .unwrap_or(""),
        GraphColorMode::Kind => match node.kind {
            GraphNodeKind::Markdown => "markdown",
            GraphNodeKind::Canvas => "canvas",
            GraphNodeKind::Unresolved => "unresolved",
            GraphNodeKind::Attachment => "attachment",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GraphEdge, GraphEdgeKind, GraphFilter, GraphNode};

    #[test]
    fn radial_rings_follow_filtered_links_and_refresh_reuses_positions_by_path() {
        let mut graph = crate::GraphBuilder::default();
        let note = |path: &str| (GraphNodeKind::Markdown, path.to_owned(), vec![]);
        let a = graph.ensure_node("a.md", note);
        let b = graph.ensure_node("b.md", note);
        let c = graph.ensure_node("c.md", note);
        graph.add_edge(
            a,
            b,
            GraphEdgeKind::MarkdownLink,
            String::new(),
            Some(1),
            None,
        );
        graph.add_edge(
            b,
            a,
            GraphEdgeKind::MarkdownLink,
            String::new(),
            Some(1),
            None,
        );
        graph.add_edge(
            c,
            b,
            GraphEdgeKind::MarkdownLink,
            String::new(),
            Some(1),
            None,
        );
        graph.add_edge(
            a,
            c,
            GraphEdgeKind::MarkdownImage,
            String::new(),
            Some(2),
            None,
        );
        let snap = graph.finish();
        let filter = GraphFilter {
            focus_center: Some("a.md".into()),
            ..Default::default()
        };
        let near = snap.compute_visible(&filter);
        assert_eq!(near.neighbors[b], [a]);
        assert_eq!(near.directed_pairs, [(a, b), (b, a)].into());
        let far = snap.compute_visible(&GraphFilter {
            focus_depth: 2,
            ..filter
        });
        let mut sim = GraphSimulation::new(&snap, &far, GraphColorMode::Folder);
        sim.apply_radial_ego_layout(&snap, &far);
        assert_eq!(sim.positions[a], (0.0, 0.0));
        assert!(sim.positions[c].1 < sim.positions[b].1);
        assert!(sim.settled && sim.pinned[a]);

        sim.positions[b] = (42.0, -17.0);
        let mut next = crate::GraphBuilder::default();
        next.ensure_node("./b.md", note);
        let next = next.finish();
        sim.sync_snapshot(
            &snap,
            &next,
            &next.compute_visible(&GraphFilter::default()),
            GraphColorMode::Folder,
        );
        assert_eq!(sim.positions, [(42.0, -17.0)]);
    }

    #[test]
    fn force_layout_converges_with_finite_separated_coordinates() {
        let nodes: Vec<GraphNode> = (0..6)
            .map(|i| GraphNode {
                id: format!("n{i}.md"),
                label: format!("n{i}"),
                rel_path: format!("dir{}/n{i}.md", i % 2),
                folder: format!("dir{}", i % 2),
                kind: GraphNodeKind::Markdown,
                tags: vec![],
                in_degree: 1,
                out_degree: 1,
                total_degree: 2,
            })
            .collect();
        let edges = vec![
            GraphEdge {
                source: 0,
                target: 1,
                kind: GraphEdgeKind::MarkdownLink,
                label: String::new(),
                first_line: Some(1),
                first_node_id: None,
                weight: 1,
            },
            GraphEdge {
                source: 1,
                target: 2,
                kind: GraphEdgeKind::MarkdownLink,
                label: String::new(),
                first_line: Some(1),
                first_node_id: None,
                weight: 1,
            },
            GraphEdge {
                source: 2,
                target: 3,
                kind: GraphEdgeKind::CanvasAnchor,
                label: String::new(),
                first_line: None,
                first_node_id: Some("a".into()),
                weight: 1,
            },
            GraphEdge {
                source: 4,
                target: 5,
                kind: GraphEdgeKind::MarkdownLink,
                label: String::new(),
                first_line: Some(1),
                first_node_id: None,
                weight: 1,
            },
        ];
        let mut snap = GraphSnapshot::default();
        snap.nodes = nodes;
        snap.edges = edges;
        let vis = snap.compute_visible(&GraphFilter::default());
        let mut sim = GraphSimulation::new(&snap, &vis, GraphColorMode::Folder);
        for _ in 0..400 {
            if !sim.step(&snap, &vis, GraphColorMode::Folder, 0.032) {
                break;
            }
        }
        assert!(sim.settled, "simulation should settle within 400 steps");
        for i in 0..sim.positions.len() {
            assert!(sim.positions[i].0.is_finite() && sim.positions[i].1.is_finite());
            for j in (i + 1)..sim.positions.len() {
                let dx = sim.positions[i].0 - sim.positions[j].0;
                let dy = sim.positions[i].1 - sim.positions[j].1;
                assert!(
                    (dx * dx + dy * dy).sqrt() > 15.0,
                    "nodes {i} and {j} collapsed together"
                );
            }
        }
    }

    #[test]
    fn barnes_hut_handles_dense_cluster_and_coincident_nodes_finitely() {
        let mut builder = crate::GraphBuilder::default();
        for i in 0..320 {
            let folder = if i < 200 { "dense" } else { "other" };
            let path = format!("{folder}/n{i}.md");
            builder.ensure_node(&path, |_| (GraphNodeKind::Markdown, format!("n{i}"), vec![]));
        }
        for i in 0..319 {
            builder.add_edge(i, i + 1, GraphEdgeKind::MarkdownLink, String::new(), Some(1), None);
        }
        let snap = builder.finish();
        let vis = snap.compute_visible(&GraphFilter::default());
        let mut sim = GraphSimulation::new(&snap, &vis, GraphColorMode::Folder);
        // Large graphs skip synchronous warmup so UI thread never blocks on open.
        assert!(!sim.settled);
        // Stack several nodes at the exact same coordinates to test coincident-body guard.
        for i in 0..8 {
            sim.positions[i] = (0.0, 0.0);
        }
        sim.warmup_steps(&snap, &vis, GraphColorMode::Folder, DEFAULT_WARMUP_STEPS);
        for &(x, y) in &sim.positions {
            assert!(x.is_finite() && y.is_finite());
        }
        // Stacked nodes should separate cleanly.
        let spread = sim.positions[..8]
            .iter()
            .map(|(x, y)| x.hypot(*y))
            .fold(0.0f32, f32::max);
        assert!(spread > 1.0, "coincident nodes failed to separate: {spread}");
    }
}
