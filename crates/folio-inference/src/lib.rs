//! Shared Qwen3 input encoding, CUDA inference and local image OCR.

#[cfg(feature = "ocr")]
pub mod ocr;

#[cfg(windows)]
pub mod cuda_engine;
#[cfg(windows)]
mod cuda_ptx;
mod tokenizer;

pub use tokenizer::encode;

const QUERY_INSTRUCT: &str =
    "Instruct: Given a search query, retrieve relevant passages from personal notes and papers\nQuery: ";

/// Apply the embedding instruction to queries only, for both CUDA and HTTP.
pub fn embedding_query(text: &str) -> String {
    format!("{QUERY_INSTRUCT}{text}")
}
