use folio_latex_core::{BuildRequest, BuildStatus, LatexEngine, build};
use std::{
    fs,
    sync::{Arc, atomic::AtomicBool},
};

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
