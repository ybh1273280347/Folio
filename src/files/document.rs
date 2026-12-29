use super::project_path;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

/// A source file snapshot paired with its content revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskDocument {
    pub text: String,
    pub revision: String,
}

const MAX_TEXT_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CANVAS_BYTES: u64 = 32 * 1024 * 1024;

/// Serialize the final revision check and replacement across the PDF toolbox and database.
pub(crate) fn replace_pdf(path: &Path, expected: &[u8], next: &[u8]) -> io::Result<()> {
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().expect("PDF directory"))?;
    io::Write::write_all(&mut staged, next)?;
    let _guard = WRITER.lock().unwrap();
    if fs::read(path)? != expected {
        return Err(io::Error::other("PDF 已被修改，请刷新后重试"));
    }
    staged.persist(path)?;
    Ok(())
}

fn document_limit(path: &Path) -> u64 {
    if super::kind::document_kind(path) == Some(super::FileKind::Canvas) {
        MAX_CANVAS_BYTES
    } else {
        MAX_TEXT_DOCUMENT_BYTES
    }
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

fn validate_text_size(len: u64, limit: u64) -> io::Result<()> {
    if len > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::i18n::workspace::err_file_too_large(limit / (1024 * 1024)),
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
    let limit = document_limit(path);
    validate_text_size(len, limit)?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    validate_text_size(bytes.len() as u64, limit)?;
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
    validate_text_size(text.len() as u64, document_limit(path))?;
    reject_binary_text(text.as_bytes())?;
    fs::write(path, text.as_bytes())?;
    Ok(Ok(DiskDocument {
        text: text.to_owned(),
        revision: sha256_hex(text.as_bytes()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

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
    fn large_canvas_saves_and_reopens_without_raising_plain_text_limit() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("board.CANVAS");
        fs::write(&path, "{}").unwrap();
        let text = format!("{{}}{}", " ".repeat(MAX_TEXT_DOCUMENT_BYTES as usize));
        let saved = save_document_at(&path, &text, &sha256_hex(b"{}")).unwrap().unwrap();
        assert_eq!(read_document_at(&path).unwrap(), saved);
        let plain = path.with_extension("txt");
        fs::rename(&path, &plain).unwrap();
        assert_eq!(read_document_at(&plain).unwrap_err().kind(), io::ErrorKind::InvalidData);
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
