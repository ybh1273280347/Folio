use std::{collections::BTreeSet, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

/// True when `path` is a Folio card note (`.card.md`, case-insensitive, with a non-empty stem).
pub(crate) fn is_card_markdown(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.len() > ".card.md".len() && lower.ends_with(".card.md")
}

pub(crate) fn is_card_markdown_path(path: &str) -> bool {
    is_card_markdown(Path::new(path))
}

/// Convert `foo.card.md` -> `foo.md`. Returns `None` if `file_name` is not a `.card.md` name.
pub(crate) fn card_to_markdown_name(file_name: &str) -> Option<String> {
    let lower = file_name.to_ascii_lowercase();
    if lower.len() <= ".card.md".len() || !lower.ends_with(".card.md") {
        return None;
    }
    let stem = &file_name[..file_name.len() - ".card.md".len()];
    Some(format!("{stem}.md"))
}

/// Convert `foo.md` -> `foo.card.md`. Returns `None` if already `.card.md` or not `.md`.
pub(crate) fn markdown_to_card_name(file_name: &str) -> Option<String> {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".card.md") || lower.len() <= ".md".len() || !lower.ends_with(".md") {
        return None;
    }
    let stem = &file_name[..file_name.len() - ".md".len()];
    Some(format!("{stem}.card.md"))
}

pub(crate) fn is_canvas(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Canvas)
}

pub(crate) fn is_base(path: &str) -> bool {
    document_kind(Path::new(path)) == Some(FileKind::Base)
}

/// Files that Markdown can embed and render as inline/block images, including
/// `.drawio.svg` diagrams whose SVG container renders directly via `folio-svg`.
pub(crate) fn is_embeddable_image(path: &str) -> bool {
    let p = Path::new(path);
    document_kind(p) == Some(FileKind::Image) || is_drawio_svg(p)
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

pub(crate) fn supports_history(path: &Path) -> bool {
    matches!(relevant_kind(path), Some(FileKind::Markdown | FileKind::Text))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::create_drawio_in;
    use tempfile::tempdir;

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
    fn card_markdown_classifier_and_name_conversions() {
        assert!(is_card_markdown(Path::new("Cards/idea.card.md")));
        assert!(is_card_markdown(Path::new("Cards/IDEA.CARD.MD")));
        assert!(is_markdown("Cards/idea.card.md"));
        assert!(!is_card_markdown(Path::new(".card.md")));
        assert!(!is_card_markdown(Path::new("notes/plain.md")));
        assert_eq!(card_to_markdown_name("idea.card.md").as_deref(), Some("idea.md"));
        assert_eq!(card_to_markdown_name("plain.md"), None);
        assert_eq!(markdown_to_card_name("plain.md").as_deref(), Some("plain.card.md"));
        assert_eq!(markdown_to_card_name("idea.card.md"), None);
    }
}
