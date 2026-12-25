//! Folio infinite whiteboard engine derived from `tsingliuwin/boundless` (AGPL-3.0).

pub mod anchor;
pub mod assets;
pub mod camera;
pub mod export;
pub mod fonts;
pub mod history;
pub mod ink;
pub mod platform;
pub mod render;
pub mod scene;
pub mod style;
pub mod text;
pub mod tools;

pub use anchor::{KnowledgeAnchor, NormalizedRect, estimate_note_card_size, remap_project_path};
pub use camera::Camera;
pub use history::History;
pub use render::CanvasFontConfig;
pub use scene::{
    Brush, CornerStyle, DEFAULT_FONT_SIZE, Element, ElementId, ElementKind, ElementLink,
    ElementStyle, EndpointBinding, FillStyle, LINE_HEIGHT, LineType, SCENE_TYPE, SCENE_VERSION,
    Scene, SceneFile, Shadow, StrokeStyle, TextAlign, WBounds, WPoint,
};
pub use text::TextEditSession;
pub use tools::{ActiveTool, DragState, PointTarget};
