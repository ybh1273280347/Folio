//! Card Notes (`.card.md`) domain model, unified sticky note surface, and Card Wall view.

pub mod model;
pub mod sticky;
pub mod wall;

pub use model::{
    CARD_CHAR_LIMIT, CardColor, CardContentResolver, CardDocument, build_new_card_source,
    card_plain_lines, card_preview_title, current_iso_timestamp,
    generate_card_stem, measure_card_length, parse_card_document, push_topics_from_input,
    update_card_source,
};
pub use wall::{CardWallEvent, CardWallPane};

#[derive(Clone, Debug)]
pub struct CardEdit {
    pub rel_path: String,
    pub revision: String,
    pub body: String,
    pub color: CardColor,
    pub topics: Vec<String>,
}
