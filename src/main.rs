//! Isolated native desktop entry point; Electron sources and data stay untouched.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![recursion_limit = "256"]
mod ai;
mod annotations;
mod bookmark;
mod tweet;
mod build;
mod canvas;
mod database;
mod drawio;
mod export_provenance;
mod files;
mod graph;
mod http;
mod image;
mod web_view;
mod i18n;
mod markdown;
mod math;
mod math_layout;
mod mermaid;
mod model;
mod pdf;
mod preferences;
mod rag;
mod storage;
mod svg;
mod tags;
mod theme;
mod terminal;
mod trash;
mod translate;
mod ui;
mod workspace;

use gpui_kit::*;
use workspace::Workspace;

fn main() {
    #[cfg(target_os = "windows")]
    unsafe {
        std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "true");
    }
    gpui_kit::application().with_assets(ui::Assets).run(|cx| {
        gpui_kit::init(cx);
        ui::init(cx);
        markdown_editor::init(cx);
        canvas::bind_shortcuts(cx);
        let initial_settings = storage::load_settings().expect(i18n::workspace::ERR_LOAD_SETTINGS.get());
        math_layout::register_font(initial_settings.math_font, cx);
        files::set_extra_text_extensions(&initial_settings.extra_text_extensions);
        i18n::apply_settings(&initial_settings);
        cx.set_global(initial_settings.translate.clone());
        theme::apply_settings(&initial_settings, cx);
        workspace::bind_shortcuts(&initial_settings, cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1480.), px(960.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Folio".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_min_size: Some(size(px(900.), px(600.))),
                ..Default::default()
            },
            cx,
            move |window, cx| cx.new(|cx| Workspace::new(initial_settings, window, cx)),
        )
        .expect(i18n::workspace::ERR_OPEN_WINDOW.get());
    });
}
