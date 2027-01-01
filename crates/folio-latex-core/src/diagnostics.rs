//! Structured TeX, BibTeX, and Biber build log diagnostics and context formatter.
//!
//! Adapted from Lattice (`src-tauri/lattice-core/src/latex/`: `build_log.rs`,
//! `bib_log.rs`, `cjk_text.rs`, `engine_mismatch.rs`, `missing_tex.rs`,
//! `rc_failure.rs`, Apache-2.0).

use crate::tex_env::TexDistribution;
use crate::{Diagnostic, DiagnosticLevel, LatexEngine, UiLang};
use regex::{Captures, Regex};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

const PASS_NOISE: [&str; 7] = [
    "rerun to get",
    "may have changed",
    "there were undefined citations",
    "there were undefined references",
    "empty `thebibliography'",
    "empty thebibliography",
    "ignoring empty anchor",
];

const CONFERENCE_STYLES: [(&str, &str); 10] = [
    ("neurips", "NeurIPS"),
    ("nips", "NeurIPS"),
    ("icml", "ICML"),
    ("iclr", "ICLR"),
    ("cvpr", "CVPR"),
    ("iccv", "ICCV"),
    ("eccv", "ECCV"),
    ("acl", "ACL"),
    ("emnlp", "EMNLP"),
    ("aaai", "AAAI"),
];

const PDFTEX_ONLY: &str = "\
    ifpdfprimitive pdfadjustspacing pdfannot pdfappendkern pdfcatalog pdfcolorstack \
    pdfcolorstackinit pdfcompresslevel pdfcopyfont pdfcreationdate pdfdecimaldigits \
    pdfdest pdfdestmargin pdfdraftmode pdfeachlinedepth pdfeachlineheight pdfelapsedtime \
    pdfendlink pdfendthread pdfescapehex pdfescapename pdfescapestring pdffakespace \
    pdffiledump pdffilemoddate pdffilesize pdffirstlineheight pdffontattr pdffontexpand \
    pdffontname pdffontobjnum pdffontsize pdfforcepagebox pdfgamma pdfgentounicode \
    pdfglyphtounicode pdfhorigin pdfignoreddimen pdfimageapplygamma pdfimagegamma \
    pdfimagehicolor pdfimageresolution pdfincludechars pdfinclusioncopyfonts \
    pdfinclusionerrorlevel pdfinfo pdfinfoomitdate pdfinsertht pdfinterwordspaceoff \
    pdfinterwordspaceon pdflastannot pdflastlinedepth pdflastlink pdflastmatch pdflastobj \
    pdflastxform pdflastximage pdflastxpos pdflastypos pdflinkmargin pdfliteral \
    pdfmajorversion pdfmapfile pdfmapline pdfmatch pdfmdfivesum pdfminorversion \
    pdfmovechars pdfnames pdfnobuiltintounicode pdfnoligatures pdfnormaldeviate pdfobj \
    pdfobjcompresslevel pdfomitcharset pdfoutline pdfoutput pdfpageattr pdfpagebox \
    pdfpageheight pdfpageref pdfpageresources pdfpagesattr pdfpagewidth pdfpkmode \
    pdfpkresolution pdfprependkern pdfprimitive pdfprotrudechars pdfrandomseed pdfrefobj \
    pdfrefxform pdfrefximage pdfresettimer pdfrestore pdfretval pdfrunninglinkoff \
    pdfrunninglinkon pdfsave pdfsavepos pdfsetmatrix pdfsetrandomseed pdfshellescape \
    pdfsnaprefpoint pdfsnapy pdfsnapycomp pdfspacefont pdfstartlink pdfstartthread \
    pdfstrcmp pdfsuppressptexinfo pdfsuppresswarningdupdest pdfsuppresswarningdupmap \
    pdfsuppresswarningpagegroup pdftexbanner pdftexrevision pdftexversion pdfthread \
    pdfthreadmargin pdftracingfonts pdftrailer pdftrailerid pdfunescapehex \
    pdfuniformdeviate pdfuniqueresname pdfvorigin pdfxform pdfxformname pdfximage \
    pdfximagebbox";

const LOCATED_CAP: usize = 40;
const BIB_LIMIT: usize = 40;
const LOG_FILE: &str = r"((?:[A-Za-z]:[/\\])?[^\n:]+\.[A-Za-z0-9]+)";

pub const CODE_TOOL_MISSING: &str = "latex-tool-missing";
pub const CODE_DEPENDENCY_MISSING: &str = "tex-dependency-missing";
pub const CODE_CONFERENCE_STYLE_MISSING: &str = "conference-style-missing";
pub const CODE_PDFTEX_ONLY: &str = "pdftex-only-command";
pub const CODE_NEEDS_UNICODE_ENGINE: &str = "cjk-needs-unicode-engine";
pub const CODE_CJK_GLYPHS_MISSING: &str = "cjk-glyphs-missing";
pub const CODE_SHELL_ESCAPE_REQUIRED: &str = "shell-escape-required";
pub const CODE_RC_FAILED: &str = "latexmkrc-failed";
pub const CODE_STALE_BUILD: &str = "stale-build";
pub const CODE_BUILD_STALLED: &str = "build-stalled";
pub const CODE_DIFF_TABLES: &str = "latexdiff-protected-tables";
pub const CODE_DIAGNOSTICS_CAPPED: &str = "diagnostics-capped";

static ENGINE_BANNER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^This is (?:pdf|Xe|LuaHB|Lua|e-u?p|e-|u?p)?TeX, Version").unwrap()
});
static FILE_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?m)^{LOG_FILE}:(\d+):\s*(.+)$")).unwrap());
static WARNING_ON_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?m)^{LOG_FILE}:(\d+):\s*(?:Package|LaTeX|Class) .+? Warning:\s*(.+)$"
    ))
    .unwrap()
});
static WARNING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^(?:LaTeX|Package .+?) Warning:\s*(.+)$").unwrap());
static WARNING_SOURCE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:Package|Class) (\S+) Warning:").unwrap());
static MISSING_COMMAND_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^(?:sh:\s*)?([A-Za-z0-9_+.-]+): command not found$").unwrap());
static MISSING_DEP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)(?:!\s*)?LaTeX Error: File [`']([^`']+\.(?:sty|cls|bst|bbx|cbx))[`'] not found\.",
    )
    .unwrap()
});
static PROMPT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^! (.+)$").unwrap());
static STOP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?m)^{LOG_FILE}:(\d+): Emergency stop\.$")).unwrap()
});
static RC_ERROR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)^Latexmk: Initialization file '([^'\n]+)' gave an error:[ \t]*\n((?:[ \t]+\S[^\n]*\n?)*)",
    )
    .unwrap()
});
static PAGES_WRITTEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Output written on .+? \((\d+) pages?\b").unwrap());
static STY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_\-]+\.sty").unwrap());
static UNDEFINED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^([^\n:]+\.(?:tex|sty|cls)):(\d+): Undefined control sequence\.\n([^\n]*)")
        .unwrap()
});
static LAST_CMD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\([A-Za-z]+)\s*$").unwrap());
static MISSING_CHAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^Missing character: There is no (\S+) \(U\+[0-9A-Fa-f]+\)").unwrap()
});
static UNICODE_CHAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Unicode character (\S+) \(U\+[0-9A-Fa-f]+\)").unwrap());

/// Rejoin TeX's 79-column wrapped log lines.
pub fn unwrap_log_lines(log: &str) -> String {
    let mut joined = String::with_capacity(log.len());
    for line in log.lines() {
        joined.push_str(line);
        if line.len() != 79 {
            joined.push('\n');
        }
    }
    joined
}

/// Extract how many pages the last pass wrote (`Output written on ... (N pages, ...)`).
pub fn pages_written(tex_log: &str) -> Option<u32> {
    let log = unwrap_log_lines(tex_log);
    PAGES_WRITTEN_RE
        .captures_iter(&log)
        .last()
        .and_then(|c| c[1].parse().ok())
}

/// Detect which CS conference template style was loaded in the build log.
pub fn log_conference_template(log: &str) -> Option<&'static str> {
    STY_RE
        .find_iter(&unwrap_log_lines(log))
        .find_map(|style| conference_template_venue(style.as_str()))
}

pub fn conference_template_venue(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    CONFERENCE_STYLES
        .iter()
        .find(|(prefix, _)| lower.starts_with(prefix))
        .map(|(_, venue)| *venue)
}

pub fn normalize_log_path(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"').replace('\\', "/");
    let without_dot = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    match without_dot.rsplit_once("/./") {
        Some((_, relative)) => relative.to_string(),
        None => without_dot.to_string(),
    }
}

/// Rebase diagnostic file paths reported relative to `compile_dir` (or absolute inside
/// `project_root`) so every project-local path is relative to `project_root` with `/` separators.
pub fn rebase_diagnostic_paths(
    diagnostics: &mut [Diagnostic],
    project_root: &Path,
    compile_dir: &Path,
) {
    let canonical_root =
        fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let rel_compile_dir = fs::canonicalize(compile_dir)
        .ok()
        .and_then(|c| c.strip_prefix(&canonical_root).ok().map(Path::to_path_buf))
        .or_else(|| {
            compile_dir
                .strip_prefix(project_root)
                .ok()
                .map(Path::to_path_buf)
        });

    for diag in diagnostics.iter_mut() {
        let Some(raw) = diag.file.as_deref() else {
            continue;
        };
        if let Some(rebased) = rebase_one_path(
            raw,
            project_root,
            &canonical_root,
            compile_dir,
            rel_compile_dir.as_deref(),
        ) {
            diag.file = Some(rebased);
        }
    }
}

fn rebase_one_path(
    raw: &str,
    project_root: &Path,
    canonical_root: &Path,
    compile_dir: &Path,
    rel_compile_dir: Option<&Path>,
) -> Option<String> {
    let cleaned = normalize_log_path(raw);
    let path = Path::new(&cleaned);
    let to_slash = |p: &Path| p.to_string_lossy().replace('\\', "/");

    if path.is_absolute() {
        if let Ok(canonical) = fs::canonicalize(path) {
            if let Ok(rel) = canonical.strip_prefix(canonical_root) {
                return Some(to_slash(rel));
            }
        }
        if let Ok(rel) = path.strip_prefix(project_root) {
            return Some(to_slash(rel));
        }
        return None;
    }

    if let Ok(canonical) = fs::canonicalize(compile_dir.join(path)) {
        if let Ok(rel) = canonical.strip_prefix(canonical_root) {
            return Some(to_slash(rel));
        }
    }
    if compile_dir != project_root {
        if let Ok(canonical) = fs::canonicalize(project_root.join(path)) {
            if let Ok(rel) = canonical.strip_prefix(canonical_root) {
                return Some(to_slash(rel));
            }
        }
        if let Some(prefix) = rel_compile_dir.filter(|p| !p.as_os_str().is_empty()) {
            let joined = crate::root::normalize_path(&prefix.join(path));
            if !joined.as_os_str().is_empty() {
                return Some(to_slash(&joined));
            }
        }
    }
    Some(cleaned)
}

pub fn trim_log(log: &str) -> String {
    const LIMIT: usize = 30_000;
    let trimmed = strip_latexmk_preamble(log);
    if trimmed.len() <= LIMIT {
        return trimmed;
    }
    let start = trimmed.ceil_char_boundary(trimmed.len() - LIMIT);
    format!("…\n{}", &trimmed[start..])
}

fn strip_latexmk_preamble(log: &str) -> String {
    let start = [
        "This is pdfTeX",
        "This is XeTeX",
        "This is LuaTeX",
        "This is LuaHBTeX",
        "This is TeX",
        "LaTeX2e",
    ]
    .iter()
    .filter_map(|marker| log.find(marker))
    .filter(|index| *index > 0)
    .min()
    .or_else(|| log.find("Running '"))
    .unwrap_or(0);
    log[start..].trim_start().to_string()
}

fn is_pass_noise_warning(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    PASS_NOISE.iter().any(|phrase| lower.contains(phrase))
        || (lower.contains("shell escape feature is not enabled") && !lower.contains("minted"))
}

fn is_stale_previous_invocation_log(log: &str) -> bool {
    let lower = log.to_ascii_lowercase();
    lower.contains("error in previous invocation")
        || (lower.contains("nothing to do") && lower.contains("gave an error in previous"))
}

fn last_typeset_pass(log: &str) -> &str {
    let header = ["pdflatex", "xelatex", "lualatex", "latex"]
        .iter()
        .filter_map(|engine| log.rfind(&format!("Running '{engine}")))
        .max();
    let banner = ENGINE_BANNER_RE.find_iter(log).last().map(|m| m.start());
    let start = match (header, banner) {
        (Some(header), Some(banner)) if header > banner => banner,
        (None, Some(banner)) => banner,
        (header, _) => header.unwrap_or(0),
    };
    &log[start..]
}

fn push_unique(diagnostics: &mut Vec<Diagnostic>, candidate: Diagnostic) {
    let duplicate = diagnostics.iter().any(|item| {
        item.file == candidate.file
            && item.line == candidate.line
            && item.message == candidate.message
    });
    if !duplicate {
        diagnostics.push(candidate);
    }
}

fn warning_message(log: &str, capture: &Captures) -> String {
    let whole = capture.get(0).expect("regex match has group 0");
    let first = &capture[capture.len() - 1];
    let continuation = match WARNING_SOURCE_RE.captures(whole.as_str()) {
        Some(source) => format!("({})", &source[1]),
        None => " ".repeat("LaTeX Warning: ".len()),
    };
    let mut message = first.trim().to_string();
    for line in log[whole.end()..].lines().skip(1) {
        let Some(rest) = line.strip_prefix(&continuation) else {
            break;
        };
        let rest = rest.trim();
        if rest.is_empty() {
            break;
        }
        message.push(' ');
        message.push_str(rest);
    }
    message
}

fn prompt_errors(log: &str) -> Vec<Diagnostic> {
    PROMPT_RE
        .captures_iter(log)
        .filter_map(|capture| {
            let after = &log[capture.get(0)?.end()..];
            let before_next = PROMPT_RE.find(after).map_or(after.len(), |next| next.start());
            let place = STOP_RE.captures(&after[..before_next])?;
            let file = Some(normalize_log_path(&place[1]));
            Some(Diagnostic::new(
                file,
                place[2].parse().ok(),
                DiagnosticLevel::Error,
                capture[1].trim().to_string(),
            ))
        })
        .collect()
}

fn missing_dependency_advice(missing_file: &str) -> Diagnostic {
    match conference_template_venue(missing_file) {
        Some(venue) => Diagnostic::advice(
            DiagnosticLevel::Error,
            CODE_CONFERENCE_STYLE_MISSING,
            &[("file", missing_file), ("venue", venue)],
            format!(
                "Missing style file `{missing_file}`. It belongs to the {venue} template and should sit beside main.tex rather than in TeX Live."
            ),
        ),
        None => Diagnostic::advice(
            DiagnosticLevel::Error,
            CODE_DEPENDENCY_MISSING,
            &[("file", missing_file)],
            format!(
                "Missing LaTeX package/file `{missing_file}`. Install the package providing it via your TeX distribution (tlmgr / MiKTeX Console)."
            ),
        ),
    }
}

fn missing_tool_advice(tool: &str) -> Diagnostic {
    Diagnostic::advice(
        DiagnosticLevel::Error,
        CODE_TOOL_MISSING,
        &[("tool", tool)],
        format!("LaTeX tool `{tool}` was not found on PATH. Install or configure your TeX distribution."),
    )
}

fn rc_file_failure(log: &str) -> Option<Diagnostic> {
    let capture = RC_ERROR_RE.captures(log)?;
    let file = capture[1].trim_start_matches("./");
    let reason = capture[2]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let reason = reason.trim_end_matches('.');
    let message = if reason.is_empty() {
        format!("latexmk stopped before LaTeX ran because `{file}` failed.")
    } else {
        format!("latexmk stopped before LaTeX ran because `{file}` failed: {reason}.")
    };
    Some(Diagnostic::advice(
        DiagnosticLevel::Error,
        CODE_RC_FAILED,
        &[("file", file), ("reason", reason)],
        message,
    ))
}

fn detect_shell_escape_error(log: &str, diagnostics: &mut Vec<Diagnostic>) {
    let lower = log.to_ascii_lowercase();
    let needs_escape = lower.contains("you must invoke latex with the -shell-escape flag")
        || lower.contains("minted error: you must have `pygmentize'")
        || lower.contains("shell escape is disabled")
        || (lower.contains("package minted error") && lower.contains("shell-escape"));
    if !needs_escape {
        return;
    }
    let mut diag = Diagnostic::advice(
        DiagnosticLevel::Error,
        CODE_SHELL_ESCAPE_REQUIRED,
        &[],
        "This document requires `-shell-escape` (e.g. for `minted` or TikZ externalize). Enable Shell Escape for this project and rebuild.",
    );
    diag.needs_shell_escape = true;
    // Mark matching diagnostic if already present, or push advice.
    for existing in diagnostics.iter_mut() {
        let msg = existing.message.to_ascii_lowercase();
        if msg.contains("shell-escape") || msg.contains("shell escape") || msg.contains("minted") {
            existing.needs_shell_escape = true;
        }
    }
    push_unique(diagnostics, diag);
}

fn detect_unicode_package_engine_error(log: &str, diagnostics: &mut Vec<Diagnostic>) {
    let lower = log.to_ascii_lowercase();
    let xecjk_or_fontspec = lower.contains("fatal fontspec error")
        || lower.contains("the fontspec package requires either xetex or luatex")
        || lower.contains("xecjk package requires xetex")
        || lower.contains("cannot-use-pdftex");
    if !xecjk_or_fontspec {
        return;
    }
    let mut diag = Diagnostic::advice(
        DiagnosticLevel::Error,
        CODE_NEEDS_UNICODE_ENGINE,
        &[("package", if lower.contains("xecjk") { "xeCJK" } else { "fontspec" })],
        "This document loads `fontspec`/`xeCJK`, which requires XeLaTeX or LuaLaTeX instead of pdfLaTeX.",
    );
    diag.suggested_engine = Some(LatexEngine::Xelatex);
    for existing in diagnostics.iter_mut() {
        let msg = existing.message.to_ascii_lowercase();
        if msg.contains("fontspec") || msg.contains("xecjk") || msg.contains("cannot-use-pdftex") {
            existing.suggested_engine = Some(LatexEngine::Xelatex);
        }
    }
    push_unique(diagnostics, diag);
}

fn loaded_font_package(log: &str) -> Option<&'static str> {
    let joined: String = log.lines().collect();
    ["xeCJK", "fontspec"]
        .into_iter()
        .find(|package| joined.contains(&format!("/{package}.sty")))
}

fn explain_pdftex_only_commands(log: &str, diagnostics: &mut [Diagnostic]) {
    let engine = if log.contains("This is XeTeX") {
        "XeLaTeX"
    } else if log.contains("This is LuaTeX") || log.contains("This is LuaHBTeX") {
        "LuaLaTeX"
    } else {
        return;
    };
    for capture in UNDEFINED_RE.captures_iter(log) {
        let Some(name) = LAST_CMD_RE.captures(&capture[3]).map(|m| m[1].to_string()) else {
            continue;
        };
        if !PDFTEX_ONLY.split_ascii_whitespace().any(|p| p == name) {
            continue;
        }
        let line = capture[2].parse().ok();
        let file = normalize_log_path(&capture[1]);
        let Some(diagnostic) = diagnostics.iter_mut().find(|d| {
            d.code.is_none()
                && d.line == line
                && d.file.as_deref() == Some(file.as_str())
                && d.message == "Undefined control sequence."
        }) else {
            continue;
        };
        let command = format!("\\{name}");
        diagnostic.code = Some(CODE_PDFTEX_ONLY.to_string());
        diagnostic.params.insert("command".into(), command.clone());
        diagnostic.params.insert("engine".into(), engine.into());
        diagnostic.suggested_engine = Some(LatexEngine::Pdflatex);
        diagnostic.message = format!(
            "`{command}` only works in pdfLaTeX, but this document was built with {engine}. Switch to pdfLaTeX to build it."
        );
    }
}

fn explain_cjk_text(log: &str, diagnostics: &mut Vec<Diagnostic>) {
    let loaded = loaded_font_package(log);
    let dropped = distinct_cjk(MISSING_CHAR_RE.captures_iter(log).map(|c| c[1].to_string()));
    if !dropped.is_empty() {
        let count = dropped.len().to_string();
        let sample = sample_chars(&dropped);
        let fix = match loaded {
            Some(pkg) => format!(
                "The document loads {pkg}: choose a CJK-capable font with {}.",
                if pkg == "xeCJK" {
                    "\\setCJKmainfont"
                } else {
                    "\\setmainfont"
                }
            ),
            None => "Add `\\usepackage{ctex}` to the preamble.".to_string(),
        };
        diagnostics.push(Diagnostic::advice(
            DiagnosticLevel::Warning,
            CODE_CJK_GLYPHS_MISSING,
            &[("count", &count), ("sample", &sample)],
            format!("The PDF is missing {count} CJK characters ({sample}). {fix}"),
        ));
    }

    let mut lines = HashSet::new();
    let mut refused_chars = Vec::new();
    diagnostics.retain(|d| {
        let ch = UNICODE_CHAR_RE
            .captures(&d.message)
            .and_then(|c| c[1].chars().next())
            .filter(|ch| is_cjk(*ch));
        match ch {
            Some(c) => {
                refused_chars.push(c.to_string());
                lines.insert((d.file.clone(), d.line))
            }
            None => true,
        }
    });
    let refused = distinct_cjk(refused_chars.into_iter());
    if !refused.is_empty() {
        let sample = sample_chars(&refused);
        let fix = match loaded {
            Some(pkg) => format!("The document loads {pkg}; switch the engine to XeLaTeX."),
            None => "Add `\\usepackage{ctex}` and switch the engine to XeLaTeX.".to_string(),
        };
        let mut diag = Diagnostic::advice(
            DiagnosticLevel::Error,
            CODE_NEEDS_UNICODE_ENGINE,
            &[("sample", &sample)],
            format!("pdfLaTeX cannot typeset CJK characters ({sample}). {fix}"),
        );
        diag.suggested_engine = Some(LatexEngine::Xelatex);
        diagnostics.push(diag);
    }
}

fn distinct_cjk(chars: impl Iterator<Item = String>) -> Vec<char> {
    let mut seen = Vec::new();
    for ch in chars.filter_map(|s| s.chars().next()) {
        if is_cjk(ch) && !seen.contains(&ch) {
            seen.push(ch);
        }
    }
    seen
}

fn sample_chars(chars: &[char]) -> String {
    let mut parts: Vec<String> = chars.iter().take(5).map(char::to_string).collect();
    if chars.len() > 5 {
        parts.push("…".to_string());
    }
    parts.join(" ")
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF
            | 0x3000..=0x30FF
            | 0x3130..=0x318F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3134F
    )
}

/// Parse TeX / latexmk stdout+stderr into structured diagnostics.
pub fn parse_tex_diagnostics(log: &str) -> Vec<Diagnostic> {
    let pass = last_typeset_pass(log);
    let located = |capture: &Captures, level: DiagnosticLevel| {
        let file = Some(normalize_log_path(&capture[1]));
        let message = match level {
            DiagnosticLevel::Warning => warning_message(pass, capture),
            _ => capture[3].trim().to_string(),
        };
        Diagnostic::new(file, capture[2].parse().ok(), level, message)
    };

    let mut located_lines = FILE_LINE_RE
        .captures_iter(pass)
        .filter(|capture| !WARNING_ON_LINE_RE.is_match(&capture[0]));
    let mut diagnostics: Vec<Diagnostic> = located_lines
        .by_ref()
        .take(LOCATED_CAP)
        .map(|capture| {
            let warns = capture[3].to_ascii_lowercase().contains("warning");
            located(
                &capture,
                if warns {
                    DiagnosticLevel::Warning
                } else {
                    DiagnosticLevel::Error
                },
            )
        })
        .collect();

    let unlisted = located_lines.count();
    let capped = (unlisted > 0).then(|| {
        let total = (LOCATED_CAP + unlisted).to_string();
        let shown = LOCATED_CAP.to_string();
        Diagnostic::advice(
            DiagnosticLevel::Info,
            CODE_DIAGNOSTICS_CAPPED,
            &[("shown", &shown), ("total", &total)],
            format!(
                "Only the first {shown} of {total} errors and warnings are listed. Check the raw log for the rest."
            ),
        )
    });

    for capture in WARNING_ON_LINE_RE.captures_iter(pass).take(LOCATED_CAP) {
        push_unique(&mut diagnostics, located(&capture, DiagnosticLevel::Warning));
    }
    for error in prompt_errors(pass) {
        if !MISSING_DEP_RE.is_match(&error.message) {
            push_unique(&mut diagnostics, error);
        }
    }

    let missing_tool = MISSING_COMMAND_RE
        .captures(pass)
        .map(|c| missing_tool_advice(&c[1]));
    let missing_file = MISSING_DEP_RE
        .captures(pass)
        .map(|c| missing_dependency_advice(&c[1]));
    let stale = is_stale_previous_invocation_log(pass).then(|| {
        Diagnostic::advice(
            DiagnosticLevel::Error,
            CODE_STALE_BUILD,
            &[],
            "Stale failed build in latexmk cache. Clean work directory and rebuild.",
        )
    });
    for adv in [missing_tool, missing_file, rc_file_failure(pass), stale]
        .into_iter()
        .flatten()
    {
        push_unique(&mut diagnostics, adv);
    }

    for capture in WARNING_RE.captures_iter(pass).take(40) {
        let message = warning_message(pass, &capture);
        if !is_pass_noise_warning(&message) {
            push_unique(
                &mut diagnostics,
                Diagnostic::new(None, None, DiagnosticLevel::Warning, message),
            );
        }
    }

    diagnostics.retain(|d| {
        let lower = d.message.trim().to_ascii_lowercase();
        let terminal_error = lower == "emergency stop."
            || [
                "fatal error occurred",
                "no output pdf file produced",
                "==> fatal error occurred",
            ]
            .iter()
            .any(|b| lower.starts_with(b));
        !terminal_error
            && (d.level == DiagnosticLevel::Error || !is_pass_noise_warning(&d.message))
    });
    diagnostics.extend(capped);

    explain_cjk_text(pass, &mut diagnostics);
    explain_pdftex_only_commands(pass, &mut diagnostics);
    detect_unicode_package_engine_error(pass, &mut diagnostics);
    detect_shell_escape_error(pass, &mut diagnostics);
    diagnostics
}

/// Annotate missing-tool and missing-dependency diagnostics with the detected TeX distribution.
pub fn annotate_distribution(
    diagnostics: &mut [Diagnostic],
    detect: impl FnOnce() -> Option<TexDistribution>,
) {
    let has_missing = diagnostics.iter().any(|d| {
        matches!(
            d.code.as_deref(),
            Some(CODE_TOOL_MISSING | CODE_DEPENDENCY_MISSING)
        )
    });
    if !has_missing {
        return;
    }
    let Some(dist) = detect() else {
        return;
    };
    for d in diagnostics.iter_mut() {
        match d.code.as_deref() {
            Some(CODE_TOOL_MISSING) => {
                let tool = d.params.get("tool").cloned().unwrap_or_default();
                d.params.insert("distribution".into(), dist.name().into());
                d.message = format!(
                    "LaTeX tool `{tool}` was not found in your {} installation.",
                    dist.name()
                );
            }
            Some(CODE_DEPENDENCY_MISSING) => {
                let file = d.params.get("file").cloned().unwrap_or_default();
                d.params.insert("distribution".into(), dist.name().into());
                d.params
                    .insert("packageManager".into(), dist.package_manager().into());
                d.message = format!(
                    "Missing LaTeX file `{file}` in {}. Install its package via {}.",
                    dist.name(),
                    dist.package_manager()
                );
            }
            _ => {}
        }
    }
}

/// Parse BibTeX or Biber `.blg` log contents into diagnostics.
pub fn parse_bib_log(log: &str) -> Vec<Diagnostic> {
    let mut diagnostics = if log.starts_with("This is BibTeX") {
        parse_bibtex(log)
    } else {
        parse_biber(log)
    };
    diagnostics.truncate(BIB_LIMIT);
    diagnostics
}

/// Read `<stem>.blg` from `work_dir` if the document still references a bibliography.
pub fn read_bibliography_diagnostics(work_dir: &Path, stem: &str) -> Vec<Diagnostic> {
    let blg = work_dir.join(format!("{stem}.blg"));
    let Ok(log) = fs::read_to_string(&blg) else {
        return Vec::new();
    };
    let aux = fs::read_to_string(work_dir.join(format!("{stem}.aux"))).unwrap_or_default();
    let bcf = work_dir.join(format!("{stem}.bcf"));
    if !aux.contains("\\bibdata") && !bcf.is_file() {
        return Vec::new();
    }
    parse_bib_log(&log)
}

fn parse_bibtex(log: &str) -> Vec<Diagnostic> {
    static ERR_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*?)---line (\d+) of file (.+)$").unwrap());
    static WARN_PLACE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^--line (\d+) of file (.+)$").unwrap());
    let lines: Vec<&str> = log.lines().collect();
    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if let Some(msg) = line.strip_prefix("Warning--") {
            let place = lines
                .get(idx + 1)
                .and_then(|next| WARN_PLACE_RE.captures(next.trim()));
            let (file, number) = place.map_or((None, None), |p| bib_line(&p[2], &p[1]));
            out.push(Diagnostic::new(
                file,
                number,
                DiagnosticLevel::Warning,
                msg.trim(),
            ));
        } else if let Some(found) = ERR_RE.captures(line) {
            let msg = match found[1].trim() {
                "" if idx > 0 => lines[idx - 1].trim(),
                other => other,
            };
            let (file, number) = bib_line(&found[3], &found[2]);
            out.push(Diagnostic::new(file, number, DiagnosticLevel::Error, msg));
        }
    }
    out
}

fn bib_line(file: &str, number: &str) -> (Option<String>, Option<u32>) {
    let file = normalize_log_path(file);
    if !file.to_ascii_lowercase().ends_with(".bib") {
        return (None, None);
    }
    (Some(file), number.parse().ok())
}

fn parse_biber(log: &str) -> Vec<Diagnostic> {
    static MSG_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^\[\d+\] [^>\n]*> (ERROR|WARN) - (.+)$").unwrap());
    static SRC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)> INFO - Found BibTeX data source '([^'\n]+)'").unwrap()
    });
    static COPY_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^BibTeX subsystem: (?:.*/)?([^/]+?)(?:_\d+)?(?:\.utf8)?, line (\d+), (.+)$")
            .unwrap()
    });
    let sources: Vec<String> = SRC_RE
        .captures_iter(log)
        .map(|c| normalize_log_path(&c[1]))
        .collect();
    MSG_RE
        .captures_iter(log)
        .map(|c| {
            let level = if &c[1] == "ERROR" {
                DiagnosticLevel::Error
            } else {
                DiagnosticLevel::Warning
            };
            let text = c[2].trim();
            let placed = COPY_RE.captures(text).and_then(|parts| {
                let name = &parts[1];
                let file = sources
                    .iter()
                    .find(|s| Path::new(s).file_name().is_some_and(|f| f == name))?;
                Some((file.clone(), parts[2].parse().ok(), parts[3].trim().to_string()))
            });
            match placed {
                Some((file, line, msg)) => Diagnostic::new(Some(file), line, level, msg),
                None => Diagnostic::new(None, None, level, text),
            }
        })
        .collect()
}

/// Format structured diagnostics + surrounding source lines into concise plain text
/// suitable for pasting into Codex / Claude Code in the terminal.
pub fn format_context_for_clipboard(
    project_root: &Path,
    main_file: &str,
    engine: LatexEngine,
    diagnostics: &[Diagnostic],
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "LaTeX Build Diagnostics ({main_file}, engine: {})",
        engine.display_name()
    );
    let errors: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.level == DiagnosticLevel::Error)
        .collect();
    let shown: Vec<&Diagnostic> = if !errors.is_empty() {
        errors.into_iter().take(10).collect()
    } else {
        diagnostics.iter().take(10).collect()
    };

    for (idx, diag) in shown.iter().enumerate() {
        let level = match diag.level {
            DiagnosticLevel::Error => "ERROR",
            DiagnosticLevel::Warning => "WARN",
            DiagnosticLevel::Info => "INFO",
        };
        let loc = match (&diag.file, diag.line) {
            (Some(f), Some(l)) => format!("{f}:{l}"),
            (Some(f), None) => f.clone(),
            _ => "(build)".to_string(),
        };
        let _ = writeln!(out, "\n{}. [{level}] {loc}: {}", idx + 1, diag.message);
        if let (Some(file), Some(line)) = (&diag.file, diag.line) {
            if let Some(snippet) = read_source_context(project_root, file, line, 3) {
                out.push_str(&snippet);
            }
        }
    }
    out.trim_end().to_string()
}

fn read_source_context(
    project_root: &Path,
    rel_file: &str,
    target_line: u32,
    radius: usize,
) -> Option<String> {
    let full = project_root.join(rel_file);
    let text = fs::read_to_string(full).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let target = usize::try_from(target_line).ok()?.checked_sub(1)?;
    if target >= lines.len() {
        return None;
    }
    let start = target.saturating_sub(radius);
    let end = (target + radius + 1).min(lines.len());
    let mut out = String::new();
    for (idx, content) in lines[start..end].iter().enumerate() {
        let lineno = start + idx + 1;
        let marker = if start + idx == target { ">" } else { " " };
        let _ = writeln!(out, "   {marker} {lineno:>4} | {content}");
    }
    Some(out)
}

/// Format a user-facing diagnostic message in the requested UI language.
/// Preserves exact TeX commands, filenames, and citations while localizing explanations.
pub fn localize_diagnostic_message(diag: &Diagnostic, lang: UiLang) -> String {
    if lang == UiLang::En {
        return diag.message.clone();
    }
    if let Some(code) = diag.code.as_deref() {
        let param = |k: &str| diag.params.get(k).map(String::as_str).unwrap_or("");
        match code {
            CODE_DIFF_TABLES => return "表格及表题沿用当前稿，未标注其中的增删。".into(),
            CODE_TOOL_MISSING => {
                let tool = param("tool");
                if !tool.is_empty() {
                    return format!("未找到 TeX 工具 `{tool}`，请检查 TeX Live / MiKTeX 安装及环境变量 PATH。");
                }
            }
            CODE_CONFERENCE_STYLE_MISSING => {
                let file = param("file");
                let venue = param("venue");
                return format!("缺少会议模板样式文件 `{file}`（{venue}），请将其放到项目目录中。");
            }
            CODE_DEPENDENCY_MISSING => {
                let file = param("file");
                if !file.is_empty() {
                    return format!("缺少宏包或样式文件 `{file}`，请通过 TeX 包管理器安装或放入项目目录。");
                }
            }
            CODE_PDFTEX_ONLY => {
                let cmd = param("command");
                let engine = diag
                    .suggested_engine
                    .map(LatexEngine::display_name)
                    .unwrap_or("pdfLaTeX");
                return format!("命令 `{cmd}` 仅支持 pdfTeX 引擎，建议切换至 {engine} 重新编译。");
            }
            CODE_NEEDS_UNICODE_ENGINE => {
                let engine = diag
                    .suggested_engine
                    .map(LatexEngine::display_name)
                    .unwrap_or("XeLaTeX");
                return format!("当前文档包含中文或 Unicode 字体包，pdfLaTeX 无法直接编译，建议切换至 {engine}。");
            }
            CODE_CJK_GLYPHS_MISSING => {
                let sample = param("sample");
                if !sample.is_empty() {
                    return format!("当前字体缺少中文/CJK 字形（例如 {sample}），建议引入 ctex 或使用 xeCJK 指定中文字体。");
                }
                return "当前字体缺少中文/CJK 字形，建议引入 ctex 或使用 xeCJK 指定中文字体。".into();
            }
            CODE_SHELL_ESCAPE_REQUIRED => {
                return "需要启用 `-shell-escape`（如 minted / TikZ 外部化），点击下方按钮即可为本项目开启并重编。".into();
            }
            CODE_RC_FAILED => {
                let file = param("file");
                return format!("latexmk 配置文件 `{file}` 执行出错，请检查配置语法。");
            }
            CODE_STALE_BUILD => {
                return "上次编译残留错误导致 latexmk 未重新执行，请尝试「清理缓存并重新编译」。".into();
            }
            CODE_BUILD_STALLED => {
                return "编译疑似卡死（宏死循环或等待交互输入），已自动终止。".into();
            }
            CODE_DIAGNOSTICS_CAPPED => {
                return "错误或警告过多，已截断显示；完整详情请切换至「原始日志」。".into();
            }
            _ => {}
        }
    }

    // Translate common raw TeX / BibTeX diagnostic patterns into readable Chinese.
    let msg = diag.message.trim();
    if msg == "Undefined control sequence." {
        return "未定义的控制序列（命令拼写错误或缺少对应宏包）。".into();
    }
    if msg.starts_with("Undefined control sequence") {
        return msg.replacen("Undefined control sequence", "未定义的控制序列", 1);
    }
    if msg == "Missing $ inserted." {
        return "缺少数学模式定界符 `$`（在正文中使用了数学符号或下划线 `_`）。".into();
    }
    if msg == "Emergency stop." {
        return "编译因致命错误提前中止（Emergency stop）。".into();
    }
    if let Some(rest) = msg.strip_prefix("LaTeX Error: ") {
        if rest.contains("not found.") {
            return format!("LaTeX 错误：找不到文件 — {rest}");
        }
        if rest.starts_with("Environment ") && rest.ends_with(" undefined.") {
            let env = rest
                .trim_start_matches("Environment ")
                .trim_end_matches(" undefined.");
            return format!("未定义的环境 `{env}`（请检查拼写或是否缺少宏包）。");
        }
        if rest.starts_with("\\begin{") && rest.contains("ended by \\end{") {
            return format!("环境闭合不匹配：{rest}");
        }
        return format!("LaTeX 错误：{rest}");
    }
    if msg.contains("Citation ") && msg.contains(" undefined") {
        return format!("未定义的文献引用：{msg}");
    }
    if msg.contains("Reference ") && msg.contains(" undefined") {
        return format!("未定义的交叉引用标签：{msg}");
    }
    if msg.contains("Multiply-defined labels") || msg.contains("multiply defined") {
        return format!("存在重复定义的 \\label 标签：{msg}");
    }
    if msg.starts_with("Overfull \\hbox") {
        return format!("水平排版溢出（可能超出栏宽）：{msg}");
    }
    if msg.starts_with("Underfull \\hbox") {
        return format!("水平排版过松：{msg}");
    }
    if msg.starts_with("I was expecting") {
        return format!("BibTeX 语法错误（缺少逗号或括号）：{msg}");
    }
    if msg.starts_with("Warning--") {
        return format!("BibTeX 警告：{}", msg.trim_start_matches("Warning--"));
    }
    msg.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdftex_only_error_and_suggests_pdflatex() {
        let log = "This is XeTeX, Version 3.141592653\n\
                   ./main.tex:1: Undefined control sequence.\n\
                   l.1 \\pdfoutput\n";
        let diags = parse_tex_diagnostics(log);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some(CODE_PDFTEX_ONLY));
        assert_eq!(diags[0].suggested_engine, Some(LatexEngine::Pdflatex));
        assert_eq!(diags[0].file.as_deref(), Some("main.tex"));
        assert_eq!(diags[0].line, Some(1));
    }

    #[test]
    fn detects_minted_shell_escape_and_conference_style() {
        let log = "This is pdfTeX, Version 3.14159\n\
                   ./main.tex:12: Package minted Error: You must invoke LaTeX with the -shell-escape flag.\n";
        let diags = parse_tex_diagnostics(log);
        assert!(diags.iter().any(|d| d.needs_shell_escape));

        let conf = "! LaTeX Error: File `neurips_2025.sty' not found.\n";
        let diags = parse_tex_diagnostics(conf);
        assert_eq!(diags[0].code.as_deref(), Some(CODE_CONFERENCE_STYLE_MISSING));
        assert_eq!(diags[0].params.get("venue").map(String::as_str), Some("NeurIPS"));
    }

    #[test]
    fn parses_bibtex_log_and_formats_clipboard_context() {
        let blg = "This is BibTeX, Version 0.99e (TeX Live 2025)\n\
                   I was expecting a `,' or a `}'---line 4 of file refs.bib\n\
                   Warning--empty year in smith2024\n";
        let diags = parse_bib_log(blg);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].file.as_deref(), Some("refs.bib"));
        assert_eq!(diags[0].line, Some(4));
        assert_eq!(diags[0].level, DiagnosticLevel::Error);

        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join("refs.bib"),
            "@article{a,\n  title={X},\n  author={Y}\n  year={2025}\n}\n",
        )
        .unwrap();
        let ctx = format_context_for_clipboard(
            tmp.path(),
            "main.tex",
            LatexEngine::Pdflatex,
            &diags,
        );
        assert!(ctx.contains("refs.bib:4"));
        assert!(ctx.contains(">    4 |   year={2025}"));
    }

    #[test]
    fn rebases_subdirectory_diagnostic_paths_to_project_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let paper = root.join("ACL_Paper");
        fs::create_dir_all(paper.join("sections")).unwrap();
        fs::create_dir_all(root.join("shared")).unwrap();
        fs::write(paper.join("main.tex"), "main\n").unwrap();
        fs::write(paper.join("sections/intro.tex"), "intro\n").unwrap();
        fs::write(root.join("shared/macros.tex"), "macros\n").unwrap();
        fs::write(root.join("main.tex"), "root main\n").unwrap();

        let abs_paper_main = paper.join("main.tex").to_string_lossy().into_owned();
        let mut diags = vec![
            Diagnostic::new(Some("./main.tex".into()), Some(12), DiagnosticLevel::Error, "e1"),
            Diagnostic::new(Some("sections/intro.tex".into()), Some(5), DiagnosticLevel::Error, "e2"),
            Diagnostic::new(Some("../shared/macros.tex".into()), Some(2), DiagnosticLevel::Warning, "w1"),
            Diagnostic::new(Some(abs_paper_main), Some(8), DiagnosticLevel::Error, "e3"),
            Diagnostic::new(Some("sections/missing.tex".into()), Some(1), DiagnosticLevel::Error, "e4"),
        ];

        rebase_diagnostic_paths(&mut diags, root, &paper);

        assert_eq!(diags[0].file.as_deref(), Some("ACL_Paper/main.tex"));
        assert_eq!(diags[1].file.as_deref(), Some("ACL_Paper/sections/intro.tex"));
        assert_eq!(diags[2].file.as_deref(), Some("shared/macros.tex"));
        assert_eq!(diags[3].file.as_deref(), Some("ACL_Paper/main.tex"));
        assert_eq!(diags[4].file.as_deref(), Some("ACL_Paper/sections/missing.tex"));
    }
}
