use gpui::SharedString;

use gpui_kit::base::text::editor_host::ColumnAlign;

/// Public, payload-light projection of a block's kind, for matching in
/// toolbar code. Payloads (code language, table alignments, definition
/// targets) stay in the crate-internal `BlockKindData`.
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockKind {
    // containers
    Root,
    Blockquote,
    List {
        ordered: bool,
    },
    ListItem {
        checked: Option<bool>,
    },
    Table,
    TableRow,
    TableCell,
    Columns,
    Column,
    // text-bearing leaves
    Paragraph,
    Heading {
        level: u8,
    },
    CodeBlock,
    FrontMatter,
    // atomic leaves
    /// Reserved: on main, images are inline nodes inside a paragraph, so the
    /// spike stores them as inline atoms and never creates this kind.
    Image,
    HorizontalRule,
    Break,
    Custom,
    Definition,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FoldSyntax {
    Details { opening: SharedString, summary_opening: SharedString },
    Alert { name: SharedString },
}

/// Internal kind with payload.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BlockKindData {
    Root,
    Blockquote,
    Alert { name: SharedString },
    Fold { syntax: FoldSyntax, initially_open: bool },
    List {
        ordered: bool,
        start: Option<u32>,
    },
    ListItem {
        checked: Option<bool>,
        spread: bool,
    },
    Table {
        aligns: Vec<ColumnAlign>,
    },
    HtmlTable(std::sync::Arc<super::html_table_model::Source>),
    HtmlTableRow(super::html_table_model::Row),
    HtmlTableCell(super::html_table_model::Cell),
    TableRow,
    TableCell,
    Columns,
    Column {
        /// Width share in tenths of a percent (siblings sum to `COLUMN_WIDTH_TOTAL` = 1000).
        width: u16,
    },
    Paragraph,
    Heading {
        level: u8,
    },
    CodeBlock {
        lang: Option<SharedString>,
        meta: Option<SharedString>,
    },
    FrontMatter {
        opening: SharedString,
        // Source separator before the closing fence, including a single blank YAML line.
        yaml_ending: SharedString,
        closing: SharedString,
    },
    HorizontalRule,
    Break {
        html: bool,
    },
    Custom,
    Definition {
        identifier: SharedString,
        url: SharedString,
        title: Option<SharedString>,
    },
    FootnoteSection,
    Footnote {
        identifier: SharedString,
    },
    Unknown,
}

impl BlockKindData {
    pub(crate) fn public(&self) -> BlockKind {
        match self {
            Self::Root => BlockKind::Root,
            Self::Blockquote | Self::Alert { .. } | Self::Fold { .. } => BlockKind::Blockquote,
            Self::List { ordered, .. } => BlockKind::List { ordered: *ordered },
            Self::ListItem { checked, .. } => BlockKind::ListItem { checked: *checked },
            Self::Table { .. } | Self::HtmlTable(_) => BlockKind::Table,
            Self::TableRow | Self::HtmlTableRow(_) => BlockKind::TableRow,
            Self::TableCell | Self::HtmlTableCell(_) => BlockKind::TableCell,
            Self::Columns => BlockKind::Columns,
            Self::Column { .. } => BlockKind::Column,
            Self::Paragraph => BlockKind::Paragraph,
            Self::Heading { level } => BlockKind::Heading { level: *level },
            Self::CodeBlock { .. } => BlockKind::CodeBlock,
            Self::FrontMatter { .. } => BlockKind::FrontMatter,
            Self::HorizontalRule => BlockKind::HorizontalRule,
            Self::Break { .. } => BlockKind::Break,
            Self::Custom => BlockKind::Custom,
            Self::Definition { .. } => BlockKind::Definition,
            Self::FootnoteSection => BlockKind::Custom,
            Self::Footnote { .. } => BlockKind::Custom,
            Self::Unknown => BlockKind::Unknown,
        }
    }

    /// Whether this kind holds child blocks.
    pub(crate) fn is_container(&self) -> bool {
        matches!(
            self,
            Self::Root
                | Self::Blockquote
                | Self::Alert { .. }
                | Self::Fold { .. }
                | Self::List { .. }
                | Self::ListItem { .. }
                | Self::Table { .. }
                | Self::TableRow
                | Self::HtmlTable(_)
                | Self::HtmlTableRow(_)
                | Self::Columns
                | Self::Column { .. }
                | Self::FootnoteSection
                | Self::Footnote { .. }
        )
    }

    /// Whether this kind holds editable inline text.
    pub(crate) fn is_textblock(&self) -> bool {
        matches!(
            self,
            Self::Paragraph | Self::Heading { .. } | Self::TableCell | Self::HtmlTableCell(_)
        )
    }

    pub(crate) fn is_table_cell(&self) -> bool {
        matches!(self, Self::TableCell | Self::HtmlTableCell(_))
    }

    pub(crate) fn is_table(&self) -> bool {
        matches!(self, Self::Table { .. } | Self::HtmlTable(_))
    }
}

/// Total width units across sibling columns (1000 = 100.0%, 0.1% precision).
pub(crate) const COLUMN_WIDTH_TOTAL: u16 = 1000;
/// Maximum columns allowed in a single `Columns` row.
pub(crate) const MAX_COLUMNS: usize = 4;
/// Minimum width ratio per column in tenths of a percent (12.0%).
pub(crate) const MIN_COLUMN_WIDTH_UNITS: u16 = 120;

/// Equal width distribution summing to `COLUMN_WIDTH_TOTAL`.
pub(crate) fn equal_column_widths(count: usize) -> Vec<u16> {
    if count == 0 {
        return Vec::new();
    }
    let base = COLUMN_WIDTH_TOTAL / count as u16;
    let rem = (COLUMN_WIDTH_TOTAL % count as u16) as usize;
    (0..count)
        .map(|ix| base + u16::from(ix < rem))
        .collect()
}

/// Normalize arbitrary column width weights so every column meets the minimum
/// width floor and the total equals `COLUMN_WIDTH_TOTAL`. Idempotent.
pub(crate) fn normalize_column_widths(raw: &[u16]) -> Vec<u16> {
    let n = raw.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![COLUMN_WIDTH_TOTAL];
    }
    let min_w = MIN_COLUMN_WIDTH_UNITS.min(COLUMN_WIDTH_TOTAL / n as u16);
    let sum: u32 = raw.iter().map(|&w| w as u32).sum();
    if sum == 0 {
        return equal_column_widths(n);
    }
    if sum == COLUMN_WIDTH_TOTAL as u32 && raw.iter().all(|&w| w >= min_w) {
        return raw.to_vec();
    }
    let mut out: Vec<u16> = raw
        .iter()
        .map(|&w| {
            let scaled = ((w as f64 / sum as f64) * COLUMN_WIDTH_TOTAL as f64).round() as u16;
            scaled.max(min_w)
        })
        .collect();
    let mut total: i32 = out.iter().map(|&w| w as i32).sum();
    let target = COLUMN_WIDTH_TOTAL as i32;
    while total > target {
        let Some((ix, _)) = out
            .iter()
            .enumerate()
            .filter(|(_, w)| **w > min_w)
            .max_by_key(|(_, w)| **w)
        else {
            break;
        };
        out[ix] -= 1;
        total -= 1;
    }
    while total < target {
        let ix = out
            .iter()
            .enumerate()
            .max_by_key(|(ix, w)| (**w, std::cmp::Reverse(*ix)))
            .map(|(ix, _)| ix)
            .unwrap_or(0);
        out[ix] += 1;
        total += 1;
    }
    out
}
