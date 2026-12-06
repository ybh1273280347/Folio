use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::{OnceLock, RwLock},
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

    /// An already open source remains editable if its custom extension is removed.
    pub(crate) fn for_open_path(path: &Path) -> Self {
        relevant_kind(path).unwrap_or(Self::Text)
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
    ("latex", &["tex", "ltx", "sty", "cls", "bib"]),
    ("markdown", &["mdx"]),
    ("json", &["json", "jsonc", "json5"]),
    ("yaml", &["yaml", "yml"]),
    ("toml", &["toml"]),
    ("typescript", &["ts", "mts", "cts"]),
    ("tsx", &["tsx"]),
    ("javascript", &["js", "mjs", "cjs"]),
    ("jsx", &["jsx"]),
    ("rust", &["rs"]),
    ("python", &["py", "pyi"]),
    ("go", &["go"]),
    ("java", &["java"]),
    ("kotlin", &["kt", "kts"]),
    ("c", &["c", "h"]),
    ("cpp", &["cpp", "cc", "cxx", "hpp", "hh", "hxx"]),
    ("csharp", &["cs"]),
    ("swift", &["swift"]),
    ("ruby", &["rb"]),
    ("php", &["php"]),
    ("lua", &["lua"]),
    ("scala", &["scala"]),
    ("dart", &["dart"]),
    ("css", &["css"]),
    ("scss", &["scss", "sass"]),
    ("less", &["less"]),
    ("bash", &["sh", "bash", "zsh", "fish"]),
    ("powershell", &["ps1", "psm1"]),
    ("batch", &["bat", "cmd"]),
    ("sql", &["sql"]),
    ("graphql", &["graphql", "gql"]),
    ("xml", &["xml", "xsl", "xsd"]),
    ("ini", &["ini", "conf", "cfg", "properties"]),
    ("diff", &["diff", "patch"]),
    ("makefile", &["mk"]),
    ("dockerfile", &["dockerfile"]),
    ("plaintext", &[
        "bst", "bbx", "cbx", "def", "clo", "ist", "glsdefs", "txt", "rst", "adoc", "org",
        "csv", "tsv", "dat", "tikz", "pgf", "asy", "eps", "env", "log",
        "vue", "svelte", "astro", "zig", "ex", "exs", "erl", "hs", "ml", "mli", "r", "jl",
        "proto", "cmake", "gradle", "tf", "hcl", "nix", "prisma",
    ]),
];

const NAMED_SOURCE_FORMATS: &[(&str, &[&str])] = &[
    ("makefile", &["Makefile", "GNUmakefile"]),
    ("dockerfile", &["Dockerfile", "Containerfile"]),
];

const SPECIAL_TEXT_FILENAMES: &[&str] = &[
    ".latexmkrc",
    "Justfile",
    "Procfile",
    "LICENSE",
    "README",
    "CHANGELOG",
    "CONTRIBUTING",
    "AUTHORS",
    "NOTICE",
    ".gitignore",
    ".gitattributes",
    ".gitmodules",
    ".editorconfig",
    ".prettierrc",
    ".eslintrc",
    ".npmrc",
    ".nvmrc",
    ".dockerignore",
    ".env",
    ".env.example",
    ".env.local",
];

const DOCUMENT_FORMATS: &[(FileKind, &[&str])] = &[
    (FileKind::Markdown, &["md"]),
    (FileKind::Canvas, &["canvas"]),
    (FileKind::Base, &["base"]),
    (FileKind::Pdf, &["pdf"]),
    (FileKind::Html, &["html", "htm"]),
    (FileKind::Drawio, &["drawio"]),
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

fn extra_text_extensions_store() -> &'static RwLock<BTreeSet<String>> {
    static STORE: OnceLock<RwLock<BTreeSet<String>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(BTreeSet::new()))
}

fn normalize_extra_extension(raw: &str) -> Option<String> {
    let ext = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty()
        || ext.len() > 24
        || !ext
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'_'))
        || DOCUMENT_FORMATS.iter().any(|(kind, extensions)| !kind.is_text() && extensions.contains(&ext.as_str()))
    {
        return None;
    }
    Some(ext)
}

pub fn sanitize_extra_text_extensions(raw: impl IntoIterator<Item = String>) -> Vec<String> {
    let set: BTreeSet<String> = raw
        .into_iter()
        .filter_map(|item| normalize_extra_extension(&item))
        .collect();
    set.into_iter().collect()
}

pub fn parse_extra_text_extensions(raw: &str) -> Vec<String> {
    let tokens = raw
        .split(|ch: char| matches!(ch, ',' | '，' | ';' | '；') || ch.is_whitespace())
        .map(str::to_owned);
    sanitize_extra_text_extensions(tokens)
}

pub fn format_extra_text_extensions(extensions: &[String]) -> String {
    extensions.join(", ")
}

pub fn set_extra_text_extensions(extensions: &[String]) {
    // The settings decoder and text field both supply normalized extensions.
    *extra_text_extensions_store()
        .write()
        .expect("extra text extensions lock poisoned") = extensions.iter().cloned().collect();
}

pub fn supported_dialog_extensions() -> Vec<String> {
    let mut set = BTreeSet::new();
    for ext in DOCUMENT_FORMATS.iter()
        .flat_map(|(_, extensions)| extensions.iter())
        .chain(SOURCE_FORMATS.iter().flat_map(|(_, extensions)| extensions.iter()))
    {
        set.insert((*ext).to_owned());
    }
    for ext in extra_text_extensions_store()
        .read()
        .expect("extra text extensions lock poisoned")
        .iter()
    {
        set.insert(ext.clone());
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

pub(crate) fn is_markdown(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Markdown)
}

pub(crate) fn is_canvas(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Canvas)
}

pub(crate) fn is_base(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Base)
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
        || NAMED_SOURCE_FORMATS.iter().any(|(_, names)| names.contains(&name))
        || SOURCE_FORMATS.iter().any(|(_, extensions)| extensions.contains(&extension))
        || (!extension.is_empty()
            && extra_text_extensions_store()
                .read()
                .expect("extra text extensions lock poisoned")
                .contains(extension)))
    .then_some(FileKind::Text)
}

pub(crate) fn editor_language(path: &Path, kind: FileKind) -> &'static str {
    if kind == FileKind::Markdown {
        return "markdown";
    }
    if kind == FileKind::Base {
        return "json";
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    NAMED_SOURCE_FORMATS.iter().find(|(_, names)| names.contains(&name))
        .or_else(|| SOURCE_FORMATS.iter().find(|(_, extensions)| extensions.contains(&ext.as_str())))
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
    list_project_entries(root, None)
}

/// Lists supported files and all visible folders, including empty folders, from one walk.
pub fn list_project(root: &Path) -> io::Result<(Vec<ProjectFile>, Vec<String>)> {
    let mut folders = Vec::new();
    let files = list_project_entries(root, Some(&mut folders))?;
    folders.sort_by_cached_key(|path| (path.to_lowercase(), path.clone()));
    Ok((files, folders))
}

fn list_project_entries(root: &Path, mut folders: Option<&mut Vec<String>>) -> io::Result<Vec<ProjectFile>> {
    fn visit(
        root: &Path, current: &Path, files: &mut Vec<ProjectFile>, folders: &mut Option<&mut Vec<String>>,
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
                visit(root, &path, files, folders)?;
            } else if file_type.is_file() {
                let entry_path = entry.path();
                let Some(kind) = relevant_kind(&entry_path) else {
                    continue;
                };
                let path = project_entry_path(root, &entry_path);
                files.push(ProjectFile { kind, path });
            }
        }
        Ok(())
    }

    let root = dunce::canonicalize(root)?;
    let mut files = Vec::new();
    visit(&root, &root, &mut files, &mut folders)?;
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

pub fn create_file(root: &Path, relative: &str) -> io::Result<()> {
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
    File::options()
        .write(true)
        .create_new(true)
        .open(parent.join(name))?;
    Ok(())
}

pub fn create_untitled_in(
    root: &Path,
    folder: Option<&str>,
    make_name: impl Fn(Option<usize>) -> String,
) -> io::Result<ProjectFile> {
    let prefix = folder
        .map(|folder| folder.trim().trim_matches(['/', '\\']))
        .filter(|folder| !folder.is_empty());
    let mut number = 1;
    loop {
        let name = make_name((number > 1).then_some(number));
        let relative = match prefix {
            Some(folder) => format!("{folder}/{name}"),
            None => name,
        };
        match create_file(root, &relative) {
            Ok(()) => {
                return Ok(ProjectFile {
                    kind: FileKind::for_open_path(Path::new(&relative)),
                    path: relative,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}

pub fn create_markdown_in(root: &Path, folder: Option<&str>) -> io::Result<ProjectFile> {
    create_untitled_in(root, folder, crate::i18n::workspace::untitled_md)
}

pub fn create_drawio_in(root: &Path, folder: Option<&str>) -> io::Result<ProjectFile> {
    create_untitled_in(root, folder, crate::i18n::workspace::untitled_drawio)
}

pub fn create_canvas_in(root: &Path, folder: Option<&str>) -> io::Result<ProjectFile> {
    let created = create_untitled_in(root, folder, crate::i18n::workspace::untitled_canvas)?;
    if let Ok(path) = project_path(root, &created.path) {
        let _ = fs::write(path, "{\n  \"nodes\": [],\n  \"edges\": []\n}\n");
    }
    Ok(created)
}

pub fn create_base_in(root: &Path, folder: Option<&str>) -> io::Result<ProjectFile> {
    let created = create_untitled_in(root, folder, crate::i18n::workspace::untitled_base)?;
    if let Ok(path) = project_path(root, &created.path)
        && let Ok(json) = crate::database::model::BaseDocument::default_for_folder(folder).to_json()
    {
        let _ = fs::write(path, json);
    }
    Ok(created)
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
    let created = create_untitled_in(root, folder, |n| match n {
        None => format!("{base_stem}.base"),
        Some(num) => format!("{base_stem} {num}.base"),
    })?;
    if let Ok(path) = project_path(root, &created.path) {
        fs::write(path, json)?;
    }
    Ok(created)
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
        fs::write(&full, "{\n  \"nodes\": [],\n  \"edges\": []\n}\n")?;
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
    fs::hard_link(&source, &destination)?;
    fs::remove_file(source)?;
    let parent = Path::new(relative)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    Ok(parent.map_or_else(
        || name.to_owned(),
        |parent| format!("{}/{}", parent.to_string_lossy().replace('\\', "/"), name),
    ))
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

#[cfg(target_os = "windows")]
fn files_app_executable() -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let is_files_default = [
        r"HKCU\Software\Classes\Folder\shell\open\command",
        r"HKCU\Software\Classes\Directory\shell\open\command",
    ]
    .into_iter()
    .any(|key| {
        Command::new("reg")
            .args(["query", key, "/ve"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .is_some_and(|output| {
                let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
                stdout.contains("files.app.launcher.exe")
                    || stdout.contains("files-stable")
                    || stdout.contains("files-preview")
                    || stdout.contains("files-dev")
            })
    });
    if !is_files_default {
        return None;
    }

    let local_app_data = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let windows_apps = local_app_data.join("Microsoft").join("WindowsApps");

    if let Ok(branch) = fs::read_to_string(local_app_data.join("Files").join("Branch.txt")) {
        let alias = branch.trim();
        if !alias.is_empty() {
            let candidate = windows_apps.join(format!("{alias}.exe"));
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }

    for alias in ["files-stable.exe", "files-preview.exe", "files-dev.exe"] {
        let candidate = windows_apps.join(alias);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub fn reveal_path_windows(path: &Path) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    if path.as_os_str().is_empty() {
        return;
    }
    let target = path.to_path_buf();
    std::thread::spawn(move || {
        let normalized = dunce::canonicalize(&target)
            .unwrap_or_else(|_| PathBuf::from(target.to_string_lossy().replace('/', "\\")));
        let has_parent = normalized.parent().is_some();

        if let Some(files_exe) = files_app_executable() {
            let mut command = Command::new(&files_exe);
            if has_parent {
                command.arg("-select").arg(&normalized);
            } else {
                command.arg(&normalized);
            }
            if command.spawn().is_ok() {
                return;
            }
        }

        let mut explorer = Command::new("explorer.exe");
        if has_parent {
            let escaped = normalized.to_string_lossy().replace('"', "");
            explorer.raw_arg(format!("/select,\"{escaped}\""));
        } else {
            explorer.arg(&normalized);
        }
        let _ = explorer.spawn();
    });
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn quick_notes_number_without_overwriting_existing_content() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("未命名.md"), "existing").unwrap();
        fs::write(temp.path().join("未命名3.md"), "third").unwrap();
        assert_eq!(create_markdown_in(temp.path(), None).unwrap().path, "未命名2.md");
        assert_eq!(create_markdown_in(temp.path(), None).unwrap().path, "未命名4.md");
        assert_eq!(fs::read_to_string(temp.path().join("未命名.md")).unwrap(), "existing");
    }

    #[test]
    fn renamed_markdown_keeps_body_and_accepts_unsaved_draft() {
        let temp = tempdir().unwrap();
        let note = create_markdown_in(temp.path(), None).unwrap();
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
        fs::write(temp.path().join("note.MD"), "markdown").unwrap();
        fs::write(temp.path().join("note.mdx"), "source").unwrap();
        fs::write(temp.path().join("board.canvas"), "{}").unwrap();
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
                ("board.canvas", FileKind::Canvas),
                ("chapters/intro.tex", FileKind::Text),
                ("diagram.DRAWIO.SVG", FileKind::Drawio),
                ("image.png", FileKind::Image),
                ("note.MD", FileKind::Markdown),
                ("note.mdx", FileKind::Text),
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

        for readonly in ["doc.pdf", "photo.png", "cover.jpg", "page.html", "index.htm", "bad.exe"] {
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
    fn code_files_and_special_project_files_are_editable_text() {
        for path in [
            "src/index.ts",
            "src/App.tsx",
            "src/main.rs",
            "scripts/build.py",
            "Dockerfile",
            "Makefile",
            ".gitignore",
        ] {
            let p = Path::new(path);
            assert!(is_relevant(p), "expected {path} to be relevant");
            assert!(is_text(p), "expected {path} to be text");
            assert!(is_creatable(p), "expected {path} to be creatable");
        }
    }

    #[test]
    fn extra_text_extensions_parse_and_hot_reload() {
        let parsed = parse_extra_text_extensions(" .WGSL, custom_ext; pdf ， ../bad  foo-bar ");
        assert_eq!(parsed, vec!["custom_ext", "foo-bar", "wgsl"]);

        assert!(!is_relevant(Path::new("shader.wgsl")));
        set_extra_text_extensions(&parsed);
        assert!(is_relevant(Path::new("shader.wgsl")));
        assert!(is_text(Path::new("shader.wgsl")));
        assert!(supported_dialog_extensions().contains(&"wgsl".to_owned()));

        set_extra_text_extensions(&[]);
        assert!(!is_relevant(Path::new("shader.wgsl")));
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
}
