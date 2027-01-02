//! Card Notes (`.card.md`) domain model, unified sticky note surface, and Card Wall view.

pub mod model;
pub mod sticky;
pub mod wall;

pub use model::{
    CARD_CHAR_LIMIT, CardColor, CardContentResolver, CardDocument, build_new_card_source,
    card_plain_lines, card_preview_title, current_iso_timestamp, extract_inline_hashtags,
    generate_card_filename, measure_card_length, parse_card_document, push_topics_from_input,
    update_card_source,
};
pub use wall::{CardWallEvent, CardWallPane};
