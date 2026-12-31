//! Zstd standalone + raw-prefix delta codec, binary SHA-256 helpers, and in-memory LRU cache.
use anyhow::{Result, anyhow, ensure};
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, sync::Arc};
use zstd::zstd_safe::{CCtx, CParameter, DCtx, DParameter, ResetDirective, compress_bound};

pub(crate) const ENCODING_STANDALONE: i64 = 0;
pub(crate) const ENCODING_DELTA: i64 = 1;
pub(crate) const STANDALONE_LEVEL: i32 = 6;
pub(crate) const DELTA_LEVEL: i32 = 3;
pub(crate) const MIN_DELTA_BYTES: usize = 512;
pub(crate) const MAX_CHAIN_DEPTH_HARD: i64 = 64;
const LDM_THRESHOLD_BYTES: usize = 128 * 1024;
const MAX_WINDOW_LOG: u32 = 24; // 16 MiB, covers 4 MiB base + 4 MiB target comfortably
const CACHE_MAX_ENTRIES: usize = 96;
const CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;

/// Adaptive delta chain depth: deep chains for typical notes (30x-100x compression),
/// shallower chains for multi-MiB canvases to keep cold read latency <10 ms.
#[inline]
pub(crate) fn max_chain_depth_for_size(raw_size: usize) -> i64 {
    if raw_size <= 256 * 1024 {
        64
    } else if raw_size <= 1024 * 1024 {
        32
    } else {
        16
    }
}

pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn hash32_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hash32_to_hex(&sha256_bytes(bytes))
}

pub(crate) fn hex_to_hash32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

#[inline]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Convert a lowercase hex prefix (1..=64 chars) into a B-tree BLOB range `[low, high)`
/// for `WHERE hash >= ?1 AND hash < ?2` (or `hash >= ?1` when `high` is `None`).
pub(crate) fn hex_prefix_blob_range(prefix: &str) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    if prefix.is_empty() || prefix.len() > 64 {
        return None;
    }
    let bytes = prefix.as_bytes();
    let full_bytes = bytes.len() / 2;
    let odd = bytes.len() % 2 == 1;
    let mut low = Vec::with_capacity(full_bytes + usize::from(odd));
    for i in 0..full_bytes {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        low.push((hi << 4) | lo);
    }
    if odd {
        let hi = hex_nibble(bytes[full_bytes * 2])?;
        low.push(hi << 4);
        let mut high = low.clone();
        if let Some(last) = high.last_mut() {
            if *last < 0xf0 {
                *last += 0x10;
                return Some((low, Some(high)));
            }
            // Carry across preceding bytes.
            high.pop();
            if increment_be(&mut high) {
                return Some((low, Some(high)));
            }
            return Some((low, None));
        }
    }
    let mut high = low.clone();
    if increment_be(&mut high) {
        Some((low, Some(high)))
    } else {
        Some((low, None))
    }
}

fn increment_be(bytes: &mut [u8]) -> bool {
    for b in bytes.iter_mut().rev() {
        if *b < 0xff {
            *b += 1;
            return true;
        }
        *b = 0;
    }
    false
}

/// Reusable Zstd compressor/decompressor contexts held per `History` connection.
pub(crate) struct Codec {
    cctx: CCtx<'static>,
    dctx: DCtx<'static>,
}

impl Codec {
    pub(crate) fn new() -> Self {
        Self {
            cctx: CCtx::create(),
            dctx: DCtx::create(),
        }
    }

    pub(crate) fn compress_standalone(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        self.cctx
            .reset(ResetDirective::SessionAndParameters)
            .map_err(|code| anyhow!("zstd reset failed: {code}"))?;
        self.cctx
            .set_parameter(CParameter::CompressionLevel(STANDALONE_LEVEL))
            .map_err(|code| anyhow!("zstd level failed: {code}"))?;
        self.cctx
            .set_parameter(CParameter::ChecksumFlag(true))
            .map_err(|code| anyhow!("zstd checksum failed: {code}"))?;
        if bytes.len() > LDM_THRESHOLD_BYTES {
            let wlog = (bytes.len().next_power_of_two().trailing_zeros()).clamp(18, MAX_WINDOW_LOG);
            let _ = self.cctx.set_parameter(CParameter::EnableLongDistanceMatching(true));
            let _ = self.cctx.set_parameter(CParameter::WindowLog(wlog));
        } else {
            let _ = self.cctx.set_parameter(CParameter::EnableLongDistanceMatching(false));
            let _ = self.cctx.set_parameter(CParameter::WindowLog(0));
        }
        let mut out = vec![0u8; compress_bound(bytes.len())];
        let written = self
            .cctx
            .compress2(&mut out, bytes)
            .map_err(|code| anyhow!("zstd compress failed: {code}"))?;
        out.truncate(written);
        Ok(out)
    }

    pub(crate) fn compress_delta(&mut self, base: &[u8], target: &[u8]) -> Result<Vec<u8>> {
        self.cctx
            .reset(ResetDirective::SessionAndParameters)
            .map_err(|code| anyhow!("zstd reset failed: {code}"))?;
        self.cctx
            .set_parameter(CParameter::CompressionLevel(DELTA_LEVEL))
            .map_err(|code| anyhow!("zstd level failed: {code}"))?;
        self.cctx
            .set_parameter(CParameter::ChecksumFlag(true))
            .map_err(|code| anyhow!("zstd checksum failed: {code}"))?;
        let combined = base.len().saturating_add(target.len());
        if combined > LDM_THRESHOLD_BYTES {
            let wlog = (combined.next_power_of_two().trailing_zeros()).clamp(18, MAX_WINDOW_LOG);
            let _ = self.cctx.set_parameter(CParameter::EnableLongDistanceMatching(true));
            let _ = self.cctx.set_parameter(CParameter::WindowLog(wlog));
        } else {
            let _ = self.cctx.set_parameter(CParameter::EnableLongDistanceMatching(false));
            let _ = self.cctx.set_parameter(CParameter::WindowLog(0));
        }
        self.cctx
            .load_dictionary(base)
            .map_err(|code| anyhow!("zstd load_dictionary failed: {code}"))?;
        let mut out = vec![0u8; compress_bound(target.len())];
        let written = self
            .cctx
            .compress2(&mut out, target)
            .map_err(|code| anyhow!("zstd delta compress failed: {code}"))?;
        out.truncate(written);
        Ok(out)
    }

    pub(crate) fn decompress_standalone(&mut self, data: &[u8], raw_size: usize) -> Result<Vec<u8>> {
        self.dctx
            .reset(ResetDirective::SessionAndParameters)
            .map_err(|code| anyhow!("zstd dctx reset failed: {code}"))?;
        let _ = self.dctx.set_parameter(DParameter::WindowLogMax(MAX_WINDOW_LOG));
        let mut out = vec![0u8; raw_size];
        let written = self
            .dctx
            .decompress(&mut out, data)
            .map_err(|code| anyhow!("zstd decompress failed: {code}"))?;
        ensure!(written == raw_size, "历史版本解压大小不匹配");
        Ok(out)
    }

    pub(crate) fn decompress_delta(
        &mut self,
        base: &[u8],
        data: &[u8],
        raw_size: usize,
    ) -> Result<Vec<u8>> {
        self.dctx
            .reset(ResetDirective::SessionAndParameters)
            .map_err(|code| anyhow!("zstd dctx reset failed: {code}"))?;
        let _ = self.dctx.set_parameter(DParameter::WindowLogMax(MAX_WINDOW_LOG));
        let mut out = vec![0u8; raw_size];
        let written = self
            .dctx
            .decompress_using_dict(&mut out, data, base)
            .map_err(|code| anyhow!("zstd delta decompress failed: {code}"))?;
        ensure!(written == raw_size, "历史版本增量解压大小不匹配");
        Ok(out)
    }
}

/// Content-addressed LRU cache for decoded blobs, keyed by immutable 32-byte SHA-256 hash.
/// Accelerates delta-base reconstruction and repeated reads/searches without stale-data risk.
pub(crate) struct ContentCache {
    entries: VecDeque<([u8; 32], Arc<[u8]>)>,
    total_bytes: usize,
}

impl ContentCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(CACHE_MAX_ENTRIES),
            total_bytes: 0,
        }
    }

    pub(crate) fn get(&mut self, hash: &[u8; 32]) -> Option<Arc<[u8]>> {
        let pos = self.entries.iter().position(|(h, _)| h == hash)?;
        let item = self.entries.remove(pos)?;
        let data = item.1.clone();
        self.entries.push_front(item);
        Some(data)
    }

    pub(crate) fn insert(&mut self, hash: [u8; 32], bytes: Arc<[u8]>) {
        if bytes.len() > CACHE_MAX_BYTES / 2 {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|(h, _)| *h == hash) {
            if let Some((_, old)) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.len());
            }
        }
        while self.entries.len() >= CACHE_MAX_ENTRIES
            || self.total_bytes.saturating_add(bytes.len()) > CACHE_MAX_BYTES
        {
            let Some((_, evicted)) = self.entries.pop_back() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.len());
        }
        self.total_bytes += bytes.len();
        self.entries.push_front((hash, bytes));
    }
}
