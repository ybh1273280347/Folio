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
#[cfg(windows)]
mod instance;
mod web_view;
mod i18n;
mod latex;
mod markdown;
mod math;
mod math_layout;
mod mermaid;
mod model;
mod ocr;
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

#[cfg(windows)]
actions!(folio, [NewWindow]);

#[cfg(windows)]
fn set_taskbar_menu(cx: &App) {
    cx.set_dock_menu(vec![gpui_kit::MenuItem::action(
        i18n::workspace::MENU_NEW_WINDOW.get(),
        NewWindow,
    )]);
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = write_panic_report(info);
        previous(info);
    }));
}

fn write_panic_report(info: &std::panic::PanicHookInfo<'_>) -> std::io::Result<()> {
    use std::io::Write as _;

    let directory = storage::data_directory()?.join("crash-reports");
    std::fs::create_dir_all(&directory)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("panic.log"))?;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let thread = std::thread::current();
    let payload = info
        .payload()
        .downcast_ref::<&'static str>()
        .copied()
        .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload");
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown>".to_owned());
    writeln!(
        file,
        "\n[{timestamp}] Folio panic\nprocess_id={} thread_id={:?} thread_name={:?} location={location}\npanic={payload}\nbacktrace:\n{}",
        std::process::id(),
        thread.id(),
        thread.name(),
        std::backtrace::Backtrace::force_capture(),
    )?;
    file.sync_all()
}

fn main() {
    install_panic_hook();
    let mut paths: Vec<_> = std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    #[cfg(windows)]
    if paths == [std::path::Path::new("--dock-action"), std::path::Path::new("0")] {
        paths.clear();
    }
    if paths.first().is_some_and(|path| path == std::path::Path::new("--open")) {
        paths.remove(0);
    }
    #[cfg(windows)]
    let mut reservations = Vec::new();
    #[cfg(windows)]
    if !paths.is_empty() && paths.iter().all(|path| path.is_file()) {
        paths.retain(|path| {
            let Ok(full) = dunce::canonicalize(path) else { return true };
            if reservations.iter().any(|(path, _)| path == &full) {
                return false;
            }
            let (event, existing) = instance::FileEvent::open(&full).expect("Register launch path");
            if existing {
                event.activate().expect("Activate Folio reader");
            } else {
                reservations.push((full, event));
            }
            !existing
        });
        if paths.is_empty() {
            return;
        }
    }
    #[cfg(target_os = "windows")]
    unsafe {
        std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "true");
    }
    gpui_kit::application().with_assets(ui::Assets).run(move |cx| {
        gpui_kit::init(cx);
        gpui_kit::component::input::set_language_config(
            "plaintext",
            gpui_kit::component::input::language_config::LanguageConfig::default(),
            cx,
        );
        ui::init(cx);
        markdown_editor::init(cx);
        canvas::bind_shortcuts(cx);
        let initial_settings = storage::load_settings().expect(i18n::workspace::ERR_LOAD_SETTINGS.get());
        math_layout::register_font(initial_settings.math_font, cx);
        let canvas_font_dirs = folio_canvas::fonts::standard_font_dirs(Some(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/fonts").as_path(),
        ));
        folio_canvas::fonts::register_fonts(&canvas_font_dirs, cx);
        i18n::apply_settings(&initial_settings);
        #[cfg(windows)]
        set_taskbar_menu(cx);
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
                window_min_size: Some(size(px(480.), px(320.))),
                ..Default::default()
            },
            cx,
            move |window, cx| cx.new(|cx| {
                let workspace = Workspace::new(initial_settings, paths, window, cx);
                #[cfg(windows)]
                drop(reservations);
                workspace
            }),
        )
        .detach_and_log_err(cx);
    });
}
