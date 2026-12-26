//! Pure-Rust context-aware LaTeX completion engine powered by `ProjectIndex`.

use crate::UiLang;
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

const CS_ENVIRONMENTS: &[(&str, &str, &str)] = &[
    ("figure", "浮动图片环境", "Floating figure environment"),
    ("figure*", "双栏跨页图片环境", "Two-column spanning figure"),
    ("subfigure", "子图面板环境", "Sub-figure panel"),
    ("table", "浮动表格环境", "Floating table environment"),
    ("table*", "双栏跨页表格环境", "Two-column spanning table"),
    ("tabular", "表格网格", "Table grid"),
    ("equation", "带编号块级公式", "Numbered display equation"),
    ("equation*", "无编号块级公式", "Unnumbered display equation"),
    ("align", "带编号多行对齐公式", "Aligned multi-line equations"),
    ("align*", "无编号多行对齐公式", "Unnumbered aligned equations"),
    ("algorithm", "浮动算法伪代码块", "Floating algorithm block"),
    ("algorithmic", "算法伪代码正文", "Algorithmic pseudocode body"),
    ("itemize", "无序项目列表", "Bulleted list"),
    ("enumerate", "有序编号列表", "Numbered list"),
    ("description", "带标签说明列表", "Labeled description list"),
    ("minted", "语法高亮代码块（需 -shell-escape）", "Syntax-highlighted code block (-shell-escape)"),
    ("lstlisting", "代码清单块", "Code listing block"),
    ("theorem", "定理环境", "Theorem statement"),
    ("lemma", "引理环境", "Lemma statement"),
    ("proposition", "命题环境", "Proposition statement"),
    ("corollary", "推论环境", "Corollary statement"),
    ("definition", "定义环境", "Definition block"),
    ("proof", "数学证明环境", "Mathematical proof"),
    ("abstract", "论文摘要", "Paper abstract"),
    ("minipage", "行内迷你页盒", "Inline mini-page box"),
    ("cases", "分段函数大括号", "Piecewise math cases"),
    ("bmatrix", "方括号矩阵", "Bracketed matrix"),
    ("pmatrix", "圆括号矩阵", "Parenthesized matrix"),
];

const CORE_COMMANDS: &[(&str, &str, &str, &str)] = &[
    ("\\section", "\\section{", "一级章节标题", "Top-level section"),
    ("\\subsection", "\\subsection{", "二级小节标题", "Subsection"),
    ("\\subsubsection", "\\subsubsection{", "三级小节标题", "Sub-subsection"),
    ("\\paragraph", "\\paragraph{", "段首行内标题", "Inline paragraph heading"),
    ("\\textbf", "\\textbf{", "加粗文本", "Bold text"),
    ("\\emph", "\\emph{", "强调文本", "Emphasized text"),
    ("\\textit", "\\textit{", "倾斜文本", "Italic text"),
    ("\\texttt", "\\texttt{", "等宽代码文本", "Monospace code text"),
    ("\\cite", "\\cite{", "文献引用", "Citation"),
    ("\\citep", "\\citep{", "括号文献引用 (natbib)", "Parenthetical citation (natbib)"),
    ("\\citet", "\\citet{", "正文文献引用 (natbib)", "Textual citation (natbib)"),
    ("\\ref", "\\ref{", "交叉引用", "Cross-reference"),
    ("\\eqref", "\\eqref{", "公式编号引用 (amsmath)", "Equation reference (amsmath)"),
    ("\\cref", "\\cref{", "智能交叉引用 (cleveref)", "Clever reference (cleveref)"),
    ("\\Cref", "\\Cref{", "句首大写智能引用", "Capitalized clever reference"),
    ("\\label", "\\label{", "定义交叉引用标签", "Define cross-reference label"),
    ("\\input", "\\input{", "引入子 TeX 源文件", "Include TeX source file"),
    ("\\includegraphics", "\\includegraphics[width=\\linewidth]{", "插入图片或矢量 PDF", "Include image/PDF figure"),
    ("\\caption", "\\caption{", "图表标题", "Figure or table caption"),
    ("\\begin", "\\begin{", "开始环境", "Open environment"),
    ("\\end", "\\end{", "结束环境", "Close environment"),
    ("\\newcommand", "\\newcommand{\\", "定义自定义宏", "Define custom macro"),
    ("\\usepackage", "\\usepackage{", "引入宏包", "Load LaTeX package"),
    ("\\frac", "\\frac{", "分式", "Fraction"),
    ("\\sum", "\\sum_{", "求和符号", "Summation"),
    ("\\prod", "\\prod_{", "连乘符号", "Product"),
    ("\\mathbb", "\\mathbb{", "黑板粗体（如 R、E）", "Blackboard bold (e.g. R, E)"),
    ("\\mathcal", "\\mathcal{", "花体数学字母", "Calligraphic math font"),
    ("\\mathbf", "\\mathbf{", "数学粗体符号", "Bold math symbol"),
    ("\\mathrm", "\\mathrm{", "数学正体文本", "Roman math text"),
    ("\\operatorname", "\\operatorname{", "数学算子名", "Math operator"),
    ("\\left", "\\left(", "自适应左括号", "Auto-sized left delimiter"),
    ("\\right", "\\right)", "自适应右括号", "Auto-sized right delimiter"),
    ("\\toprule", "\\toprule", "三线表顶线 (booktabs)", "Booktabs top rule"),
    ("\\midrule", "\\midrule", "三线表中线 (booktabs)", "Booktabs middle rule"),
    ("\\bottomrule", "\\bottomrule", "三线表底线 (booktabs)", "Booktabs bottom rule"),
    ("\\multirow", "\\multirow{", "跨行合并单元格", "Multi-row table cell"),
    ("\\multicolumn", "\\multicolumn{", "跨列合并单元格", "Multi-column table cell"),
    ("\\vspace", "\\vspace{", "垂直间距调整", "Vertical space adjustment"),
    ("\\footnote", "\\footnote{", "脚注", "Footnote"),
    ("\\url", "\\url{", "可点击链接", "Clickable URL"),
    ("\\href", "\\href{", "带文字超链接", "Hyperlink with label"),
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
    complete_at_localized(text, cursor, index, project_files, UiLang::En)
}

/// Compute localized context-aware LaTeX completions at `cursor` (byte offset in `text`).
pub fn complete_at_localized(
    text: &str,
    cursor: usize,
    index: &ProjectIndex,
    project_files: &[String],
    lang: UiLang,
) -> Vec<TexCompletionItem> {
    let cursor = cursor.min(text.len());
    let line_start = text[..cursor].rfind('\n').map_or(0, |idx| idx + 1);
    let prefix_line = &text[line_start..cursor];
    if crate::root::strip_tex_comment(prefix_line).len() != prefix_line.len() {
        return Vec::new();
    }

    // 1. Citation keys: `\cite{...}`, `\citep{a, b}`
    if let Some(cap) = CITE_CTX_RE.captures(prefix_line) {
        let inside = &cap[1];
        let query = inside.rsplit(',').next().unwrap_or("").trim_start();
        let replace_start = cursor - query.len();
        return complete_citations(index, query, replace_start..cursor, lang);
    }

    // 2. Reference labels: `\ref{...}`, `\cref{a,b}`, `\eqref{...}`
    if let Some(cap) = REF_CTX_RE.captures(prefix_line) {
        let inside = &cap[1];
        let query = inside.rsplit(',').next().unwrap_or("").trim_start();
        let replace_start = cursor - query.len();
        return complete_labels(index, query, replace_start..cursor, lang);
    }

    // 3. `\input{...}` / `\include{...}` -> project `.tex` files
    if let Some(cap) = INPUT_CTX_RE.captures(prefix_line) {
        let query = cap[1].trim();
        let replace_start = cursor - cap[1].len();
        return complete_tex_files(project_files, query, replace_start..cursor, lang);
    }

    // 4. `\includegraphics{...}` -> project figures (pdf/png/jpg/svg/eps)
    if let Some(cap) = GRAPHICS_CTX_RE.captures(prefix_line) {
        let query = cap[1].trim();
        let replace_start = cursor - cap[1].len();
        return complete_graphics_files(index, project_files, query, replace_start..cursor, lang);
    }

    // 5. `\begin{...}` / `\end{...}` -> environments
    if let Some(cap) = ENV_CTX_RE.captures(prefix_line) {
        let query = &cap[1];
        let replace_start = cursor - query.len();
        return complete_environments(query, replace_start..cursor, lang);
    }

    // 6. Commands & project custom macros (`\...`)
    if let Some(cap) = CMD_CTX_RE.captures(prefix_line) {
        let query = &cap[1];
        let replace_start = cursor - query.len();
        return complete_commands(index, query, replace_start..cursor, lang);
    }

    Vec::new()
}

// Keep source order for duplicate keys. Build documentation only for visible hits.
fn ranked_hits<'a, T>(
    entries: &'a [T],
    query: &str,
    key: impl Fn(&T) -> &str,
    metadata_matches: impl Fn(&T) -> bool,
) -> impl Iterator<Item = (u8, &'a T)> {
    let mut hits: Vec<_> = entries.iter().enumerate().filter_map(|(i, entry)| {
        let name = key(entry);
        let prefix = name.get(..query.len()).is_some_and(|s| s.eq_ignore_ascii_case(query));
        (prefix || name.to_ascii_lowercase().contains(query) || metadata_matches(entry))
            .then_some((u8::from(!prefix), name, i))
    }).collect();
    if hits.len() > 60 {
        hits.select_nth_unstable(60);
        hits.truncate(60);
    }
    hits.sort_unstable();
    hits.into_iter().map(move |(rank, _, i)| (rank, &entries[i]))
}

fn complete_citations(
    index: &ProjectIndex,
    query: &str,
    range: Range<usize>,
    lang: UiLang,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    ranked_hits(&index.citations, &q, |c| &c.key, |c| {
        c.title.to_ascii_lowercase().contains(&q) || c.authors.to_ascii_lowercase().contains(&q)
    })
        .map(|(sort_rank, c)| {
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
            let mut doc = format!("**{}**", if c.title.is_empty() { &c.key } else { &c.title });
            if !c.authors.is_empty() {
                doc.push_str(&format!("\n\n{}", c.authors));
            }
            if !detail_parts.is_empty() {
                doc.push_str(&format!("\n\n{}", detail_parts.join(" · ")));
            }
            doc.push_str(&format!(
                "\n\n{} `{}:{}`",
                lang.pick("来源：", "Source: "),
                c.path,
                c.line
            ));
            TexCompletionItem {
                label: c.key.clone(),
                insert_text: c.key.clone(),
                detail,
                documentation: Some(doc),
                kind: CompletionKind::Citation,
                replace_range: range.clone(),
                sort_rank,
            }
        })
        .collect()
}

fn complete_labels(
    index: &ProjectIndex,
    query: &str,
    range: Range<usize>,
    lang: UiLang,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    ranked_hits(&index.labels, &q, |l| &l.label, |l| l.title.to_ascii_lowercase().contains(&q))
        .map(|(sort_rank, l)| {
            let kind_tag = match l.kind {
                LabelKind::Figure => lang.pick("图", "Fig"),
                LabelKind::Table => lang.pick("表", "Tab"),
                LabelKind::Equation => lang.pick("公式", "Eq"),
                LabelKind::Algorithm => lang.pick("算法", "Alg"),
                LabelKind::Section => lang.pick("章节", "Sec"),
                LabelKind::Reference => lang.pick("标签", "Ref"),
            };
            let num_info = match (&l.compiled_number, &l.compiled_page) {
                (Some(n), Some(p)) => match lang {
                    UiLang::Zh => format!(" {n} · 第 {p} 页"),
                    UiLang::En => format!(" ({n}, p.{p})"),
                },
                (Some(n), None) => match lang {
                    UiLang::Zh => format!(" {n}"),
                    UiLang::En => format!(" ({n})"),
                },
                _ => String::new(),
            };
            let detail = format!("[{kind_tag}{num_info}] {}", l.title);
            let doc = format!(
                "**{kind_tag}{num_info}** — {}\n\n`{}:{}`\n\n`{}`",
                l.title, l.path, l.line, l.snippet
            );
            TexCompletionItem {
                label: l.label.clone(),
                insert_text: l.label.clone(),
                detail: Some(detail),
                documentation: Some(doc),
                kind: CompletionKind::Reference,
                replace_range: range.clone(),
                sort_rank,
            }
        })
        .collect()
}

fn complete_tex_files(
    project_files: &[String],
    query: &str,
    range: Range<usize>,
    lang: UiLang,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let desc = lang.pick("TeX 源文件", "TeX source");
    let mut items: Vec<TexCompletionItem> = project_files
        .iter()
        .filter(|p| p.to_ascii_lowercase().ends_with(".tex"))
        .filter(|p| q.is_empty() || p.to_ascii_lowercase().contains(&q))
        .map(|p| {
            let stem_path = p[..p.len() - ".tex".len()].to_string();
            TexCompletionItem {
                label: p.clone(),
                insert_text: stem_path,
                detail: Some(desc.into()),
                documentation: Some(format!("{desc}: `{p}`")),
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
    lang: UiLang,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let img_prefix = lang.pick("插图文件", "Figure file");
    let mut items = Vec::new();
    for path in project_files {
        let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "pdf" | "png" | "jpg" | "jpeg" | "eps" | "svg" | "webp"
        ) {
            continue;
        }
        // Strip matching `\graphicspath` prefix if present so insertion stays idiomatic.
        let insert = index
            .graphics_paths
            .iter()
            .find_map(|gp| {
                let prefix = gp.trim_start_matches("./").trim_end_matches('/');
                path.strip_prefix(prefix)?.strip_prefix('/')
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
            documentation: Some(format!("{img_prefix}: `{path}`")),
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

fn complete_environments(
    query: &str,
    range: Range<usize>,
    lang: UiLang,
) -> Vec<TexCompletionItem> {
    let q = query.to_ascii_lowercase();
    let mut items: Vec<TexCompletionItem> = CS_ENVIRONMENTS
        .iter()
        .filter(|(name, _, _)| q.is_empty() || name.to_ascii_lowercase().contains(&q))
        .map(|(name, zh, en)| {
            let desc = lang.pick(zh, en);
            TexCompletionItem {
                label: (*name).to_string(),
                insert_text: (*name).to_string(),
                detail: Some(desc.to_string()),
                documentation: Some(format!("**`{name}`** — {desc}")),
                kind: CompletionKind::Environment,
                replace_range: range.clone(),
                sort_rank: if name.to_ascii_lowercase().starts_with(&q) {
                    0
                } else {
                    1
                },
            }
        })
        .collect();
    items.sort_by(|a, b| a.sort_rank.cmp(&b.sort_rank).then(a.label.cmp(&b.label)));
    items
}

fn complete_commands(
    index: &ProjectIndex,
    query: &str,
    range: Range<usize>,
    lang: UiLang,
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
        let macro_prefix = lang.pick("自定义宏", "macro");
        let defined_in = lang.pick("定义于", "Defined in");
        items.push(TexCompletionItem {
            label: m.name.clone(),
            insert_text: insert,
            detail: Some(format!("{macro_prefix} → {}", m.body)),
            documentation: Some(format!(
                "**{macro_prefix}** `{}`\n\n```latex\n{}\n```\n\n{defined_in} `{}:{}`",
                m.name, m.body, m.path, m.line
            )),
            kind: CompletionKind::Macro,
            replace_range: range.clone(),
            sort_rank: if m.name.to_ascii_lowercase().starts_with(&q) {
                0
            } else {
                1
            },
        });
    }

    for &(name, insert, zh, en) in CORE_COMMANDS {
        if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) {
            continue;
        }
        if items.iter().any(|i| i.label == name) {
            continue;
        }
        let desc = lang.pick(zh, en);
        items.push(TexCompletionItem {
            label: name.to_string(),
            insert_text: insert.to_string(),
            detail: Some(desc.to_string()),
            documentation: Some(format!("**`{name}`** — {desc}")),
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
    fn ranks_prefix_above_metadata_before_limiting_multi_cite_results() {
        let mut bib = (0..65).map(|i| format!("@book{{a{i:02},title={{Target}}}}\n")).collect::<String>();
        bib.push_str("@book{target, title={Book}}");
        let idx = ProjectIndex {
            citations: crate::index::parse_bib_entries("refs.bib", &bib),
            ..Default::default()
        };
        let src = "文\\cite{prev, Tar";
        let hits = complete_at(src, src.len(), &idx, &[]);
        assert_eq!(hits.len(), 60);
        assert_eq!(hits[0].label, "target");
        assert_eq!(hits[59].label, "a58");
        assert_eq!(&src[hits[0].replace_range.clone()], "Tar");
    }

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
