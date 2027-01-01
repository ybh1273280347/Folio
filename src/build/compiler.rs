use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use sha2::{Digest, Sha256};

use super::{BuildResult, BuildStatus};
use crate::{
    files,
    model::{Engine, Project},
};
use folio_latex_core::{
    BuildRequest, BuildStatus as CoreBuildStatus, build as core_build,
    synctex::SyncTexContext,
};

pub fn work_dir_for(build_root: &Path, project_id: &str, main_file: &str) -> PathBuf {
    let base = build_root.join(project_id).join("work");
    let norm = main_file.trim().replace('\\', "/");
    let Some((dir, _)) = norm.rsplit_once('/') else {
        return base;
    };
    let dir = dir.trim_matches('/');
    if dir.is_empty() {
        return base;
    }
    let digest = Sha256::digest(dir.to_ascii_lowercase().as_bytes());
    let mut tag = String::with_capacity(20);
    tag.push_str("dir-");
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(tag, "{byte:02x}");
    }
    base.join(tag)
}

pub fn clean_tex_work_dir(build_root: &Path, project_id: &str) -> io::Result<()> {
    core_build::clean_work_dir(&build_root.join(project_id).join("work"))
}

pub(crate) enum Revision {
    File(PathBuf),
    History { path: String, text: String, sources: Vec<String> },
}

pub fn compile_tex(
    project: &Project,
    build_root: &Path,
    cancelled: Arc<AtomicBool>,
    on_log: impl FnMut(&str),
    revision: Option<Revision>,
) -> io::Result<BuildResult> {
    if project.main_file.is_empty() || !files::is_tex(Path::new(&project.main_file)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::media::COMPILER_MAIN_TEX_ONLY.get(),
        ));
    }
    let root = project.root_path();
    let source = files::project_path(&root, &project.main_file)?;
    let destination = source.with_extension("pdf");
    let rel_main = project.main_file.trim().replace('\\', "/");
    let work_dir = work_dir_for(build_root, &project.id, &rel_main);
    let preview = build_root.join(&project.id).join("preview.pdf");

    // Respect `% !TEX program = ...` magic comment only when the user hasn't explicitly pinned a
    // per-document engine yet; otherwise honor the project's effective engine.
    let engine = if project.document_engines.contains_key(&rel_main) {
        project.effective_engine(&rel_main)
    } else {
        fs::read_to_string(&source)
            .ok()
            .and_then(|src| folio_latex_core::root::parse_magic_directives(&src).program)
            .map(Engine::from_latex_core)
            .unwrap_or_else(|| project.effective_engine(&rel_main))
    };

    let mut request = BuildRequest {
        project_root: root.clone(),
        main_file: rel_main.clone(),
        engine: engine.to_latex_core(),
        work_dir: work_dir.clone(),
        preview_pdf: preview.clone(),
        output_pdf: Some(destination.clone()),
        shell_escape: project.shell_escape,
        synctex: true,
    };

    let is_diff = revision.is_some();
    let outcome = if let Some(revision) = revision {
        let scratch = tempfile::tempdir()?;
        let (old, flatten) = match revision {
            Revision::File(path) => (path, true),
            Revision::History { path, text, sources } => {
                let baseline = scratch.path().join("old");
                files::project_path(&root, &path)?;
                let selected = baseline.join(&path);
                fs::create_dir_all(selected.parent().unwrap())?;
                fs::write(&selected, text)?;
                let main = baseline.join(&rel_main);
                // File history changes only one document. For a chapter, give
                // latexdiff a matching tree with just that chapter substituted.
                if selected != main {
                    for file in sources {
                        let dest = baseline.join(&file);
                        if dest != selected {
                            fs::create_dir_all(dest.parent().unwrap())?;
                            fs::copy(files::project_path(&root, &file)?, dest)?;
                        }
                    }
                }
                (main.clone(), selected != main)
            }
        };
        request.work_dir = scratch.path().join("work");
        request.preview_pdf = build_root.join(&project.id).join(format!(
            "{}-diff.pdf", source.file_stem().unwrap().to_string_lossy()
        ));
        request.output_pdf = None;
        core_build::compile_diff(request, &old, flatten, cancelled, on_log)?
    } else {
        core_build::compile(&request, cancelled, on_log)?
    };
    let status = match outcome.status {
        CoreBuildStatus::Success => BuildStatus::Success,
        CoreBuildStatus::Cancelled => BuildStatus::Cancelled,
        CoreBuildStatus::Failed | CoreBuildStatus::Stalled => BuildStatus::Failed,
    };

    if !is_diff && status == BuildStatus::Success {
        if let Ok(bytes) = fs::read(&destination) {
            let _ = crate::export_provenance::record_derived_pdf(
                &root,
                &source,
                &destination,
                &bytes,
                "tex",
            );
        }
    }

    let synctex = outcome.synctex_map.map(|map| {
        let stem = source
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let compile_dir = source.parent().unwrap_or(&root).to_path_buf();
        let pdf_for_synctex = work_dir.join(format!("{stem}.pdf"));
        SyncTexContext {
            project_root: root,
            compile_dir,
            pdf_path: if pdf_for_synctex.is_file() {
                pdf_for_synctex
            } else {
                destination
            },
            synctex_map: map,
        }
    });

    Ok(BuildResult {
        status,
        elapsed: outcome.elapsed,
        log: outcome.log,
        preview: outcome.preview_pdf,
        diagnostics: outcome.diagnostics,
        synctex,
        pages_written: outcome.pages_written,
        conference_template: outcome.conference_template,
        engine: Some(engine),
        main_file: Some(rel_main),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Engine;

    #[test]
    fn work_dir_isolates_subdirectories_without_breaking_root_builds() {
        let build_root = Path::new("builds");
        let root = work_dir_for(build_root, "proj", "main.tex");
        let acl = work_dir_for(build_root, "proj", "ACL_Trace2Tower/main.tex");
        let acl_other = work_dir_for(build_root, "proj", "ACL_Trace2Tower/rebuttal.tex");
        let aaai = work_dir_for(build_root, "proj", "AAAI__Trace2Tower_/main.tex");

        assert_eq!(root, build_root.join("proj").join("work"));
        assert_ne!(acl, root);
        assert_ne!(acl, aaai);
        assert_eq!(acl, acl_other);
        assert!(acl.starts_with(&root));
        assert!(aaai.starts_with(&root));
    }

    #[test]
    #[ignore = "requires installed TeX Live"]
    fn real_tex_publishes_next_to_source_and_preserves_last_good_preview() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("project with spaces");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("main.tex"),
            "\\documentclass{article}\n\\begin{document}Folio native compilation.\\end{document}",
        )
        .unwrap();
        let mut project = Project {
            id: "smoke".into(),
            name: "smoke".into(),
            folder: folder.to_string_lossy().into_owned(),
            main_file: "main.tex".into(),
            engine: Engine::Xelatex,
            shell_escape: false,
            document_engines: Default::default(),
        };
        let build = temp.path().join("builds");
        for engine in [Engine::Xelatex, Engine::Pdflatex, Engine::Lualatex] {
            project.engine = engine;
            let result =
                compile_tex(&project, &build, Arc::new(AtomicBool::new(false)), |_| {}, None).unwrap();
            assert_eq!(
                result.status,
                BuildStatus::Success,
                "{engine:?}: {}",
                result.log
            );
            assert!(result.synctex.is_some());
            assert!(
                fs::read(folder.join("main.pdf"))
                    .unwrap()
                    .starts_with(b"%PDF-")
            );
        }
        let published = fs::read(build.join("smoke/preview.pdf")).unwrap();
        fs::write(
            folder.join("main.tex"),
            "\\documentclass{article}\\begin{document}\\undefinedfolio\\end{document}",
        )
        .unwrap();
        let failed =
            compile_tex(&project, &build, Arc::new(AtomicBool::new(false)), |_| {}, None).unwrap();
        assert_eq!(failed.status, BuildStatus::Failed);
        assert!(!failed.diagnostics.is_empty());
        assert_eq!(
            fs::read(build.join("smoke/preview.pdf")).unwrap(),
            published
        );
    }
}
