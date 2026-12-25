//! Canvas handwritten font discovery and registration (Excalifont + Xiaolai CJK fallback).

use gpui::App;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const EXCALIFONT_FILE: &str = "Excalifont.ttf";
pub const XIAOLAI_FILE: &str = "Xiaolai-Regular.ttf";

/// Locate bundled canvas font files in the given candidate directories (e.g. `<exe>/fonts` and `<repo>/resources/fonts`).
pub fn resolve_font_paths(search_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for file_name in [EXCALIFONT_FILE, XIAOLAI_FILE] {
        for dir in search_dirs {
            let candidate = dir.join(file_name);
            if candidate.is_file() {
                found.push(candidate);
                break;
            }
        }
    }
    found
}

/// Register Excalifont and Xiaolai into GPUI's text system once per process.
pub fn register_fonts(search_dirs: &[PathBuf], cx: &App) {
    static REGISTERED: OnceLock<()> = OnceLock::new();
    if REGISTERED.get().is_some() {
        return;
    }
    let paths = resolve_font_paths(search_dirs);
    let mut buffers: Vec<Cow<'static, [u8]>> = Vec::new();
    for path in paths {
        if let Ok(bytes) = std::fs::read(&path) {
            buffers.push(Cow::Owned(bytes));
        }
    }
    if !buffers.is_empty() {
        let _ = cx.text_system().add_fonts(buffers);
        let _ = REGISTERED.set(());
    }
}

/// Load Excalifont and Xiaolai into a `usvg::fontdb::Database` for SVG/PNG/PDF exports.
pub fn load_into_usvg_db(search_dirs: &[PathBuf], db: &mut usvg::fontdb::Database) {
    for path in resolve_font_paths(search_dirs) {
        let _ = db.load_font_file(&path);
    }
}

/// Convenience helper returning standard runtime font search directories given an optional dev `resources/fonts` dir.
pub fn standard_font_dirs(dev_fonts_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.join("fonts"));
        dirs.push(parent.join("resources").join("fonts"));
    }
    if let Some(dev) = dev_fonts_dir {
        dirs.push(dev.to_path_buf());
    }
    dirs
}
