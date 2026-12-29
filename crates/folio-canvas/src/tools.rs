//! Tool definitions and pointer-drag state machine types.

use std::collections::{HashMap, HashSet};

use gpui::{Pixels, Point};

use crate::render::Handle;
use crate::scene::{Element, ElementId, WBounds, WPoint};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActiveTool {
    Hand,
    #[default]
    Select,
    Rectangle,
    Diamond,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Text,
    Eraser,
}

impl ActiveTool {
    pub fn shortcut(self) -> &'static str {
        match self {
            ActiveTool::Hand => "H",
            ActiveTool::Select => "V",
            ActiveTool::Rectangle => "R",
            ActiveTool::Diamond => "D",
            ActiveTool::Ellipse => "O",
            ActiveTool::Arrow => "A",
            ActiveTool::Line => "L",
            ActiveTool::Pen => "P",
            ActiveTool::Text => "T",
            ActiveTool::Eraser => "E",
        }
    }

    pub fn is_shape(self) -> bool {
        matches!(
            self,
            ActiveTool::Rectangle | ActiveTool::Diamond | ActiveTool::Ellipse
        )
    }

    pub fn is_drawing(self) -> bool {
        matches!(
            self,
            ActiveTool::Rectangle
                | ActiveTool::Diamond
                | ActiveTool::Ellipse
                | ActiveTool::Arrow
                | ActiveTool::Line
                | ActiveTool::Pen
        )
    }
}

/// Which control point of a selected line/arrow is being targeted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointTarget {
    Vertex(usize),
    Midpoint(usize),
}

/// In-progress pointer interaction.
#[derive(Default)]
pub enum DragState {
    #[default]
    Idle,
    /// Panning the camera (Hand tool, right-drag, middle-drag, or Space + left-drag).
    Panning {
        last_screen: Point<Pixels>,
        moved: bool,
    },
    /// Drawing a shape/line/arrow from `start`; `seed` stays stable across preview frames.
    Drawing { start: WPoint, seed: u64, start_binding: Option<crate::scene::EndpointBinding> },
    /// Freehand stroke in progress.
    Freedraw {
        collector: crate::ink::InkCollector,
        ribbon: crate::ink::outline::LiveRibbon,
        sampled: crate::render::rough::WorldGeom,
        seed: u64,
    },
    /// Moving the current selection.
    Moving { last_world: WPoint, recorded: bool },
    /// Resizing the selection via a bbox handle.
    Resizing {
        handle: Handle,
        original_bounds: WBounds,
        originals: HashMap<ElementId, Element>,
        recorded: bool,
    },
    /// Dragging a vertex or midpoint handle of a selected line/arrow.
    EditingPoint {
        element: ElementId,
        original: Element,
        target: PointTarget,
        recorded: bool,
    },
    /// Rubber-band marquee selection.
    Marquee {
        start: WPoint,
        current: WPoint,
        base_selection: Vec<ElementId>,
    },
    /// Erasing preview: elements in `pending` render dimmed until mouse-up commits deletion;
    /// pressing Esc or switching tools aborts with zero changes, and Alt-drag unmarks elements.
    Erasing {
        pending: HashSet<ElementId>,
        trail: Vec<WPoint>,
    },
}

impl DragState {
    pub fn is_idle(&self) -> bool {
        matches!(self, DragState::Idle)
    }
}
