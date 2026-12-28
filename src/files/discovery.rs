use super::{FileKind, relevant_kind};
use std::{fs, io, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    pub path: String,
    pub kind: FileKind,
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::rename_file;
    use tempfile::tempdir;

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
}
