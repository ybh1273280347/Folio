use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OpenFlags};
use uuid::Uuid;

use crate::{
    files,
    model::{AppSettings, BODY_FONT_SIZE, Engine, Project, ProjectConfig, WorkspaceSession},
};

pub fn data_directory() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("FOLIO_USER_DATA") {
        return Ok(PathBuf::from(path));
    }
    dirs::config_dir()
        // The native migration must never write Electron's application data.
        .map(|directory| directory.join("folio-gpui"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, crate::i18n::workspace::ERR_DATA_DIR_NOT_FOUND.get()))
}

/// Shared project metadata for feature-owned tables, including durable user choices.
pub(crate) fn project_metadata_path(root: &Path) -> PathBuf {
    root.join(".folio").join("metadata.sqlite3")
}

pub(crate) fn loose_metadata_path() -> io::Result<PathBuf> {
    Ok(data_directory()?.join("loose-metadata.sqlite3"))
}

pub(crate) fn metadata_has_table(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
}

/// Opens the metadata database for derived indexes. Each index owns its schema and migrations.
pub(crate) fn open_metadata_index(db_path: &Path, create: bool) -> Result<Option<Connection>, String> {
    if !create && !db_path.exists() {
        return Ok(None);
    }
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
    if create {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(db_path, flags).map_err(|error| error.to_string())?;
    conn.busy_timeout(Duration::from_millis(250)).map_err(|error| error.to_string())?;
    Ok(Some(conn))
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

pub(crate) fn write_json(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
    fs::create_dir_all(path.parent().expect("application data file has a parent"))?;
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    fs::write(path, bytes)
}

pub fn load_projects() -> io::Result<ProjectConfig> {
    read_json(&data_directory()?.join("projects.json"))
}

// Taskbar windows run in separate processes. Serialize the read/modify/write
// and publish by rename so startup readers never see a truncated document.
fn update_workspace_json<T: serde::de::DeserializeOwned + Default + serde::Serialize>(
    name: &str,
    update: impl FnOnce(&mut T),
) -> io::Result<()> {
    let dir = data_directory()?;
    let _lock = lock_workspace(&dir)?;
    let path = dir.join(name);
    let mut value = read_json(&path)?;
    update(&mut value);
    publish_json(&path, &value)
}

fn lock_workspace(dir: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(&dir)?;
    let lock = fs::File::options().create(true).truncate(false).read(true).write(true)
        .open(dir.join("workspace.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn publish_json(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("workspace data directory"))?;
    file.write_all(&serde_json::to_vec_pretty(&value).map_err(io::Error::other)?)?;
    file.persist(path)?;
    Ok(())
}

pub fn save_projects(config: &ProjectConfig, previous: &[Project]) -> io::Result<()> {
    update_workspace_json("projects.json", |disk: &mut ProjectConfig| {
        disk.projects.retain(|p| !previous.iter().any(|old| old.id == p.id)
            || config.projects.iter().any(|current| current.id == p.id));
        for project in &config.projects {
            match previous.iter().find(|old| old.id == project.id) {
                None => disk.projects.push(project.clone()),
                Some(old) if old != project => {
                    if let Some(saved) = disk.projects.iter_mut().find(|p| p.id == project.id) {
                        if old.name != project.name { saved.name.clone_from(&project.name); }
                        if old.engine != project.engine { saved.engine = project.engine; }
                        if old.main_file != project.main_file { saved.main_file.clone_from(&project.main_file); }
                    }
                }
                _ => {}
            }
        }
        if config.active_id.as_ref().is_none_or(|id| disk.projects.iter().any(|p| &p.id == id)) {
            disk.active_id.clone_from(&config.active_id);
            disk.active_workspace.clone_from(&config.active_workspace);
        }
        disk.recent_project_ids.clone_from(&config.recent_project_ids);
        disk.recent_project_ids.retain(|id| disk.projects.iter().any(|p| &p.id == id));
    })
}

pub fn load_loose_files(check_paths: bool) -> io::Result<BTreeSet<String>> {
    let dir = data_directory()?;
    let path = dir.join("loose-files.json");
    if !path.try_exists()? {
        let _lock = lock_workspace(&dir)?;
        if !path.try_exists()? {
            let mut sessions = load_workspace_sessions()?;
            let session = sessions.remove("loose").or_else(|| sessions.remove("default")).unwrap_or_default();
            let paths: BTreeSet<_> = session.tabs.into_iter().chain(session.reading_panes).collect();
            publish_json(&path, &paths)?;
        }
    }
    let paths: BTreeSet<String> = read_json(&path)?;
    if check_paths {
        // Never hold the workspace lock while checking potentially slow external drives.
        let missing: Vec<_> = paths.iter().filter(|path| {
            matches!(fs::metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
        }).collect();
        if !missing.is_empty() {
            return update_loose_files(|disk| {
                for path in missing { disk.remove(path); }
            });
        }
    }
    Ok(paths)
}

pub fn update_loose_files(
    update: impl FnOnce(&mut BTreeSet<String>),
) -> io::Result<BTreeSet<String>> {
    let dir = data_directory()?;
    let _lock = lock_workspace(&dir)?;
    let path = dir.join("loose-files.json");
    let mut paths = read_json(&path)?;
    update(&mut paths);
    publish_json(&path, &paths)?;
    Ok(paths)
}

pub fn load_workspace_sessions() -> io::Result<std::collections::BTreeMap<String, WorkspaceSession>>
{
    read_json(&data_directory()?.join("workspace-sessions.json"))
}

pub fn save_workspace_session(key: &str, session: Option<&WorkspaceSession>) -> io::Result<()> {
    update_workspace_json("workspace-sessions.json", |sessions: &mut std::collections::BTreeMap<String, WorkspaceSession>| {
        if let Some(legacy) = sessions.remove("default") {
            sessions.insert("loose".into(), legacy);
        }
        if let Some(session) = session {
            sessions.insert(key.to_owned(), session.clone());
        } else {
            sessions.remove(key);
        }
    })
}

pub fn load_settings() -> io::Result<AppSettings> {
    decode_settings(read_json(&data_directory()?.join("preferences.json"))?)
}

fn decode_settings(mut values: serde_json::Map<String, serde_json::Value>) -> io::Result<AppSettings> {
    // Split the old shared color once, including inactive saved palettes.
    if let Some(theme) = values.get_mut("theme").and_then(serde_json::Value::as_object_mut) {
        let split_color = |palette: &mut serde_json::Value| {
            if let Some(palette) = palette.as_object_mut()
                && let Some(border) = palette.get("border").cloned()
            {
                palette.entry("divider").or_insert(border);
            }
        };
        if let Some(active) = theme.get_mut("palette") {
            split_color(active);
        }
        if let Some(saved) = theme.get_mut("saved").and_then(serde_json::Value::as_object_mut) {
            saved.values_mut().for_each(split_color);
        }
    }
    // Older files shared the interface family with both panels and its size with AI.
    // An explicit empty family already means that the panel uses the system font.
    if let Some(family) = values.get("interfaceFont").cloned() {
        values.entry("markdownFont").or_insert_with(|| family.clone());
        values.entry("aiFont").or_insert(family);
    }
    if let Some(size) = values.get("interfaceFontSize").and_then(serde_json::Value::as_u64) {
        // Keep the legacy inheritance ceiling. Explicit AI sizes use the current body range.
        values.entry("aiFontSize").or_insert_with(|| size.clamp(u64::from(*BODY_FONT_SIZE.start()), 24).into());
    }
    let mut settings: AppSettings = serde_json::from_value(values.into()).map_err(io::Error::other)?;
    settings.theme.migrate_builtin_defaults();
    settings.normalize_display();
    settings.text_color_presets =
        crate::model::sanitize_text_color_presets(std::mem::take(&mut settings.text_color_presets));
    Ok(settings)
}

pub fn settings_modified() -> io::Result<Option<std::time::SystemTime>> {
    match fs::metadata(data_directory()?.join("preferences.json")) {
        Ok(metadata) => metadata.modified().map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn save_settings(previous: &AppSettings, next: &AppSettings) -> io::Result<()> {
    let dir = data_directory()?;
    let _lock = lock_workspace(&dir)?;
    let mut disk = load_settings()?;
    disk.apply_preferences(previous, next);
    // Layout is restored on startup only. A font edit must not republish stale geometry.
    if previous.sidebar_open != next.sidebar_open { disk.sidebar_open = next.sidebar_open; }
    if previous.sidebar_width != next.sidebar_width { disk.sidebar_width = next.sidebar_width; }
    if previous.editor_ratio != next.editor_ratio { disk.editor_ratio = next.editor_ratio; }
    if previous.log_width != next.log_width { disk.log_width = next.log_width; }
    publish_json(&dir.join("preferences.json"), &disk)
}

pub fn add_project(config: &mut ProjectConfig, folder: &Path) -> io::Result<Project> {
    let folder = files::validate_folder(folder)?;
    let normalized = folder.to_string_lossy().to_string();
    if let Some(existing) = config
        .projects
        .iter()
        .find(|project| project.folder.eq_ignore_ascii_case(&normalized))
    {
        return Ok(existing.clone());
    }
    let files = files::list_files(&folder)?;
    let tex_files = files
        .iter()
        .filter(|file| files::is_tex(std::path::Path::new(&file.path)));
    let main_file = tex_files
        .clone()
        .find(|file| {
            let lower = file.path.to_lowercase();
            ["main.tex", "index.tex", "paper.tex", "thesis.tex"]
                .iter()
                .any(|preferred| lower.ends_with(preferred))
        })
        .map(|file| file.path.clone())
        .or_else(|| tex_files.into_iter().next().map(|file| file.path.clone()))
        .unwrap_or_default();
    let project = Project {
        id: Uuid::new_v4().to_string(),
        name: folder
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        folder: normalized,
        main_file,
        engine: Engine::default(),
        shell_escape: false,
        document_engines: Default::default(),
    };
    config.projects.push(project.clone());
    config.active_id = Some(project.id.clone());
    Ok(project)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn legacy_theme_colors_split_once_for_active_and_saved_palettes() {
        let mut settings = decode_settings(serde_json::from_str(r#"{
            "theme": {"palette": {"border": 123}, "saved": {"custom": {"border": 456}}}
        }"#).unwrap()).unwrap();
        assert_eq!(settings.theme.palette.divider, 123);
        assert_eq!(settings.theme.saved["custom"].divider, 456);
        settings.theme.palette.set(crate::theme::ColorRole::Border, 789);
        settings.theme.palette.set(crate::theme::ColorRole::Divider, 321);
        let restored = decode_settings(serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap()).unwrap();
        assert_eq!(restored.theme.palette.border, 789);
        assert_eq!(restored.theme.palette.divider, 321);
    }

    #[test]
    fn legacy_preferences_keep_explicit_font_choices_and_round_trip_normalized_values() {
        let mut settings = decode_settings(serde_json::from_str(r##"{
            "cjkFontScale": 1.3, "cjkFallbackFont": "SimSun",
            "interfaceFont": " Georgia ", "interfaceFontSize": 25,
            "markdownFont": "", "backgroundImageOpacity": 180, "inlineMathScale": 0.1,
            "textColorPresets": ["#ABC", "aabbcc", "invalid"]
        }"##).unwrap()).unwrap();
        assert_eq!(settings.interface_font, "Georgia");
        assert_eq!(settings.cjk_fallback_font, "SimSun");
        assert_eq!(settings.latin_font_scale, 1.0);
        settings.latin_font_scale = 1.2;
        assert_eq!(settings.interface_font_size, 20);
        assert_eq!(settings.markdown_font, "");
        assert_eq!(settings.ai_font, "Georgia");
        assert_eq!(settings.ai_font_size, 24);
        assert_eq!(settings.background_image_opacity, 100);
        assert_eq!(settings.inline_math_scale, 0.5);
        assert_eq!(settings.block_code_scale, AppSettings::default().block_code_scale);
        assert_eq!(settings.text_color_presets, ["#aabbcc"]);
        let saved = serde_json::to_vec(&settings).unwrap();
        assert_eq!(decode_settings(serde_json::from_slice(&saved).unwrap()).unwrap(), settings);
    }

    #[test]
    fn first_latex_file_becomes_main_and_existing_folder_is_not_duplicated() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("chapter.tex"), "").unwrap();
        fs::write(temp.path().join("thesis.tex"), "").unwrap();
        let mut config = ProjectConfig::default();
        let project = add_project(&mut config, temp.path()).unwrap();
        assert_eq!(project.main_file, "thesis.tex");
        assert_eq!(
            add_project(&mut config, temp.path()).unwrap().id,
            project.id
        );
        assert_eq!(config.projects.len(), 1);
    }
}
