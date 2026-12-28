use std::{io, path::{Component, Path, PathBuf}};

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

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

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
    fn percent_decode_decodes_utf8_and_preserves_plus() {
        assert_eq!(percent_decode("hello%20world+1.md"), "hello world+1.md");
        assert_eq!(percent_decode("%E7%AC%94%E8%AE%B0.md"), "笔记.md");
        assert_eq!(percent_decode("bad%ZZ%2"), "bad%ZZ%2");
    }
}
