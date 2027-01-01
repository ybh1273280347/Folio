//! Enhanced `latexmk` build runner with cancellation, stall watchdog, SyncTeX
//! output tracking, and structured TeX/BibTeX diagnostics.

use crate::diagnostics::{
    CODE_BUILD_STALLED, annotate_distribution, log_conference_template, pages_written,
    parse_tex_diagnostics, read_bibliography_diagnostics, rebase_diagnostic_paths, trim_log,
};
use crate::stall::{self, Progress, STALL_LIMITS};
use crate::tex_env;
use crate::{BuildOutcome, BuildRequest, BuildStatus, Diagnostic, DiagnosticLevel};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// Generate the marked-up source in a private build directory. Each version's
/// includes are resolved by latexdiff relative to its own main file.
pub fn compile_diff(
    mut request: BuildRequest,
    old: &Path,
    flatten: bool,
    cancelled: Arc<AtomicBool>,
    mut on_log: impl FnMut(&str),
) -> io::Result<BuildOutcome> {
    let new = request.project_root.join(&request.main_file);
    if old.canonicalize()? == new.canonicalize()? {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "latexdiff: identical input paths"));
    }
    let compile_dir = new.parent().unwrap_or(&request.project_root).to_path_buf();
    let old_abs = std::path::absolute(old)?;
    let new_abs = std::path::absolute(&new)?;
    fs::create_dir_all(&request.work_dir)?;
    let source = std::path::absolute(request.work_dir.join("revision.tex"))?;
    let errors = request.work_dir.join("latexdiff.stderr");
    let started = Instant::now();
    let mut log = format!("latexdiff: {} → {}\n", old.display(), new.display());
    on_log(&log);
    let mut child = tex_env::command("latexdiff")
        .args(flatten.then_some("--flatten"))
        .arg("--encoding=utf8")
        .arg(&old_abs)
        .arg(&new_abs)
        .current_dir(&compile_dir)
        .stdout(fs::File::create(&source)?)
        .stderr(fs::File::create(&errors)?)
        .spawn()
        .map_err(|err| io::Error::new(err.kind(), format!("latexdiff: {err}")))?;
    let pid = child.id();
    let status = loop {
        if cancelled.load(Ordering::Relaxed) {
            terminate_process_tree(&mut child, pid);
            return Ok(empty_outcome(&request, BuildStatus::Cancelled, started.elapsed()));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        thread::sleep(Duration::from_millis(40));
    };
    let stderr = fs::read(&errors)?;
    let message = String::from_utf8_lossy(&stderr);
    if !status.success() {
        return Err(io::Error::other(format!("latexdiff ({status}): {message}")));
    }
    on_log(&message);
    log.push_str(&message);
    request.synctex = false;
    let mut result = compile_in_dir(&request, &source, &compile_dir, cancelled, on_log)?;
    result.log.insert_str(0, &log);
    result.elapsed = started.elapsed();
    Ok(result)
}

/// Locate `.synctex.gz` or `.synctex` produced for `stem` inside `work_dir` or beside `source`.
pub fn find_synctex_map(work_dir: &Path, source_dir: &Path, stem: &str) -> Option<PathBuf> {
    for dir in [work_dir, source_dir] {
        for ext in ["synctex.gz", "synctex"] {
            let candidate = dir.join(format!("{stem}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Run a foreground/background LaTeX compilation using `latexmk`.
pub fn compile(
    request: &BuildRequest,
    cancelled: Arc<AtomicBool>,
    on_log: impl FnMut(&str),
) -> io::Result<BuildOutcome> {
    let source = request.project_root.join(&request.main_file);
    let compile_dir = source.parent().unwrap_or(&request.project_root).to_path_buf();
    compile_in_dir(request, &source, &compile_dir, cancelled, on_log)
}

fn compile_in_dir(
    request: &BuildRequest,
    source: &Path,
    compile_dir: &Path,
    cancelled: Arc<AtomicBool>,
    mut on_log: impl FnMut(&str),
) -> io::Result<BuildOutcome> {
    if !source.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Main TeX file not found: {}", request.main_file),
        ));
    }
    fs::create_dir_all(&request.work_dir)?;
    let work_dir_abs = std::path::absolute(&request.work_dir)?;
    let stem = source
        .file_stem()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "TeX source has no file stem"))?
        .to_string_lossy()
        .into_owned();
    let built_pdf = work_dir_abs.join(format!("{stem}.pdf"));
    let started = Instant::now();

    if cancelled.load(Ordering::Relaxed) {
        return Ok(empty_outcome(request, BuildStatus::Cancelled, Duration::ZERO));
    }

    let source_arg = match (source.parent(), source.file_name()) {
        (Some(parent), Some(name)) if parent == compile_dir => PathBuf::from(name),
        _ => std::path::absolute(source)?,
    };

    let mut cmd = tex_env::command("latexmk");
    cmd.args([
        request.engine.latexmk_flag(),
        "-interaction=nonstopmode",
        "-halt-on-error",
        "-file-line-error",
        "-recorder",
        if request.shell_escape {
            "-shell-escape"
        } else {
            "-no-shell-escape"
        },
    ]);
    if request.synctex {
        cmd.arg("-synctex=1");
    }
    cmd.arg(format!("-outdir={}", work_dir_abs.display()))
        .arg(&source_arg)
        .current_dir(compile_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Could not find `latexmk`. Install TeX Live or MiKTeX (with Perl) and ensure it is on PATH.",
            )
        } else {
            err
        }
    })?;
    let pid = child.id();

    let (sender, receiver) = mpsc::channel::<String>();
    let progress = Arc::new(Progress::new());
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");

    let stdout_sender = sender.clone();
    let stdout_progress = progress.clone();
    let stdout_reader = thread::spawn(move || forward_output(stdout, stdout_sender, stdout_progress));
    let stderr_progress = progress.clone();
    let stderr_reader = thread::spawn(move || forward_output(stderr, sender, stderr_progress));

    let mut log = String::new();
    let mut stalled = false;
    let exit = loop {
        for line in receiver.try_iter() {
            log.push_str(&line);
            on_log(&line);
        }
        if cancelled.load(Ordering::Relaxed) {
            terminate_process_tree(&mut child, pid);
            break None;
        }
        if progress.is_stalled(STALL_LIMITS) {
            stalled = true;
            terminate_process_tree(&mut child, pid);
            break None;
        }
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        thread::sleep(Duration::from_millis(40));
    };

    progress.finish();
    let _ = stdout_reader.join();
    let _ = stderr_reader.join();
    for line in receiver.try_iter() {
        log.push_str(&line);
        on_log(&line);
    }

    let elapsed = started.elapsed();
    let trimmed_log = trim_log(&log);

    if stalled {
        let place = stall::last_position(&log);
        let secs = format!("{:.0}", elapsed.as_secs_f32());
        let msg = match &place {
            Some(p) => format!(
                "TeX stopped making progress after {secs} s (near {p}). Check for a runaway macro or a MiKTeX package-install prompt."
            ),
            None => format!(
                "TeX stopped making progress after {secs} s. Check for a runaway macro or a MiKTeX package-install prompt."
            ),
        };
        let diag = Diagnostic::advice(
            DiagnosticLevel::Error,
            CODE_BUILD_STALLED,
            &[("seconds", &secs), ("place", place.as_deref().unwrap_or(""))],
            msg,
        );
        return Ok(BuildOutcome {
            status: BuildStatus::Stalled,
            elapsed,
            log,
            trimmed_log,
            diagnostics: vec![diag],
            preview_pdf: None,
            synctex_map: None,
            pages_written: None,
            conference_template: None,
            main_file: request.main_file.clone(),
            engine: request.engine,
        });
    }

    let Some(exit) = exit else {
        return Ok(BuildOutcome {
            status: BuildStatus::Cancelled,
            elapsed,
            log,
            trimmed_log,
            diagnostics: Vec::new(),
            preview_pdf: None,
            synctex_map: None,
            pages_written: None,
            conference_template: None,
            main_file: request.main_file.clone(),
            engine: request.engine,
        });
    };

    let mut diagnostics = parse_tex_diagnostics(&log);
    for bib_diag in read_bibliography_diagnostics(&work_dir_abs, &stem) {
        let exists = diagnostics.iter().any(|d| {
            d.file == bib_diag.file && d.line == bib_diag.line && d.message == bib_diag.message
        });
        if !exists {
            diagnostics.push(bib_diag);
        }
    }
    rebase_diagnostic_paths(&mut diagnostics, &request.project_root, compile_dir);
    annotate_distribution(&mut diagnostics, tex_env::detect_distribution);

    let pages = pages_written(&log);
    let venue = log_conference_template(&log).map(str::to_string);

    if !exit.success() {
        // If TeX exited non-zero without a parsed error, ensure there is at least one clear error item.
        if !diagnostics.iter().any(|d| d.level == DiagnosticLevel::Error) {
            diagnostics.insert(
                0,
                Diagnostic::new(
                    Some(request.main_file.clone()),
                    None,
                    DiagnosticLevel::Error,
                    "LaTeX compilation failed. Open the raw log to inspect the detailed output.",
                ),
            );
        }
        return Ok(BuildOutcome {
            status: BuildStatus::Failed,
            elapsed,
            log,
            trimmed_log,
            diagnostics,
            preview_pdf: None,
            synctex_map: None,
            pages_written: pages,
            conference_template: venue,
            main_file: request.main_file.clone(),
            engine: request.engine,
        });
    }

    if let Some(parent) = request.preview_pdf.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&built_pdf, &request.preview_pdf)?;
    if let Some(output_pdf) = &request.output_pdf {
        if let Some(parent) = output_pdf.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&built_pdf, output_pdf)?;
    }

    let synctex_map = request.synctex
        .then(|| find_synctex_map(&work_dir_abs, compile_dir, &stem))
        .flatten();

    Ok(BuildOutcome {
        status: BuildStatus::Success,
        elapsed,
        log,
        trimmed_log,
        diagnostics,
        preview_pdf: Some(request.preview_pdf.clone()),
        synctex_map,
        pages_written: pages,
        conference_template: venue,
        main_file: request.main_file.clone(),
        engine: request.engine,
    })
}

/// Remove all cached intermediate files in `work_dir` for a clean rebuild.
pub fn clean_work_dir(work_dir: &Path) -> io::Result<()> {
    if work_dir.exists() {
        fs::remove_dir_all(work_dir)?;
    }
    Ok(())
}

fn empty_outcome(request: &BuildRequest, status: BuildStatus, elapsed: Duration) -> BuildOutcome {
    BuildOutcome {
        status,
        elapsed,
        log: String::new(),
        trimmed_log: String::new(),
        diagnostics: Vec::new(),
        preview_pdf: None,
        synctex_map: None,
        pages_written: None,
        conference_template: None,
        main_file: request.main_file.clone(),
        engine: request.engine,
    }
}

fn forward_output<R: Read>(
    stream: R,
    sender: mpsc::Sender<String>,
    progress: Arc<Progress>,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::new();
    let mut tail = Vec::new();
    loop {
        bytes.clear();
        if reader.read_until(b'\n', &mut bytes)? == 0 {
            return Ok(());
        }
        progress.note(&mut tail, &bytes);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if sender.send(text).is_err() {
            return Ok(());
        }
    }
}

fn terminate_process_tree(child: &mut Child, pid: u32) {
    #[cfg(windows)]
    {
        let _ = tex_env::command("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
    }
    let _ = child.kill();
    let _ = child.wait();
}
