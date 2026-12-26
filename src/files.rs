use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Text,
    Markdown,
    Canvas,
    Base,
    Pdf,
    Html,
    Drawio,
    Image,
}

impl FileKind {
    pub(crate) fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Markdown | Self::Canvas | Self::Base)
    }

    /// The caller must have established that `path` is a supported file.
    pub(crate) fn for_open_path(path: &Path) -> Self {
        relevant_kind(path).expect("open path has a supported file kind")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    pub path: String,
    pub kind: FileKind,
}

/// A source file snapshot paired with its content revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskDocument {
    pub text: String,
    pub revision: String,
}

const MAX_TEXT_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;

const SOURCE_FORMATS: &[(&str, &[&str])] = &[
    (
        "latex",
        &[
            "tex", "ltx", "sty", "cls", "bib", "bst", "bbx", "cbx", "cfg", "def", "clo",
            "ist", "glsdefs", "tikz", "pgf", "asy",
        ],
    ),
    ("plaintext", &["txt"]),
];

const SPECIAL_TEXT_FILENAMES: &[&str] = &[".latexmkrc"];
const DRAWIO_XML_EXTENSION: &str = "drawio";

const DOCUMENT_FORMATS: &[(FileKind, &[&str])] = &[
    (FileKind::Markdown, &["md"]),
    (FileKind::Canvas, &["canvas"]),
    (FileKind::Base, &["base"]),
    (FileKind::Pdf, &["pdf"]),
    (FileKind::Html, &["html", "htm"]),
    (FileKind::Drawio, &[DRAWIO_XML_EXTENSION]),
    (FileKind::Image, &["png", "jpg", "jpeg", "webp", "gif", "svg"]),
];

pub const EXCLUDED_DIRECTORIES: &[&str] = &[
    ".git",
    ".pi",
    "node_modules",
    ".idea",
    ".vscode",
    ".folio",
    "build",
    "dist",
    "target",
    "runtime",
    "__pycache__",
    ".venv",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    "coverage",
];

pub fn supported_dialog_extensions() -> Vec<String> {
    let mut set = BTreeSet::new();
    for ext in DOCUMENT_FORMATS.iter()
        .flat_map(|(_, extensions)| extensions.iter())
        .chain(SOURCE_FORMATS.iter().flat_map(|(_, extensions)| extensions.iter()))
    {
        set.insert((*ext).to_owned());
    }
    set.into_iter().collect()
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn is_drawio(path: &Path) -> bool {
    document_kind(path) == Some(FileKind::Drawio)
}

/// Native Draw.io XML files, excluding SVG containers that require a different writer.
pub(crate) fn is_drawio_xml(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(DRAWIO_XML_EXTENSION))
}

pub(crate) fn is_pdf(path: &Path) -> bool {
    document_kind(path) == Some(FileKind::Pdf)
}

pub(crate) fn is_markdown(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Markdown)
}

pub(crate) fn is_canvas(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Canvas)
}

pub(crate) fn is_base(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Base)
}

pub(crate) fn is_tex(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("tex"))
}

pub(crate) fn is_drawio_svg(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().ends_with(".drawio.svg"))
}

pub fn is_relevant(path: &Path) -> bool {
    relevant_kind(path).is_some()
}

pub(crate) fn document_kind(path: &Path) -> Option<FileKind> {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default();
    let extension = extension.to_ascii_lowercase();
    let extension = extension.as_str();
    // Draw.io's embedded SVG format shares the ordinary SVG extension.
    if name.eq_ignore_ascii_case(".drawio") || (extension == "svg" && is_drawio_svg(path)) {
        return Some(FileKind::Drawio);
    }
    DOCUMENT_FORMATS.iter().find_map(|(kind, extensions)| extensions.contains(&extension).then_some(*kind))
}

pub(crate) fn relevant_kind(path: &Path) -> Option<FileKind> {
    if let Some(kind) = document_kind(path) {
        return Some(kind);
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    let extension = extension.as_str();
    (SPECIAL_TEXT_FILENAMES.contains(&name)
        || SOURCE_FORMATS.iter().any(|(_, extensions)| extensions.contains(&extension)))
    .then_some(FileKind::Text)
}

pub(crate) fn editor_language(path: &Path, kind: FileKind) -> &'static str {
    if kind == FileKind::Markdown {
        return "markdown";
    }
    if kind == FileKind::Base {
        return "json";
    }
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    SOURCE_FORMATS
        .iter()
        .find(|(_, extensions)| extensions.contains(&ext.as_str()))
        .map_or("plaintext", |(language, _)| *language)
}

pub(crate) fn is_text(path: &Path) -> bool {
    relevant_kind(path).is_some_and(FileKind::is_text)
}

pub(crate) fn is_asset(path: &Path) -> bool {
    relevant_kind(path).is_some_and(|kind| !kind.is_text())
}

pub fn is_creatable(path: &Path) -> bool {
    relevant_kind(path).is_some_and(|kind| kind.is_text() || kind == FileKind::Drawio)
}

pub(crate) fn remap_project_path(
    path: &str,
    moves: &[(String, String)],
    is_folder: bool,
) -> Option<String> {
    remap_project_path_by(
        path,
        moves.iter().map(|(old, new)| (old.as_str(), new.as_str())),
        is_folder,
        str::eq,
    )
}

/// Remap the first matching file or directory. Match complete path components
/// and keep the original spelling of the descendant suffix.
pub(crate) fn remap_project_path_by<'a>(
    path: &str,
    moves: impl Iterator<Item = (&'a str, &'a str)>,
    is_folder: bool,
    matches: impl Fn(&str, &str) -> bool,
) -> Option<String> {
    let path = path.replace('\\', "/");
    for (from, to) in moves {
        let from = from.replace('\\', "/");
        let Some((prefix, suffix)) = path.split_at_checked(from.len()) else {
            continue;
        };
        if (suffix.is_empty() || (is_folder && suffix.starts_with('/'))) && matches(prefix, &from) {
            let mut relocated = to.replace('\\', "/");
            relocated.push_str(suffix);
            return Some(relocated);
        }
    }
    None
}

pub fn project_path(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let relative_path = Path::new(relative);
    if relative.is_empty()
        || relative_path.is_absolute()
        || relative_path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            crate::i18n::workspace::ERR_OUTSIDE_PROJECT.get(),
        ));
    }
    let canonical_root = dunce::canonicalize(root)?;
    let target = dunce::canonicalize(canonical_root.join(relative_path))?;
    if !target.starts_with(&canonical_root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            crate::i18n::workspace::ERR_OUTSIDE_PROJECT.get(),
        ));
    }
    Ok(target)
}

pub fn validate_folder(folder: &Path) -> io::Result<PathBuf> {
    let resolved = dunce::canonicalize(folder)?;
    if !resolved.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_SELECT_FOLDER.get(),
        ));
    }
    Ok(resolved)
}

pub fn list_files(root: &Path) -> io::Result<Vec<ProjectFile>> {
    list_project_entries(root, None, &mut |_, _| {})
}

/// Lists supported files and all visible folders, including empty folders, from one walk.
pub fn list_project(root: &Path) -> io::Result<(Vec<ProjectFile>, Vec<String>)> {
    list_project_with(root, |_, _| {})
}

pub(crate) fn list_project_with(
    root: &Path, mut on_file: impl FnMut(&ProjectFile, &fs::DirEntry),
) -> io::Result<(Vec<ProjectFile>, Vec<String>)> {
    let mut folders = Vec::new();
    let files = list_project_entries(root, Some(&mut folders), &mut on_file)?;
    folders.sort_by_cached_key(|path| (path.to_lowercase(), path.clone()));
    Ok((files, folders))
}

fn list_project_entries(
    root: &Path, mut folders: Option<&mut Vec<String>>, on_file: &mut impl FnMut(&ProjectFile, &fs::DirEntry),
) -> io::Result<Vec<ProjectFile>> {
    fn visit(
        root: &Path, current: &Path, files: &mut Vec<ProjectFile>, folders: &mut Option<&mut Vec<String>>,
        on_file: &mut impl FnMut(&ProjectFile, &fs::DirEntry),
    ) -> io::Result<()> {
        for entry in fs::read_dir(current)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir()
                && !EXCLUDED_DIRECTORIES.contains(&entry.file_name().to_string_lossy().as_ref())
            {
                let path = entry.path();
                if let Some(folders) = folders.as_deref_mut() {
                    folders.push(project_entry_path(root, &path));
                }
                visit(root, &path, files, folders, on_file)?;
            } else if file_type.is_file() {
                let entry_path = entry.path();
                let Some(kind) = relevant_kind(&entry_path) else {
                    continue;
                };
                let path = project_entry_path(root, &entry_path);
                let file = ProjectFile { kind, path };
                on_file(&file, &entry);
                files.push(file);
            }
        }
        Ok(())
    }

    let root = dunce::canonicalize(root)?;
    let mut files = Vec::new();
    visit(&root, &root, &mut files, &mut folders, on_file)?;
    files.sort_by_cached_key(|file| (file.path.to_lowercase(), file.path.clone()));
    Ok(files)
}

fn project_entry_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .expect("walked from project root")
        .to_string_lossy()
        .replace('\\', "/")
}

/// The lowercase SHA-256 used by persisted fingerprints and document version checks.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut out, "{byte:02x}").expect("writing to a String cannot fail");
    }
    out
}

pub fn read_document(root: &Path, relative: &str) -> io::Result<DiskDocument> {
    read_document_at(&project_path(root, relative)?)
}

fn validate_text_size(len: u64) -> io::Result<()> {
    if len > MAX_TEXT_DOCUMENT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::i18n::workspace::err_file_too_large(MAX_TEXT_DOCUMENT_BYTES / (1024 * 1024)),
        ));
    }
    Ok(())
}

fn reject_binary_text(bytes: &[u8]) -> io::Result<()> {
    if bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::i18n::workspace::ERR_BINARY_FILE_UNSUPPORTED.get(),
        ));
    }
    Ok(())
}

/// Counts source characters, excluding Unicode whitespace.
pub(crate) fn nonspace_char_count(text: &str) -> usize {
    text.chars().filter(|ch| !ch.is_whitespace()).count()
}

/// Resolves a zero-based source line to UTF-8 byte offsets, excluding its line ending.
/// A final empty line remains addressable by editor cursors.
pub(crate) fn line_byte_range(text: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let mut current = 0;
    let mut start = 0;
    for chunk in text.split_inclusive('\n') {
        if current == line {
            let trimmed = chunk.trim_end_matches(['\r', '\n']);
            return Some(start..start + trimmed.len());
        }
        start += chunk.len();
        current += 1;
    }
    (current == line).then_some(start..text.len())
}

/// Reads UTF-8 source and bounds the read even if the file grows after the metadata check.
pub fn read_document_at(path: &Path) -> io::Result<DiskDocument> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    validate_text_size(len)?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_TEXT_DOCUMENT_BYTES + 1).read_to_end(&mut bytes)?;
    validate_text_size(bytes.len() as u64)?;
    reject_binary_text(&bytes)?;
    let text = String::from_utf8(bytes).map_err(|_| io::Error::new(
        io::ErrorKind::InvalidData,
        crate::i18n::workspace::ERR_NON_UTF8_TEXT.get(),
    ))?;
    let revision = sha256_hex(text.as_bytes());
    Ok(DiskDocument { text, revision })
}

pub fn save_document(
    root: &Path,
    relative: &str,
    text: &str,
    expected_revision: &str,
) -> io::Result<Result<DiskDocument, DiskDocument>> {
    save_document_at(&project_path(root, relative)?, text, expected_revision)
}

/// Saves a default-space document only when its on-disk revision still matches.
pub fn save_document_at(
    path: &Path,
    text: &str,
    expected_revision: &str,
) -> io::Result<Result<DiskDocument, DiskDocument>> {
    let current = read_document_at(path)?;
    if current.revision != expected_revision {
        return Ok(Err(current));
    }
    // Keep every successfully saved document readable through the same entry point.
    validate_text_size(text.len() as u64)?;
    reject_binary_text(text.as_bytes())?;
    fs::write(path, text.as_bytes())?;
    Ok(Ok(DiskDocument {
        text: text.to_owned(),
        revision: sha256_hex(text.as_bytes()),
    }))
}

pub fn create_file(root: &Path, relative: &str) -> io::Result<File> {
    File::options()
        .write(true)
        .create_new(true)
        .open(creation_path(root, relative)?)
}

fn creation_path(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let path = Path::new(relative);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if path.is_absolute()
        || !is_creatable(path)
        || name.is_empty()
        || name == "."
        || name == ".."
        || name.chars().any(|char| "<>:\"|?*".contains(char))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_INVALID_PROJECT_FILENAME.get(),
        ));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(
            || Ok(dunce::canonicalize(root)?),
            |parent| project_path(root, &parent.to_string_lossy()),
        )?;
    Ok(parent.join(name))
}

/// Captured on the creation handle, before another file can take its place.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NewFileStamp {
    identity: (u64, u64),
    modified: std::time::SystemTime,
}

impl NewFileStamp {
    pub(crate) fn read(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        #[cfg(windows)]
        let identity = {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // The borrowed handle remains open throughout the synchronous call.
            unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
                .map_err(io::Error::other)?;
            (info.dwVolumeSerialNumber as u64, (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64)
        };
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        };
        Ok(Self { identity, modified: metadata.modified()? })
    }
}

pub fn create_untitled_in(
    root: &Path,
    folder: Option<&str>,
    make_name: impl Fn(Option<usize>) -> String,
) -> io::Result<ProjectFile> {
    create_untitled_open(root, folder, make_name).map(|(file, _)| file)
}

fn untitled_paths(
    folder: Option<&str>,
    make_name: impl Fn(Option<usize>) -> String,
) -> impl FnMut() -> String {
    let prefix = folder
        .map(|folder| folder.trim().trim_matches(['/', '\\']))
        .filter(|folder| !folder.is_empty());
    let mut number = 0;
    move || {
        number += 1;
        let name = make_name((number > 1).then_some(number));
        match prefix {
            Some(folder) => format!("{folder}/{name}"),
            None => name,
        }
    }
}

fn created_file(path: String) -> ProjectFile {
    ProjectFile { kind: FileKind::for_open_path(Path::new(&path)), path }
}

pub(crate) fn create_untitled_open(
    root: &Path,
    folder: Option<&str>,
    make_name: impl Fn(Option<usize>) -> String,
) -> io::Result<(ProjectFile, File)> {
    let mut next_path = untitled_paths(folder, make_name);
    loop {
        let path = next_path();
        match create_file(root, &path) {
            Ok(handle) => return Ok((created_file(path), handle)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

pub fn create_markdown_in(root: &Path, folder: Option<&str>) -> io::Result<(ProjectFile, File)> {
    create_untitled_open(root, folder, crate::i18n::workspace::untitled_md)
}

pub fn create_drawio_in(root: &Path, folder: Option<&str>) -> io::Result<ProjectFile> {
    create_untitled_in(root, folder, crate::i18n::workspace::untitled_drawio)
}

pub(crate) fn create_initialized_in(
    root: &Path,
    folder: Option<&str>,
    make_name: impl Fn(Option<usize>) -> String,
    content: &str,
) -> io::Result<ProjectFile> {
    let mut next_path = untitled_paths(folder, make_name);
    let mut path = next_path();
    let mut target = creation_path(root, &path)?;
    let mut staged = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
    staged.write_all(content.as_bytes())?;
    loop {
        match staged.persist_noclobber(&target) {
            Ok(_) => return Ok(created_file(path)),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                staged = error.file;
                path = next_path();
                target = creation_path(root, &path)?;
            }
            Err(error) => return Err(error.error),
        }
    }
}

pub fn create_unique_base_in(
    root: &Path,
    folder: Option<&str>,
    stem: &str,
    json: &str,
) -> io::Result<ProjectFile> {
    let clean_stem = stem
        .trim()
        .trim_end_matches(".base")
        .chars()
        .map(|ch| if ch == '/' || ch == '\\' || "<>:\"|?*".contains(ch) { '_' } else { ch })
        .collect::<String>();
    let base_stem = if clean_stem.is_empty() {
        "database".to_owned()
    } else {
        clean_stem
    };
    create_initialized_in(root, folder, |n| match n {
        None => format!("{base_stem}.base"),
        Some(num) => format!("{base_stem} {num}.base"),
    }, json)
}

pub fn create_named_canvas_in(
    root: &Path,
    folder: Option<&str>,
    raw_name: &str,
) -> io::Result<ProjectFile> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed
            .chars()
            .any(|ch| ch == '/' || ch == '\\' || "<>:\"|?*".contains(ch))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_INVALID_FILENAME_EXT.get(),
        ));
    }
    let filename = if is_canvas(trimmed) {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.canvas")
    };
    let clean_folder = folder
        .map(|s| s.trim().trim_matches(['/', '\\']))
        .filter(|s| !s.is_empty());
    let parent = match clean_folder {
        Some(dir) => project_path(root, dir)?,
        None => dunce::canonicalize(root)?,
    };
    let full = parent.join(&filename);
    if !full.exists() {
        fs::write(&full, folio_canvas::SceneFile::empty_json())?;
    }
    let rel = match clean_folder {
        Some(dir) => format!("{dir}/{filename}"),
        None => filename,
    };
    Ok(ProjectFile {
        kind: FileKind::Canvas,
        path: rel,
    })
}

pub fn rename_file(root: &Path, relative: &str, name: &str) -> io::Result<String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|char| char == '/' || char == '\\' || "<>:\"|?*".contains(char))
        || !is_relevant(Path::new(name))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_INVALID_FILENAME_EXT.get(),
        ));
    }
    let source = project_path(root, relative)?;
    let destination = source.with_file_name(name);
    relocate_file_without_replacing(&source, &destination)?;
    let parent = Path::new(relative)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    Ok(parent.map_or_else(
        || name.to_owned(),
        |parent| format!("{}/{}", parent.to_string_lossy().replace('\\', "/"), name),
    ))
}

fn relocate_file_without_replacing(source: &Path, destination: &Path) -> io::Result<()> {
    fs::hard_link(source, destination)?;
    fs::remove_file(source)
}

pub(crate) struct ProjectFileMove {
    source: PathBuf,
    target: PathBuf,
    pub(crate) old_key: String,
    pub(crate) new_key: String,
}

impl ProjectFileMove {
    /// Execute one preflighted move; still refuse a target created after preflight.
    pub(crate) fn apply(&self) -> io::Result<()> {
        relocate_file_without_replacing(&self.source, &self.target)
    }

    pub(crate) fn paths(&self) -> (&Path, &Path) {
        (&self.source, &self.target)
    }
}

/// Validate a complete selection before publishing any file to the destination.
pub(crate) fn plan_project_file_moves<'a>(
    root: &Path,
    sources: impl IntoIterator<Item = &'a str>,
    folder: &str,
) -> io::Result<Vec<ProjectFileMove>> {
    let destination = project_path(root, if folder.is_empty() { "." } else { folder })?;
    let mut moves = Vec::new();
    let mut targets = BTreeSet::new();
    for relative in sources {
        let source = project_path(root, relative)?;
        let name = source.file_name().filter(|_| source.is_file()).ok_or_else(|| io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_SOURCE_NOT_IN_PROJECT.get(),
        ))?;
        let target = destination.join(name);
        if source == target {
            continue;
        }
        let occupied = match target.symlink_metadata() {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if occupied || !targets.insert(target.to_string_lossy().to_lowercase()) {
            return Err(io::Error::other(crate::i18n::workspace::err_target_exists_unmoved(&target)));
        }
        let new_key = Path::new(folder).join(name).to_string_lossy().replace('\\', "/");
        let old_key = relative.replace('\\', "/");
        moves.push(ProjectFileMove { source, target, old_key, new_key });
    }
    Ok(moves)
}

pub fn create_folder(root: &Path, relative: &str) -> io::Result<()> {
    let relative = relative.trim().trim_matches(['/', '\\']);
    let path = Path::new(relative);
    if relative.is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
        || relative.chars().any(|char| "<>:\"|?*".contains(char))
        || path.components().any(|part| {
            EXCLUDED_DIRECTORIES
                .iter()
                .any(|name| part.as_os_str() == *name)
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_INVALID_FOLDER_NAME.get(),
        ));
    }
    let canonical_root = dunce::canonicalize(root)?;
    let target = canonical_root.join(path);
    if target.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            crate::i18n::workspace::ERR_NAME_ALREADY_EXISTS.get(),
        ));
    }
    fs::create_dir_all(target)
}

/// Move a whole directory within one canonical project root, without merging or replacing a target.
pub fn move_folder_into(root: &Path, relative: &str, folder: &str) -> io::Result<String> {
    let root = dunce::canonicalize(root)?;
    let source = project_path(&root, relative)?;
    let destination = project_path(&root, if folder.is_empty() { "." } else { folder })?;
    if source == root || !source.is_dir() || !destination.is_dir() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get()));
    }
    if destination.starts_with(&source) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::i18n::workspace::ERR_MOVE_FOLDER_INTO_SELF.get()));
    }
    // Both existing paths were resolved inside root; appending one filename keeps the target inside it too.
    let target = destination.join(source.file_name().expect("non-root folder has a name"));
    if source == target {
        return Ok(relative.to_owned());
    }
    if target.try_exists()? {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, crate::i18n::workspace::ERR_TARGET_EXISTS_UNMOVED.get()));
    }
    fs::rename(&source, &target)?;
    Ok(target.strip_prefix(&root).expect("validated project destination").to_string_lossy().replace('\\', "/"))
}

pub fn rename_folder(root: &Path, relative: &str, name: &str) -> io::Result<String> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|char| char == '/' || char == '\\' || "<>:\"|?*".contains(char))
        || EXCLUDED_DIRECTORIES.contains(&name)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_INVALID_FOLDER_NAME.get(),
        ));
    }
    let source = project_path(root, relative)?;
    if !source.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(),
        ));
    }
    let current_name = source
        .file_name()
        .and_then(|part| part.to_str())
        .unwrap_or_default();
    let parent = Path::new(relative)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let renamed = parent.map_or_else(
        || name.to_owned(),
        |parent| format!("{}/{}", parent.to_string_lossy().replace('\\', "/"), name),
    );
    if current_name == name {
        return Ok(renamed);
    }
    let destination = source.with_file_name(name);
    if !current_name.eq_ignore_ascii_case(name) && destination.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            crate::i18n::workspace::ERR_NAME_ALREADY_EXISTS.get(),
        ));
    }
    fs::rename(&source, &destination)?;
    Ok(renamed)
}

fn split_copy_file_name(file_name: &str) -> (&str, &str) {
    if is_drawio_svg(Path::new(file_name)) {
        let ext_len = ".drawio.svg".len();
        if file_name.len() > ext_len {
            return (&file_name[..file_name.len() - ext_len], &file_name[file_name.len() - ext_len..]);
        }
    }
    if let Some(dot) = file_name.rfind('.')
        && dot > 0
    {
        return (&file_name[..dot], &file_name[dot..]);
    }
    (file_name, "")
}

fn path_occupied(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn unique_copy_file_target(
    dest_dir: &Path,
    file_name: &str,
    force_suffix: bool,
    suffix_word: &str,
) -> io::Result<PathBuf> {
    if !force_suffix {
        let direct = dest_dir.join(file_name);
        if !path_occupied(&direct)? {
            return Ok(direct);
        }
    }
    let (stem, ext) = split_copy_file_name(file_name);
    for index in 1usize.. {
        let candidate_name = if index == 1 {
            format!("{stem} {suffix_word}{ext}")
        } else {
            format!("{stem} {suffix_word} {index}{ext}")
        };
        let candidate = dest_dir.join(candidate_name);
        if !path_occupied(&candidate)? {
            return Ok(candidate);
        }
    }
    unreachable!("unbounded range always produces a unique copy target")
}

fn unique_copy_folder_target(
    dest_dir: &Path,
    folder_name: &str,
    force_suffix: bool,
    suffix_word: &str,
) -> io::Result<PathBuf> {
    if !force_suffix {
        let direct = dest_dir.join(folder_name);
        if !path_occupied(&direct)? {
            return Ok(direct);
        }
    }
    for index in 1usize.. {
        let candidate_name = if index == 1 {
            format!("{folder_name} {suffix_word}")
        } else {
            format!("{folder_name} {suffix_word} {index}")
        };
        let candidate = dest_dir.join(candidate_name);
        if !path_occupied(&candidate)? {
            return Ok(candidate);
        }
    }
    unreachable!("unbounded range always produces a unique folder copy target")
}

/// Copy one project file into `folder` (empty for project root) without overwriting existing files.
pub fn copy_project_file(
    root: &Path,
    relative: &str,
    folder: &str,
    force_suffix: bool,
    suffix_word: &str,
) -> io::Result<String> {
    let canonical_root = dunce::canonicalize(root)?;
    let source = project_path(&canonical_root, relative)?;
    let name = source
        .file_name()
        .filter(|_| source.is_file())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::workspace::ERR_SOURCE_NOT_IN_PROJECT.get(),
            )
        })?
        .to_string_lossy()
        .into_owned();
    let destination = project_path(&canonical_root, if folder.is_empty() { "." } else { folder })?;
    if !destination.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(),
        ));
    }
    let same_dir = source.parent() == Some(destination.as_path());
    let target = unique_copy_file_target(&destination, &name, force_suffix || same_dir, suffix_word)?;
    let mut staged = tempfile::NamedTempFile::new_in(&destination)?;
    io::copy(&mut fs::File::open(&source)?, staged.as_file_mut())?;
    staged.persist_noclobber(&target).map_err(|error| error.error)?;
    Ok(target
        .strip_prefix(&canonical_root)
        .expect("validated project destination")
        .to_string_lossy()
        .replace('\\', "/"))
}

fn copy_dir_contents_recursive(source: &Path, target: &Path) -> io::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if file_type.is_dir() {
            if name
                .to_str()
                .is_some_and(|part| EXCLUDED_DIRECTORIES.contains(&part))
            {
                continue;
            }
            let child_target = target.join(&name);
            fs::create_dir(&child_target)?;
            copy_dir_contents_recursive(&entry.path(), &child_target)?;
        } else if file_type.is_file() {
            let child_target = target.join(&name);
            let mut staged = tempfile::NamedTempFile::new_in(target)?;
            io::copy(&mut fs::File::open(entry.path())?, staged.as_file_mut())?;
            staged
                .persist_noclobber(&child_target)
                .map_err(|error| error.error)?;
        }
    }
    Ok(())
}

/// Copy one project folder into `folder` (empty for project root), skipping excluded directories and symlinks.
pub fn copy_project_folder(
    root: &Path,
    relative: &str,
    folder: &str,
    force_suffix: bool,
    suffix_word: &str,
) -> io::Result<String> {
    let canonical_root = dunce::canonicalize(root)?;
    let source = project_path(&canonical_root, relative)?;
    let destination = project_path(&canonical_root, if folder.is_empty() { "." } else { folder })?;
    if source == canonical_root || !source.is_dir() || !destination.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(),
        ));
    }
    if destination.starts_with(&source) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::workspace::ERR_COPY_FOLDER_INTO_SELF.get(),
        ));
    }
    let name = source
        .file_name()
        .expect("non-root folder has a name")
        .to_string_lossy()
        .into_owned();
    let same_dir = source.parent() == Some(destination.as_path());
    let target = unique_copy_folder_target(&destination, &name, force_suffix || same_dir, suffix_word)?;
    fs::create_dir(&target)?;
    if let Err(error) = copy_dir_contents_recursive(&source, &target) {
        let _ = fs::remove_dir_all(&target);
        return Err(error);
    }
    Ok(target
        .strip_prefix(&canonical_root)
        .expect("validated project destination")
        .to_string_lossy()
        .replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn failed_publication_leaves_no_placeholder_or_staging_file() {
        let dir = tempdir().unwrap();
        let stem = "x".repeat(300);
        assert!(create_unique_base_in(dir.path(), None, &stem, "view").is_err());
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn saved_view_keeps_its_contents_and_skips_existing_names() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("a_b.base"), "old").unwrap();
        let json = r#"{"views":[{"id":"custom","name":"Custom","sorts":[{"column":"$title"}]}]}"#;
        let file = create_unique_base_in(dir.path(), None, "a/b.base", json).unwrap();
        assert_eq!(file.path, "a_b 2.base");
        assert_eq!(fs::read_to_string(dir.path().join(file.path)).unwrap(), json);
        assert_eq!(fs::read_to_string(dir.path().join("a_b.base")).unwrap(), "old");
    }

    #[test]
    fn quick_notes_number_without_overwriting_existing_content() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("未命名.md"), "existing").unwrap();
        fs::write(temp.path().join("未命名3.md"), "third").unwrap();
        assert_eq!(create_markdown_in(temp.path(), None).unwrap().0.path, "未命名2.md");
        assert_eq!(create_markdown_in(temp.path(), None).unwrap().0.path, "未命名4.md");
        assert_eq!(fs::read_to_string(temp.path().join("未命名.md")).unwrap(), "existing");
    }

    #[test]
    fn renamed_markdown_keeps_body_and_accepts_unsaved_draft() {
        let temp = tempdir().unwrap();
        let (note, _) = create_markdown_in(temp.path(), None).unwrap();
        fs::write(temp.path().join(&note.path), "# Independent heading\n\nbody").unwrap();
        let disk = read_document(temp.path(), &note.path).unwrap();
        let renamed = rename_file(temp.path(), &note.path, "读书笔记.md").unwrap();
        assert_eq!(read_document(temp.path(), &renamed).unwrap().text, disk.text);
        save_document(temp.path(), &renamed, "unsaved draft", &disk.revision).unwrap().unwrap();
        assert_eq!(fs::read_to_string(temp.path().join(&renamed)).unwrap(), "unsaved draft");
        assert!(!temp.path().join(&note.path).exists());
        fs::write(temp.path().join("occupied.md"), "keep").unwrap();
        assert!(rename_file(temp.path(), &renamed, "occupied.md").is_err());
        assert_eq!(fs::read_to_string(temp.path().join("occupied.md")).unwrap(), "keep");
        assert!(temp.path().join(renamed).exists());
    }

    #[test]
    fn listing_filters_build_directories_and_sorts_nested_supported_files() {
        let temp = tempdir().unwrap();
        fs::create_dir_all(temp.path().join("chapters")).unwrap();
        fs::create_dir_all(temp.path().join("build")).unwrap();
        fs::create_dir_all(temp.path().join("Appendices/empty")).unwrap();
        fs::write(temp.path().join("chapters/intro.tex"), "source").unwrap();
        fs::write(temp.path().join("image.png"), "asset").unwrap();
        fs::write(temp.path().join("build/ignored.tex"), "generated").unwrap();
        fs::write(temp.path().join("notes.exe"), "unsupported").unwrap();
        fs::write(temp.path().join("main.rs"), "unsupported").unwrap();
        fs::write(temp.path().join("Makefile"), "unsupported").unwrap();
        fs::write(temp.path().join(".gitignore"), "unsupported").unwrap();
        fs::write(temp.path().join("note.MD"), "markdown").unwrap();
        fs::write(temp.path().join("note.mdx"), "source").unwrap();
        fs::write(temp.path().join("board.canvas"), "{}").unwrap();
        fs::write(temp.path().join("draft.txt"), "plain text").unwrap();
        fs::write(temp.path().join(".latexmkrc"), "latex config").unwrap();
        fs::write(temp.path().join("diagram.svg"), "<svg/>").unwrap();
        let diagram = rename_file(temp.path(), "diagram.svg", "diagram.DRAWIO.SVG").unwrap();
        assert_eq!(diagram, "diagram.DRAWIO.SVG");

        let (files, folders) = list_project(temp.path()).unwrap();
        assert_eq!(folders, ["Appendices", "Appendices/empty", "chapters"]);
        assert_eq!(
            files
                .iter()
                .map(|file| (file.path.as_str(), file.kind))
                .collect::<Vec<_>>(),
            [
                (".latexmkrc", FileKind::Text),
                ("board.canvas", FileKind::Canvas),
                ("chapters/intro.tex", FileKind::Text),
                ("diagram.DRAWIO.SVG", FileKind::Drawio),
                ("draft.txt", FileKind::Text),
                ("image.png", FileKind::Image),
                ("note.MD", FileKind::Markdown),
            ]
        );
    }

    #[test]
    fn save_compares_the_current_disk_revision_before_writing() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("main.tex"), "first").unwrap();
        let original = read_document(temp.path(), "main.tex").unwrap();
        fs::write(temp.path().join("main.tex"), "external").unwrap();

        let conflict = save_document(temp.path(), "main.tex", "draft", &original.revision)
            .unwrap()
            .unwrap_err();
        assert_eq!(conflict.text, "external");
        assert_eq!(
            fs::read_to_string(temp.path().join("main.tex")).unwrap(),
            "external"
        );
        assert_eq!(
            save_document(temp.path(), "main.tex", "draft", &conflict.revision)
                .unwrap()
                .unwrap()
                .text,
            "draft"
        );
    }

    #[test]
    fn paths_cannot_escape_the_selected_project() {
        let temp = tempdir().unwrap();
        let outside = temp.path().join("outside.tex");
        fs::write(&outside, "secret").unwrap();
        let project = temp.path().join("project");
        fs::create_dir(&project).unwrap();
        assert_eq!(
            project_path(&project, "../outside.tex").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(project_path(&project, "outside.tex").is_err());
    }

    #[test]
    fn folder_rename_preserves_contents_and_rejects_invalid_names() {
        let temp = tempdir().unwrap();
        fs::create_dir_all(temp.path().join("parent/old_dir")).unwrap();
        fs::create_dir_all(temp.path().join("parent/occupied")).unwrap();
        fs::write(temp.path().join("parent/old_dir/note.md"), "hello").unwrap();

        let renamed = rename_folder(temp.path(), "parent/old_dir", "new_dir").unwrap();
        assert_eq!(renamed, "parent/new_dir");
        assert!(!temp.path().join("parent/old_dir").exists());
        assert_eq!(
            fs::read_to_string(temp.path().join("parent/new_dir/note.md")).unwrap(),
            "hello"
        );
        assert!(rename_folder(temp.path(), &renamed, "occupied").is_err());
        assert!(rename_folder(temp.path(), &renamed, "bad/name").is_err());
        assert!(rename_folder(temp.path(), &renamed, ".git").is_err());
    }

    #[test]
    fn conflicting_destination_rejects_the_whole_selection_before_moving() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("archive")).unwrap();
        fs::write(root.join("first.md"), "first").unwrap();
        fs::write(root.join("second.md"), "second").unwrap();
        fs::write(root.join("archive/second.md"), "existing").unwrap();

        assert!(plan_project_file_moves(root, ["first.md", "second.md"], "archive").is_err());
        assert!(!root.join("archive/first.md").exists());
        assert_eq!(fs::read_to_string(root.join("first.md")).unwrap(), "first");
        assert_eq!(fs::read_to_string(root.join("second.md")).unwrap(), "second");
        assert_eq!(fs::read_to_string(root.join("archive/second.md")).unwrap(), "existing");
    }

    #[test]
    fn a_file_created_after_move_preflight_is_not_overwritten() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("archive")).unwrap();
        fs::write(root.join("note.md"), "original").unwrap();
        let plan = plan_project_file_moves(root, ["note.md"], "archive").unwrap();
        fs::write(root.join("archive/note.md"), "new target").unwrap();

        assert!(plan[0].apply().is_err());
        assert_eq!(fs::read_to_string(root.join("note.md")).unwrap(), "original");
        assert_eq!(fs::read_to_string(root.join("archive/note.md")).unwrap(), "new target");
    }

    #[test]
    fn percent_decode_decodes_utf8_and_preserves_plus() {
        assert_eq!(percent_decode("hello%20world+1.md"), "hello world+1.md");
        assert_eq!(percent_decode("%E7%AC%94%E8%AE%B0.md"), "笔记.md");
        assert_eq!(percent_decode("bad%ZZ%2"), "bad%ZZ%2");
    }

    #[test]
    fn drawio_and_drawio_svg_are_relevant_assets() {
        let temp = tempdir().unwrap();
        let created = create_drawio_in(temp.path(), None).unwrap();
        assert_eq!(created.kind, FileKind::Drawio);
        assert!(created.path.ends_with(".drawio"));
        assert!(is_relevant(Path::new("diagram.drawio")));
        assert!(is_relevant(Path::new("diagram.drawio.svg")));
        assert!(!is_text(Path::new("diagram.drawio")));
        assert!(!is_text(Path::new("diagram.drawio.svg")));
        assert!(is_relevant(Path::new("plain.svg")));
        assert!(!is_text(Path::new("plain.svg")));
    }

    #[test]
    fn create_file_rejects_readonly_assets_and_allows_editable_types() {
        let temp = tempdir().unwrap();
        assert!(create_file(temp.path(), "note.md").is_ok());
        assert!(create_file(temp.path(), "paper.tex").is_ok());
        assert!(create_file(temp.path(), "chart.drawio").is_ok());
        assert!(create_file(temp.path(), "chart.drawio.svg").is_ok());
        assert!(create_file(temp.path(), ".latexmkrc").is_ok());
        assert!(create_file(temp.path(), "draft.txt").is_ok());

        for readonly in [
            "doc.pdf",
            "photo.png",
            "cover.jpg",
            "page.html",
            "index.htm",
            "bad.exe",
            "script.py",
        ] {
            assert_eq!(
                create_file(temp.path(), readonly).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "expected {readonly} to be rejected"
            );
            assert!(!temp.path().join(readonly).exists());
        }
    }

    #[test]
    fn untitled_preset_creation_numbers_without_overwriting() {
        let temp = tempdir().unwrap();
        let first = create_untitled_in(temp.path(), None, |n| {
            crate::i18n::workspace::untitled_ext("tex", n)
        })
        .unwrap();
        let second = create_untitled_in(temp.path(), None, |n| {
            crate::i18n::workspace::untitled_ext("tex", n)
        })
        .unwrap();
        assert_eq!(first.path, "未命名.tex");
        assert_eq!(first.kind, FileKind::Text);
        assert_eq!(second.path, "未命名2.tex");
        assert_eq!(second.kind, FileKind::Text);
    }

    #[test]
    fn create_named_canvas_creates_in_root_and_subfolder() {
        let temp = tempdir().unwrap();
        let root_file = create_named_canvas_in(temp.path(), None, "导图").unwrap();
        assert_eq!(root_file.path, "导图.canvas");
        assert!(temp.path().join("导图.canvas").is_file());

        fs::create_dir_all(temp.path().join("Notes/第一章")).unwrap();
        let nested = create_named_canvas_in(temp.path(), Some("Notes/第一章"), "复杂度.canvas").unwrap();
        assert_eq!(nested.path, "Notes/第一章/复杂度.canvas");
        assert!(temp.path().join("Notes/第一章/复杂度.canvas").is_file());
    }

    #[test]
    fn generic_source_and_special_files_are_not_supported() {
        assert!(!is_relevant(Path::new("src/index.ts")));
        assert!(!is_relevant(Path::new("src/main.rs")));
        assert!(!is_relevant(Path::new("scripts/build.py")));
        assert!(!is_relevant(Path::new("Dockerfile")));
        assert!(!is_relevant(Path::new("Makefile")));
        assert!(!is_relevant(Path::new(".gitignore")));
        assert!(!is_relevant(Path::new("note.mdx")));
        assert!(!is_relevant(Path::new("shader.wgsl")));
        assert!(!supported_dialog_extensions().contains(&"wgsl".to_owned()));
    }

    #[test]
    fn tex_classifier_matches_case_insensitive_tex_sources_only() {
        assert!(is_tex(Path::new("chapters/Main.TEX")));
        assert!(!is_tex(Path::new("chapters/notes.md")));
        assert!(!is_tex(Path::new("chapters/Main.ltx")));
    }

    #[test]
    fn read_document_rejects_binary_and_oversized_files() {
        let temp = tempdir().unwrap();
        let binary = temp.path().join("fake.ts");
        fs::write(&binary, b"const a = 1;\0\x01\x02").unwrap();
        assert_eq!(
            read_document_at(&binary).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        let huge = temp.path().join("huge.ts");
        let file = File::create(&huge).unwrap();
        file.set_len(MAX_TEXT_DOCUMENT_BYTES + 1).unwrap();
        assert_eq!(
            read_document_at(&huge).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn copy_project_file_generates_unique_names_and_preserves_drawio_svg_ext() {
        let temp = tempdir().unwrap();
        fs::create_dir_all(temp.path().join("notes")).unwrap();
        fs::create_dir_all(temp.path().join("archive")).unwrap();
        fs::write(temp.path().join("notes/heap.md"), "# Heap").unwrap();
        fs::write(temp.path().join("notes/flow.drawio.svg"), "<svg/>").unwrap();

        let dup1 = copy_project_file(temp.path(), "notes/heap.md", "notes", true, "Copy").unwrap();
        assert_eq!(dup1, "notes/heap Copy.md");
        let dup2 = copy_project_file(temp.path(), "notes/heap.md", "notes", false, "Copy").unwrap();
        assert_eq!(dup2, "notes/heap Copy 2.md");

        let moved_copy = copy_project_file(temp.path(), "notes/heap.md", "archive", false, "Copy").unwrap();
        assert_eq!(moved_copy, "archive/heap.md");
        assert_eq!(fs::read_to_string(temp.path().join("archive/heap.md")).unwrap(), "# Heap");

        let drawio_dup = copy_project_file(temp.path(), "notes/flow.drawio.svg", "notes", true, "Copy").unwrap();
        assert_eq!(drawio_dup, "notes/flow Copy.drawio.svg");
    }

    #[test]
    fn copy_project_folder_copies_recursively_skips_excluded_and_blocks_self_descendant() {
        let temp = tempdir().unwrap();
        fs::create_dir_all(temp.path().join("src_dir/sub")).unwrap();
        fs::create_dir_all(temp.path().join("src_dir/.folio")).unwrap();
        fs::write(temp.path().join("src_dir/a.md"), "A").unwrap();
        fs::write(temp.path().join("src_dir/sub/b.md"), "B").unwrap();
        fs::write(temp.path().join("src_dir/.folio/annotations.json"), "{}").unwrap();
        fs::create_dir_all(temp.path().join("dest")).unwrap();

        let copied = copy_project_folder(temp.path(), "src_dir", "dest", false, "Copy").unwrap();
        assert_eq!(copied, "dest/src_dir");
        assert_eq!(fs::read_to_string(temp.path().join("dest/src_dir/a.md")).unwrap(), "A");
        assert_eq!(fs::read_to_string(temp.path().join("dest/src_dir/sub/b.md")).unwrap(), "B");
        assert!(!temp.path().join("dest/src_dir/.folio").exists());

        let dup = copy_project_folder(temp.path(), "src_dir", "", true, "Copy").unwrap();
        assert_eq!(dup, "src_dir Copy");

        let into_self = copy_project_folder(temp.path(), "src_dir", "src_dir", false, "Copy");
        assert_eq!(into_self.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        let into_child = copy_project_folder(temp.path(), "src_dir", "src_dir/sub", false, "Copy");
        assert_eq!(into_child.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}
