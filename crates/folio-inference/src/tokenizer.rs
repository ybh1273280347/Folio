use flate2::read::GzDecoder;
use std::{io::Read, sync::LazyLock};
use tokenizers::{Encoding, Tokenizer};

pub(super) static TOKENIZER: LazyLock<Tokenizer> = LazyLock::new(|| {
    let compressed = include_bytes!("../resources/qwen3-embedding-tokenizer.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(compressed.as_slice())
        .read_to_end(&mut json)
        .expect("the bundled tokenizer gzip is valid");
    let mut tokenizer =
        Tokenizer::from_bytes(json).expect("the bundled Qwen3-Embedding tokenizer is valid");
    // Document and query text must never emit control IDs. Qwen also registers
    // delimiters such as <think> as ordinary added tokens in the bundled tokenizer.
    let control_tokens = tokenizer.get_added_tokens_decoder();
    tokenizer
        .add_special_tokens(control_tokens.into_values().map(|token| token.special(true)))
        .expect("bundled Qwen3 added tokens are valid");
    tokenizer.set_encode_special_tokens(true);
    tokenizer
});

/// Encode plain text with byte offsets for document chunking.
pub fn encode(text: &str) -> Encoding {
    TOKENIZER
        .encode(text, false)
        .expect("Qwen3 BPE encodes UTF-8 text")
}
