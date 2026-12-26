//! Pure-Rust context-aware LaTeX completion engine powered by `ProjectIndex`.

use crate::index::{LabelKind, ProjectIndex};
use regex::Regex;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Citation,
    Reference,
    File,
    Environment,
    Macro,
    Command,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TexCompletionItem {
    pub label: String,
    pub insert_text: String,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub kind: CompletionKind,
    /// Byte range in the source buffer that should be replaced by `insert_text`.
    pub replace_range: Range<usize>,
    /// Sort priority (smaller comes first).
    pub sort_rank: u8,
}

static CITE_CTX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(?:[A-Za-z]*cite[A-Za-z]*)\*?(?:\[[^\]]*\])*\{([^}]*)$").unwrap()
});
static REF_CTX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(?:v|eq|page|auto|name|c|C|full|label)?ref\*?\{([^}]*)$").unwrap()
});
static INPUT_CTX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\(?:input|include|subfile)\{([^}]*)$").unwrap());
static GRAPHICS_CTX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\includegraphics(?:\[[^\]]*\])?\{([^}]*)$").unwrap());
static ENV_CTX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\(?:begin|end)\{([A-Za-z0-9*]*)$").unwrap());
static CMD_CTX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\\[A-Za-z@]*)$").unwrap());

const CS_ENVIRONMENTS: &[(&str, &str)] = &[
    ("figure", "Floating figure environment"),
    ("figure*", "Two-column spanning figure"),
    ("subfigure", "Sub-figure panel"),
    ("table", "Floating table environment"),
    ("table*", "Two-column spanning table"),
    ("tabular", "Table grid"),
    ("equation", "Numbered display equation"),
    ("equation*", "Unnumbered display equation"),
    ("align", "Aligned multi-line equations"),
    ("align*", "Unnumbered aligned equations"),
    ("algorithm", "Floating algorithm block"),
    ("algorithmic", "Algorithmic pseudocode body"),
    ("itemize", "Bulleted list"),
    ("enumerate", "Numbered list"),
    ("description", "Labeled description list"),
    ("minted", "Syntax-highlighted code block (-shell-escape)"),
    ("lstlisting", "Code listing block"),
    ("theorem", "Theorem statement"),
    ("lemma", "Lemma statement"),
    ("proposition", "Proposition statement"),
    ("corollary", "Corollary statement"),
    ("definition", "Definition block"),
    ("proof", "Mathematical proof"),
    ("abstract", "Paper abstract"),
    ("minipage", "Inline mini-page box"),
    ("cases", "Piecewise math cases"),
    ("bmatrix", "Bracketed matrix"),
    ("pmatrix", "Parenthesized matrix"),
];

const CORE_COMMANDS: &[(&str, &str, &str)] = &[
    ("\\section", "\\section{", "Top-level section"),
    ("\\subsection", "\\subsection{", "Subsection"),
    ("\\subsubsection", "\\subsubsection{", "Sub-subsection"),
    ("\\paragraph", "\\paragraph{", "Inline paragraph heading"),
    ("\\textbf", "\\textbf{", "Bold text"),
    ("\\emph", "\\emph{", "Emphasized text"),
    ("\\textit", "\\textit{", "Italic text"),
    ("\\texttt", "\\texttt{", "Monospace code text"),
    ("\\cite", "\\cite{", "Citation"),
    ("\\citep", "\\citep{", "Parenthetical citation (natbib)"),
    ("\\citet", "\\citet{", "Textual citation (natbib)"),
    ("\\ref", "\\ref{", "Cross-reference"),
    ("\\eqref", "\\eqref{", "Equation reference (amsmath)"),
    ("\\cref", "\\cref{", "Clever reference (cleveref)"),
    ("\\Cref", "\\Cref{", "Capitalized clever reference"),
    ("\\label", "\\label{", "Define cross-reference label"),
    ("\\input", "\\input{", "Include TeX source file"),
    ("\\includegraphics", "\\includegraphics[width=\\linewidth]{", "Include image/PDF figure"),
    ("\\caption", "\\caption{", "Figure or table caption"),
    ("\\begin", "\\begin{", "Open environment"),
    ("\\end", "\\end{", "Close environment"),
    ("\\newcommand", "\\newcommand{\\", "Define custom macro"),
    ("\\usepackage", "\\usepackage{", "Load LaTeX package"),
    ("\\frac", "\\frac{", "Fraction"),
    ("\\sum", "\\sum_{", "Summation"),
    ("\\prod", "\\prod_{", "Product"),
    ("\\mathbb", "\\mathbb{", "Blackboard bold (e.g. R, E)"),
    ("\\mathcal", "\\mathcal{", "Calligraphic math font"),
    ("\\mathbf", "\\mathbf{", "Bold math symbol"),
    ("\\mathrm", "\\mathrm{", "Roman math text"),
    ("\\operatorname", "\\operatorname{", "Math operator"),
    ("\\left", "\\left(", "Auto-sized left delimiter"),
    ("\\right", "\\right)", "Auto-sized right delimiter"),
    ("\\toprule", "\\toprule", "Booktabs top rule"),
    ("\\midrule", "\\midrule", "Booktabs middle rule"),
    ("\\bottomrule", "\\bottomrule", "Booktabs bottom rule"),
    ("\\multirow", "\\multirow{", "Multi-row table cell"),
    ("\\multicolumn", "\\multicolumn{", "Multi-column table cell"),
    ("\\vspace", "\\vspace{", "Vertical space adjustment"),
    ("\\footnote", "\\footnote{", "Footnote"),
    ("\\url", "\\url{", "Clickable URL"),
    ("\\href", "\\href{", "Hyperlink with label"),
];

/// Returns true if `new_text` should immediately trigger the LaTeX completion menu.
pub fn is_trigger_text(new_text: &str) -> bool {
    matches!(new_text, "\\" | "{" | "," | "/" | ":")
        || new_text
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Compute context-aware LaTeX completions at `cursor` (byte offset in `text`).
pub fn complete_at(
    text: &str,
    cursor: usize,
    index: &ProjectIndex,
    project_files: &[String],
) -> Vec<TexCompletionItem> {
    let cursor = cursor.min(text.len());
    let line_start = text[..cursor].rfind('\n').map_or(0, |idx| idx + 1);
    let prefix_line = &text[line_start..cursor];

    // 1. Citation keys: `\cite{...}`, `\citep{a, b}`
    if let Some(cap) = CITE_CTX_RE.captures(prefix_line) {
        let inside = &cap[1];
        let query = inside.rsplit(',').next().unwrap_or("").trim_start();
        let replace_start = cursor - query.len();
        return complete_citations(index, query, replace_start..cursor);
    }

    // 2. Reference labels: `\ref{...}`, `\cref{a,b}`, `\eqref{...}`
    if let Some(cap) = REF_CTX_RE.captures(prefix_line) {
        let inside = &cap[1];
        let query = inside.rsplit(',').next().unwrap_or("").trim_start();
        let replace_start = cursor - query.len();
        return complete_labels(index, query, replace_start..cursor);
    }

    // 3. `\input{...}` / `\include{...}` -> project `.tex` files
    if let Some(cap) = INPUT_CTX_RE.captures(prefix_line) {
        let query = cap[1].trim();
        let replace_start = cursor - cap[1].len();
        return complete_tex_files(project_files, query, replace_start..cursor);
    }

    // 4. `\includegraphics{...}` -> project figures (pdf/png/jpg/svg/eps)
    if let Some(cap) = GRAPHICS_CTX_RE.captures(prefix_line) {
        let query = cap[1].trim();
        let replace_start = cursor - cap[1].len();
        return complete_graphics_files(index, project_files, query, replace_start..cursor);
    }

    // 5. `\begin{...}` / `\end{...}` -> environments
    if let Some(cap) = ENV_CTX_RE.captures(prefix_line) {
        let query = &cap[1];
        let replace_start = cursor - query.len();
        return complete_environments(query, replace_start..cursor);
    }

    // 6. Commands & project custom macros (`\...`)
    if let Some(cap) = CMD_CTX_RE.captures(prefix_line) {
        let query = &cap[1];
        let replace_start = cursor - query.len();
        return complete_commands(index, query, replace_start..cursor);
    }

    Vec::new()
}

fn complete_citations(
    index: &ProjectIndex,
    query: &str,
    range: Range<usize>,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let mut items: Vec<TexCompletionItem> = index
        .citations
        .iter()
        .filter(|c| {
            q.is_empty()
                || c.key.to_ascii_lowercase().contains(&q)
                || c.title.to_ascii_lowercase().contains(&q)
                || c.authors.to_ascii_lowercase().contains(&q)
        })
        .map(|c| {
            let prefix_hit = c.key.to_ascii_lowercase().starts_with(&q);
            let mut detail_parts = Vec::new();
            if !c.year.is_empty() {
                detail_parts.push(c.year.clone());
            }
            if !c.venue.is_empty() {
                detail_parts.push(c.venue.clone());
            }
            let detail = if detail_parts.is_empty() {
                Some(c.title.clone())
            } else {
                Some(format!("{} · {}", detail_parts.join(" "), c.title))
            };
            let doc = if !c.authors.is_empty() {
                Some(format!("**{}**\n\n{}", c.title, c.authors))
            } else {
                Some(c.title.clone())
            };
            TexCompletionItem {
                label: c.key.clone(),
                insert_text: c.key.clone(),
                detail,
                documentation: doc,
                kind: CompletionKind::Citation,
                replace_range: range.clone(),
                sort_rank: if prefix_hit { 0 } else { 1 },
            }
        })
        .collect();
    items.sort_by(|a, b| a.sort_rank.cmp(&b.sort_rank).then(a.label.cmp(&b.label)));
    items.truncate(60);
    items
}

fn complete_labels(
    index: &ProjectIndex,
    query: &str,
    range: Range<usize>,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let mut items: Vec<TexCompletionItem> = index
        .labels
        .iter()
        .filter(|l| {
            q.is_empty()
                || l.label.to_ascii_lowercase().contains(&q)
                || l.title.to_ascii_lowercase().contains(&q)
        })
        .map(|l| {
            let prefix_hit = l.label.to_ascii_lowercase().starts_with(&q);
            let kind_tag = match l.kind {
                LabelKind::Figure => "Fig",
                LabelKind::Table => "Tab",
                LabelKind::Equation => "Eq",
                LabelKind::Algorithm => "Alg",
                LabelKind::Section => "Sec",
                LabelKind::Reference => "Ref",
            };
            let num_info = match (&l.compiled_number, &l.compiled_page) {
                (Some(n), Some(p)) => format!(" ({n}, p.{p})"),
                (Some(n), None) => format!(" ({n})"),
                _ => String::new(),
            };
            TexCompletionItem {
                label: l.label.clone(),
                insert_text: l.label.clone(),
                detail: Some(format!("[{kind_tag}{num_info}] {}", l.title)),
                documentation: Some(format!("{}:{}\n\n`{}`", l.path, l.line, l.snippet)),
                kind: CompletionKind::Reference,
                replace_range: range.clone(),
                sort_rank: if prefix_hit { 0 } else { 1 },
            }
        })
        .collect();
    items.sort_by(|a, b| a.sort_rank.cmp(&b.sort_rank).then(a.label.cmp(&b.label)));
    items.truncate(60);
    items
}

fn complete_tex_files(
    project_files: &[String],
    query: &str,
    range: Range<usize>,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let mut items: Vec<TexCompletionItem> = project_files
        .iter()
        .filter(|p| p.to_ascii_lowercase().ends_with(".tex"))
        .filter(|p| q.is_empty() || p.to_ascii_lowercase().contains(&q))
        .map(|p| {
            let stem_path = p.strip_suffix(".tex").unwrap_or(p).to_string();
            TexCompletionItem {
                label: p.clone(),
                insert_text: stem_path,
                detail: Some("TeX source".into()),
                documentation: None,
                kind: CompletionKind::File,
                replace_range: range.clone(),
                sort_rank: if p.to_ascii_lowercase().starts_with(&q) {
                    0
                } else {
                    1
                },
            }
        })
        .collect();
    items.sort_by(|a, b| a.sort_rank.cmp(&b.sort_rank).then(a.label.cmp(&b.label)));
    items.truncate(50);
    items
}

fn complete_graphics_files(
    index: &ProjectIndex,
    project_files: &[String],
    query: &str,
    range: Range<usize>,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let mut items = Vec::new();
    for path in project_files {
        let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "pdf" | "png" | "jpg" | "jpeg" | "eps" | "svg"
        ) {
            continue;
        }
        // Strip matching `\graphicspath` prefix if present so insertion stays idiomatic.
        let insert = index
            .graphics_paths
            .iter()
            .find_map(|gp| {
                let prefix = gp.trim_end_matches('/');
                path.strip_prefix(&format!("{prefix}/"))
            })
            .unwrap_or(path)
            .to_string();
        if !q.is_empty()
            && !path.to_ascii_lowercase().contains(&q)
            && !insert.to_ascii_lowercase().contains(&q)
        {
            continue;
        }
        items.push(TexCompletionItem {
            label: insert.clone(),
            insert_text: insert,
            detail: Some(path.clone()),
            documentation: None,
            kind: CompletionKind::File,
            replace_range: range.clone(),
            sort_rank: if path.to_ascii_lowercase().starts_with(&q) {
                0
            } else {
                1
            },
        });
    }
    items.sort_by(|a, b| a.sort_rank.cmp(&b.sort_rank).then(a.label.cmp(&b.label)));
    items.truncate(50);
    items
}

fn complete_environments(query: &str, range: Range<usize>) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let mut items: Vec<TexCompletionItem> = CS_ENVIRONMENTS
        .iter()
        .filter(|(name, _)| q.is_empty() || name.to_ascii_lowercase().contains(&q))
        .map(|(name, desc)| TexCompletionItem {
            label: (*name).to_string(),
            insert_text: (*name).to_string(),
            detail: Some((*desc).to_string()),
            documentation: None,
            kind: CompletionKind::Environment,
            replace_range: range.clone(),
            sort_rank: if name.to_ascii_lowercase().starts_with(&q) {
                0
            } else {
                1
            },
        })
        .collect();
    items.sort_by(|a, b| a.sort_rank.cmp(&b.sort_rank).then(a.label.cmp(&b.label)));
    items
}

fn complete_commands(
    index: &ProjectIndex,
    query: &str,
    range: Range<usize>,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let mut items = Vec::new();

    for m in &index.macros {
        if !q.is_empty() && !m.name.to_ascii_lowercase().contains(&q) {
            continue;
        }
        let insert = if m.arg_count > 0 {
            format!("{}{{", m.name)
        } else {
            m.name.clone()
        };
        items.push(TexCompletionItem {
            label: m.name.clone(),
            insert_text: insert,
            detail: Some(format!("macro → {}", m.body)),
            documentation: Some(format!("Defined in {}:{}", m.path, m.line)),
            kind: CompletionKind::Macro,
            replace_range: range.clone(),
            sort_rank: if m.name.to_ascii_lowercase().starts_with(&q) {
                0
            } else {
                1
            },
        });
    }

    for &(name, insert, desc) in CORE_COMMANDS {
        if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) {
            continue;
        }
        if items.iter().any(|i| i.label == name) {
            continue;
        }
        items.push(TexCompletionItem {
            label: name.to_string(),
            insert_text: insert.to_string(),
            detail: Some(desc.to_string()),
            documentation: None,
            kind: CompletionKind::Command,
            replace_range: range.clone(),
            sort_rank: if name.to_ascii_lowercase().starts_with(&q) {
                2
            } else {
                3
            },
        });
    }

    items.sort_by(|a, b| a.sort_rank.cmp(&b.sort_rank).then(a.label.cmp(&b.label)));
    items.truncate(60);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{CitationEntry, LabelEntry, MacroDef};

    #[test]
    fn completes_citations_refs_macros_and_graphics() {
        let mut idx = ProjectIndex::default();
        idx.citations.push(CitationEntry {
            key: "vaswani2017".into(),
            entry_type: "inproceedings".into(),
            title: "Attention Is All You Need".into(),
            authors: "Vaswani et al.".into(),
            year: "2017".into(),
            venue: "NeurIPS".into(),
            doi: None,
            arxiv_id: None,
            path: "refs.bib".into(),
            line: 1,
        });
        idx.labels.push(LabelEntry {
            label: "fig:arch".into(),
            kind: LabelKind::Figure,
            title: "System Architecture".into(),
            snippet: "\\label{fig:arch}".into(),
            path: "sections/method.tex".into(),
            line: 10,
            image_path: Some("arch.pdf".into()),
            compiled_number: Some("1".into()),
            compiled_page: Some("3".into()),
        });
        idx.macros.push(MacroDef {
            name: "\\method".into(),
            arg_count: 0,
            body: "FolioNet".into(),
            path: "main.tex".into(),
            line: 4,
        });
        idx.graphics_paths.push("figures/".into());

        let cite_src = "See \\citep{vas";
        let cites = complete_at(cite_src, cite_src.len(), &idx, &[]);
        assert_eq!(cites.len(), 1);
        assert_eq!(cites[0].label, "vaswani2017");

        let ref_src = "In \\cref{fig:";
        let refs = complete_at(ref_src, ref_src.len(), &idx, &[]);
        assert_eq!(refs.len(), 1);
        assert!(refs[0].detail.as_deref().unwrap().contains("1, p.3"));

        let cmd_src = "We propose \\met";
        let cmds = complete_at(cmd_src, cmd_src.len(), &idx, &[]);
        assert_eq!(cmds[0].label, "\\method");

        let img_src = "\\includegraphics[width=\\linewidth]{ar";
        let files = vec!["figures/arch.pdf".into(), "main.tex".into()];
        let imgs = complete_at(img_src, img_src.len(), &idx, &files);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].insert_text, "arch.pdf");
    }
}
