use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use rusqlite::{Connection, OpenFlags};
use uuid::Uuid;

use crate::{
    files,
    model::{AppSettings, BODY_FONT_SIZE, Engine, Project, ProjectConfig, WorkspaceSession},
};

/// Schema initialization bitflags tracked per pooled metadata SQLite connection
/// so each feature module runs its DDL at most once per connection lifetime.
pub(crate) mod meta_schema {
    pub(crate) const NONE: u32 = 0;
    pub(crate) const CANVAS_LINKS: u32 = 1 << 0;
    pub(crate) const MARKDOWN_LINKS: u32 = 1 << 1;
    pub(crate) const TAGS: u32 = 1 << 2;
    pub(crate) const DATABASE: u32 = 1 << 3;
    pub(crate) const PDF_OCR_IGNORES: u32 = 1 << 4;
}

const META_POOL_CAPACITY: usize = 4;
const META_POOL_IDLE_TTL: Duration = Duration::from_secs(60);
const SESSION_DEBOUNCE: Duration = Duration::from_millis(250);

struct PooledMetaConn {
    path: PathBuf,
    conn: Connection,
    initialized_schemas: u32,
    last_used: Instant,
}

impl PooledMetaConn {
    fn close_cleanly(self) {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        drop(self.conn);
    }
}

struct MetaPoolEntry {
    key: PathBuf,
    slot: Arc<Mutex<Option<PooledMetaConn>>>,
    last_touched: Instant,
}

struct MetaPool {
    capacity: usize,
    entries: Mutex<Vec<MetaPoolEntry>>,
}

impl MetaPool {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::new(Vec::new()),
        }
    }

    fn checkout(
        &self,
        db_path: &Path,
    ) -> (
        Arc<Mutex<Option<PooledMetaConn>>>,
        Vec<Arc<Mutex<Option<PooledMetaConn>>>>,
    ) {
        let key = normalize_db_key(db_path);
        let now = Instant::now();
        let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = pool.iter().position(|e| e.key == key) {
            pool[pos].last_touched = now;
            let entry = pool.remove(pos);
            let slot = entry.slot.clone();
            pool.insert(0, entry);
            return (slot, Vec::new());
        }
        let slot = Arc::new(Mutex::new(None));
        pool.insert(
            0,
            MetaPoolEntry {
                key,
                slot: slot.clone(),
                last_touched: now,
            },
        );
        let mut evicted = Vec::new();
        while pool.len() > self.capacity {
            if let Some(old) = pool.pop() {
                evicted.push(old.slot);
            }
        }
        (slot, evicted)
    }

    fn with_db<T, E>(
        &self,
        db_path: &Path,
        create: bool,
        schema_bit: u32,
        init_schema: impl FnOnce(&mut Connection) -> Result<(), E>,
        op: impl FnOnce(&mut Connection) -> Result<T, E>,
    ) -> Result<Option<T>, E>
    where
        E: From<String>,
    {
        if !create && !db_path.exists() {
            self.close(db_path);
            return Ok(None);
        }
        let (slot, evicted) = self.checkout(db_path);
        for old in evicted {
            close_slot(&old);
        }
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        let needs_reopen = guard.as_ref().is_none_or(|cached| !cached.path.exists());
        if needs_reopen {
            if let Some(stale) = guard.take() {
                drop(stale);
            }
            if !create && !db_path.exists() {
                return Ok(None);
            }
            let conn = open_metadata_index(db_path, create)?.expect("checked existence/create");
            *guard = Some(PooledMetaConn {
                path: db_path.to_path_buf(),
                conn,
                initialized_schemas: 0,
                last_used: Instant::now(),
            });
        }
        let entry = guard.as_mut().expect("connection opened");
        entry.last_used = Instant::now();
        if schema_bit != meta_schema::NONE && (entry.initialized_schemas & schema_bit) == 0 {
            init_schema(&mut entry.conn)?;
            entry.initialized_schemas |= schema_bit;
        }
        let result = op(&mut entry.conn)?;
        entry.last_used = Instant::now();
        Ok(Some(result))
    }

    fn close(&self, db_path: &Path) {
        let key = normalize_db_key(db_path);
        let removed = {
            let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            pool.iter()
                .position(|e| e.key == key)
                .map(|pos| pool.remove(pos).slot)
        };
        if let Some(slot) = removed {
            close_slot(&slot);
        }
    }

    fn reap_idle(&self) {
        let now = Instant::now();
        let stale: Vec<_> = {
            let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut expired = Vec::new();
            let mut i = 0;
            while i < pool.len() {
                if now.duration_since(pool[i].last_touched) >= META_POOL_IDLE_TTL {
                    expired.push(pool.remove(i).slot);
                } else {
                    i += 1;
                }
            }
            expired
        };
        for slot in stale {
            close_slot(&slot);
        }
    }

    fn close_all(&self) {
        let slots: Vec<_> = {
            let mut pool = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            pool.drain(..).map(|e| e.slot).collect()
        };
        for slot in slots {
            close_slot(&slot);
        }
    }
}

static METADATA_POOL: LazyLock<MetaPool> = LazyLock::new(|| MetaPool::new(META_POOL_CAPACITY));

fn normalize_db_key(path: &Path) -> PathBuf {
    let normalized = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        PathBuf::from(normalized.to_lowercase())
    } else {
        PathBuf::from(normalized)
    }
}

fn configure_metadata_connection(conn: &Connection) -> Result<(), String> {
    conn.busy_timeout(Duration::from_millis(5000))
        .map_err(|error| error.to_string())?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn close_slot(slot: &Arc<Mutex<Option<PooledMetaConn>>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(conn) = guard.take()
    {
        conn.close_cleanly();
    }
}

/// Run `op` on a persistent WAL-mode pooled SQLite connection for `db_path`.
/// Runs `init_schema` at most once per connection for `schema_bit`.
pub(crate) fn with_metadata_db<T, E>(
    db_path: &Path,
    create: bool,
    schema_bit: u32,
    init_schema: impl FnOnce(&mut Connection) -> Result<(), E>,
    op: impl FnOnce(&mut Connection) -> Result<T, E>,
) -> Result<Option<T>, E>
where
    E: From<String>,
{
    METADATA_POOL.with_db(db_path, create, schema_bit, init_schema, op)
}

/// Checkpoint and close any pooled connection for `db_path` so Windows releases its handle.
pub(crate) fn close_metadata_db(db_path: &Path) {
    METADATA_POOL.close(db_path);
}

/// Reap pooled metadata connections idle longer than [`META_POOL_IDLE_TTL`].
pub(crate) fn reap_idle_metadata_connections() {
    METADATA_POOL.reap_idle();
}

/// Checkpoint and close all pooled metadata connections (called on window close / app quit).
pub(crate) fn close_all_metadata_dbs() {
    METADATA_POOL.close_all();
}

pub fn data_directory() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("FOLIO_USER_DATA") {
        return Ok(PathBuf::from(path));
    }
    dirs::config_dir()
        // The native migration must never write Electron's application data.
        .map(|directory| directory.join("folio-gpui"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, crate::i18n::workspace::ERR_DATA_DIR_NOT_FOUND.get()))
}

/// Native Pi tasks only carry their registered, canonical project root.
/// Match the folder comparison used by add_project, even after a workspace switch.
pub(crate) fn history_path_for_root(root: &Path) -> io::Result<PathBuf> {
    if dirs::home_dir().is_some_and(|home| home.join(".Folio") == root) {
        return history_path(Some("__folio_default"));
    }
    struct ProjectsCache {
        path: PathBuf,
        stamp: (u64, std::time::SystemTime),
        folders: Vec<(String, String)>,
    }
    static CACHE: Mutex<Option<ProjectsCache>> = Mutex::new(None);
    let path = data_directory()?.join("projects.json");
    let mut cache = CACHE.lock().unwrap();
    let metadata = fs::metadata(&path)?;
    let stamp = (metadata.len(), metadata.modified()?);
    if cache.as_ref().is_none_or(|c| c.path != path || c.stamp != stamp) {
        let folders = load_projects()?.projects.into_iter().map(|p| (p.folder, p.id)).collect();
        *cache = Some(ProjectsCache { path, stamp, folders });
    }
    let folder = root.to_string_lossy();
    let (_, id) = cache.as_ref().unwrap().folders.iter()
        .find(|(path, _)| path.eq_ignore_ascii_case(&folder))
        .ok_or_else(|| io::Error::other("找不到写入所属的项目"))?;
    history_path(Some(id))
}

pub(crate) fn history_path(project_id: Option<&str>) -> io::Result<PathBuf> {
    let space = project_id.map(|id| crate::files::sha256_hex(id.as_bytes()))
        .unwrap_or_else(|| "loose".to_owned());
    Ok(data_directory()?.join("history").join(format!("{space}.sqlite3")))
}

pub(crate) fn relocate_history(project_id: Option<&str>, moves: &[(String, String)], folder: bool) -> io::Result<()> {
    let path = history_path(project_id)?;
    if path.try_exists()? {
        let _guard = folio_history::lock_writer(&path)?;
        folio_history::with_history_if_exists(&path, |db| db.relocate(moves, folder))
            .map_err(io::Error::other)?;
    }
    Ok(())
}

/// Shared project metadata for feature-owned tables, including durable user choices.
pub(crate) fn project_metadata_path(root: &Path) -> PathBuf {
    root.join(".folio").join("metadata.sqlite3")
}

pub(crate) fn loose_metadata_path() -> io::Result<PathBuf> {
    Ok(data_directory()?.join("loose-metadata.sqlite3"))
}

/// Global SQLite cache & local index shared across projects by `folio-scholar`.
pub(crate) fn scholar_db_path() -> io::Result<PathBuf> {
    Ok(data_directory()?.join("scholar.sqlite3"))
}

pub(crate) fn metadata_has_table(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
}

/// Opens the metadata database for derived indexes. Each index owns its schema and migrations.
fn open_metadata_index(db_path: &Path, create: bool) -> Result<Option<Connection>, String> {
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
    configure_metadata_connection(&conn)?;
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
pub(crate) fn update_workspace_json<T: serde::de::DeserializeOwned + Default + serde::Serialize>(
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

#[derive(Default)]
struct PendingSessionQueue {
    dirty: BTreeMap<String, Option<WorkspaceSession>>,
    last_queued: Option<Instant>,
}

static PENDING_SESSIONS: LazyLock<Mutex<PendingSessionQueue>> =
    LazyLock::new(|| Mutex::new(PendingSessionQueue::default()));
static SESSION_FLUSH_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

pub fn load_workspace_sessions() -> io::Result<std::collections::BTreeMap<String, WorkspaceSession>>
{
    read_json(&data_directory()?.join("workspace-sessions.json"))
}

/// Coalesce a workspace navigation-session update in memory so rapid tab switches and
/// folder toggles never block the UI thread on file locks or JSON rewrites.
pub fn queue_workspace_session(key: &str, session: Option<WorkspaceSession>) {
    let mut queue = PENDING_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    queue.dirty.insert(key.to_owned(), session);
    queue.last_queued = Some(Instant::now());
}

pub fn has_pending_workspace_sessions() -> bool {
    let queue = PENDING_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    !queue.dirty.is_empty()
}

pub fn should_flush_workspace_sessions() -> bool {
    let queue = PENDING_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    !queue.dirty.is_empty()
        && queue
            .last_queued
            .is_some_and(|t| t.elapsed() >= SESSION_DEBOUNCE)
}

/// Flush all queued session updates atomically in one locked JSON write.
/// Safe to invoke concurrently from background debounced flush and synchronous exit flush.
pub fn flush_pending_workspace_sessions() -> io::Result<()> {
    let _flush_guard = SESSION_FLUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let batch = {
        let mut queue = PENDING_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if queue.dirty.is_empty() {
            return Ok(());
        }
        queue.last_queued = None;
        std::mem::take(&mut queue.dirty)
    };
    let result = update_workspace_json(
        "workspace-sessions.json",
        |sessions: &mut BTreeMap<String, WorkspaceSession>| {
            if let Some(legacy) = sessions.remove("default") {
                sessions.insert("loose".into(), legacy);
            }
            for (key, session) in &batch {
                if let Some(session) = session {
                    sessions.insert(key.clone(), session.clone());
                } else {
                    sessions.remove(key);
                }
            }
        },
    );
    if result.is_err() {
        // Restore failed entries only if no newer update for the same key arrived meanwhile.
        let mut queue = PENDING_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        for (key, session) in batch {
            queue.dirty.entry(key).or_insert(session);
        }
        queue.last_queued.get_or_insert_with(Instant::now);
    }
    result
}

pub fn save_workspace_session(key: &str, session: Option<&WorkspaceSession>) -> io::Result<()> {
    queue_workspace_session(key, session.cloned());
    flush_pending_workspace_sessions()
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
        settings.theme.palette.set(crate::model::ColorRole::Border, 789);
        settings.theme.palette.set(crate::model::ColorRole::Divider, 321);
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

    #[test]
    fn metadata_pool_reuses_wal_connection_runs_ddl_once_and_releases_on_close() {
        let pool = MetaPool::new(2);
        let temp = tempdir().unwrap();
        let db = project_metadata_path(temp.path());
        let mut ddl_runs = 0usize;
        for i in 0..4 {
            pool.with_db(
                &db,
                true,
                meta_schema::DATABASE,
                |conn| {
                    ddl_runs += 1;
                    conn.execute_batch(
                        "CREATE TABLE IF NOT EXISTS pool_probe (k INTEGER PRIMARY KEY);",
                    )
                    .map_err(|e| e.to_string())
                },
                |conn| {
                    conn.execute("INSERT OR REPLACE INTO pool_probe (k) VALUES (?1)", [i])
                        .map_err(|e| e.to_string())
                },
            )
            .unwrap();
        }
        assert_eq!(ddl_runs, 1, "DDL must run only once per pooled connection");
        let mode: String = pool
            .with_db(
                &db,
                false,
                meta_schema::NONE,
                |_| Ok::<(), String>(()),
                |conn| {
                    conn.pragma_query_value(None, "journal_mode", |r| r.get(0))
                        .map_err(|e| e.to_string())
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        // Opening two more DBs evicts `db` cleanly via LRU capacity = 2.
        let temp2 = tempdir().unwrap();
        let temp3 = tempdir().unwrap();
        let db2 = project_metadata_path(temp2.path());
        let db3 = project_metadata_path(temp3.path());
        pool.with_db(&db2, true, meta_schema::NONE, |_| Ok::<(), String>(()), |_| Ok(()))
            .unwrap();
        pool.with_db(&db3, true, meta_schema::NONE, |_| Ok::<(), String>(()), |_| Ok(()))
            .unwrap();
        // Evicted handle is closed cleanly on Windows so `db` can be deleted directly.
        fs::remove_file(&db).unwrap();
        pool.close_all();
    }

    #[test]
    fn pending_session_queue_coalesces_repeated_updates() {
        let mut queue = PendingSessionQueue::default();
        for i in 0..30 {
            let mut s = WorkspaceSession::default();
            s.active = format!("notes/tab_{i}.md");
            queue.dirty.insert("proj-1".into(), Some(s));
            queue.last_queued = Some(Instant::now());
        }
        assert_eq!(queue.dirty.len(), 1);
        assert_eq!(
            queue.dirty["proj-1"].as_ref().unwrap().active,
            "notes/tab_29.md"
        );
        queue.dirty.insert("proj-1".into(), None);
        assert!(queue.dirty["proj-1"].is_none());
    }
}
