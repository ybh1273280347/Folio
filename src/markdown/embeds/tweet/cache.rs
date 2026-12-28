use super::TweetData;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn cache_root() -> Option<PathBuf> {
    let dir = crate::storage::data_directory()
        .ok()?
        .join("cache")
        .join("tweets");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn hash_key(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    hasher
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn load_cached_tweet(url: &str) -> Option<TweetData> {
    let path = cache_root()?.join(format!("{}.json", hash_key(url)));
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn save_cached_tweet(url: &str, data: &TweetData) {
    let Some(root) = cache_root() else {
        return;
    };
    let path = root.join(format!("{}.json", hash_key(url)));
    if let Ok(json) = serde_json::to_vec(data) {
        let _ = std::fs::write(path, json);
    }
}

pub(super) fn existing_cached_image(url: &str) -> Option<PathBuf> {
    let root = cache_root()?;
    let prefix = format!("{}-img.", hash_key(url));
    for ext in ["png", "jpg", "webp", "gif"] {
        let candidate = root.join(format!("{prefix}{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

pub(super) fn save_cached_image(image_url: &str, bytes: &[u8]) -> Option<PathBuf> {
    let ext = detect_image_ext(bytes)?;
    let root = cache_root()?;
    let path = root.join(format!("{}-img.{ext}", hash_key(image_url)));
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}
