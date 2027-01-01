use folio_latex_core::{BuildRequest, BuildStatus, LatexEngine, build};
use std::{
    fs,
    sync::{Arc, atomic::AtomicBool},
};

#[test]
#[ignore = "requires TeX Live with latexdiff and latexmk"]
fn aaai_table_retry_keeps_prose_marks_without_loading_ulem() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let paper = root.join("venue/submission/LaTeX");
    fs::create_dir_all(&paper)?;
    fs::write(paper.join("aaai2027.sty"), r"\ProvidesPackage{aaai2027}
\DeclareOption{preprint}{}
\ProcessOptions\relax
\AtBeginDocument{\@ifpackageloaded{ulem}{\PackageError{aaai}{Package ulem is forbidden}{}}{}}
")?;
    let old = root.join("old.tex");
    fs::write(&old, "\\documentclass{article}\n\\begin{document}\nEarlier results.\n\\end{document}\n")?;
    fs::write(paper.join("main.tex"), r"\documentclass{article}
\usepackage[preprint]{aaai2027}
\begin{document}
Current results.
\begin{table*}
\medmuskip=2mu
\begin{tabular}{c}
Results \\
\end{tabular}
\end{table*}
\end{document}
")?;
    let result = build::compile_diff(
        BuildRequest {
            project_root: root.to_owned(),
            main_file: "venue/submission/LaTeX/main.tex".into(),
            engine: LatexEngine::Pdflatex,
            work_dir: root.join("work"),
            preview_pdf: root.join("diff.pdf"),
            output_pdf: None,
            shell_escape: false,
            synctex: false,
        },
        &old,
        true,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )?;
    assert_eq!(result.status, BuildStatus::Success, "{}", result.log);
    assert!(!result.log.contains("Fatal error"));
    assert_eq!(result.diagnostics[0].code.as_deref(), Some(folio_latex_core::diagnostics::CODE_DIFF_TABLES));
    let marked = fs::read_to_string(root.join("work/protected-tables/revision.tex"))?;
    assert!(marked.contains(r"\DIFadd{Current"));
    assert!(marked.contains(r"\DIFdel{Earlier"));
    assert!(marked.contains(r"\medmuskip=2mu"));
    Ok(())
}

#[test]
fn graphics_lookup_prefers_local_then_submission_without_searching_siblings() -> std::io::Result<()> {
    use folio_latex_core::navigation::resolve_graphics_target;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = "venue/submission/LaTeX/main.tex";
    let local = "venue/submission/LaTeX/figure.pdf";
    fs::create_dir_all(root.join("venue/submission/LaTeX"))?;
    fs::write(root.join(local), b"local")?;
    fs::write(root.join("figure.pdf"), b"root")?;
    let resolve = |target| resolve_graphics_target(root, main, target, &[]);
    assert_eq!(resolve("figure.pdf").as_deref(), Some(local));
    assert_eq!(resolve("submission/LaTeX/figure.pdf").as_deref(), Some(local));
    assert_eq!(resolve("missing/figure.pdf"), None);
    Ok(())
}

#[test]
#[ignore = "requires TeX Live with latexdiff and latexmk"]
fn compares_included_sections_without_replacing_the_paper() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("old paper");
    let new = dir.path().join("new paper");
    fs::create_dir(&old)?;
    fs::create_dir(&new)?;
    let main = "\\documentclass{article}\n\\begin{document}\n\\input{body}\n\\end{document}\n";
    fs::write(old.join("main.tex"), main)?;
    fs::write(new.join("main.tex"), main)?;
    fs::write(old.join("body.tex"), "We observed twelve samples.\n")?;
    fs::write(new.join("body.tex"), "We observed twenty samples.\n")?;
    fs::write(new.join("main.pdf"), b"original")?;
    let work = dir.path().join("work");
    let preview = dir.path().join("revision.pdf");
    let result = build::compile_diff(
        BuildRequest {
            project_root: new.clone(),
            main_file: "main.tex".into(),
            engine: LatexEngine::Pdflatex,
            work_dir: work.clone(),
            preview_pdf: preview.clone(),
            output_pdf: None,
            shell_escape: false,
            synctex: false,
        },
        &old.join("main.tex"),
        true,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )?;
    assert_eq!(result.status, BuildStatus::Success, "{}", result.log);
    let marked = fs::read_to_string(work.join("revision.tex"))?;
    assert!(marked.contains(r"\DIFdel{twelve"), "{marked}");
    assert!(marked.contains(r"\DIFadd{twenty"), "{marked}");
    assert!(fs::read(preview)?.starts_with(b"%PDF"));
    assert_eq!(fs::read(new.join("main.pdf"))?, b"original");
    Ok(())
}

#[test]
#[ignore = "requires TeX Live with latexdiff and latexmk"]
fn compiles_subdirectory_paper_with_local_style_and_diff() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("workspace");
    let paper = root.join("ACL_Paper");
    let old_dir = dir.path().join("old");
    fs::create_dir_all(&paper)?;
    fs::create_dir_all(&old_dir)?;

    fs::write(
        paper.join("acl_local.sty"),
        "\\ProvidesPackage{acl_local}\n\\newcommand{\\venuebadge}{ACL Local Style}\n",
    )?;
    let tex = |body: &str| {
        format!(
            "\\documentclass{{article}}\n\\usepackage{{acl_local}}\n\\begin{{document}}\n\\venuebadge: {body}\n\\end{{document}}\n"
        )
    };
    fs::write(paper.join("main.tex"), tex("Revised method."))?;
    fs::write(old_dir.join("main.tex"), tex("Initial method."))?;

    let work = dir.path().join("work");
    let preview = dir.path().join("preview.pdf");
    let out_pdf = paper.join("main.pdf");
    let compiled = build::compile(
        &BuildRequest {
            project_root: root.clone(),
            main_file: "ACL_Paper/main.tex".into(),
            engine: LatexEngine::Pdflatex,
            work_dir: work.clone(),
            preview_pdf: preview.clone(),
            output_pdf: Some(out_pdf.clone()),
            shell_escape: false,
            synctex: true,
        },
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )?;
    assert_eq!(compiled.status, BuildStatus::Success, "{}", compiled.log);
    assert!(fs::read(&out_pdf)?.starts_with(b"%PDF"));
    assert!(compiled.synctex_map.is_some());

    let diff_preview = dir.path().join("diff.pdf");
    let diffed = build::compile_diff(
        BuildRequest {
            project_root: root,
            main_file: "ACL_Paper/main.tex".into(),
            engine: LatexEngine::Pdflatex,
            work_dir: dir.path().join("diff-work"),
            preview_pdf: diff_preview.clone(),
            output_pdf: None,
            shell_escape: false,
            synctex: false,
        },
        &old_dir.join("main.tex"),
        true,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )?;
    assert_eq!(diffed.status, BuildStatus::Success, "{}", diffed.log);
    assert!(fs::read(diff_preview)?.starts_with(b"%PDF"));
    Ok(())
}
