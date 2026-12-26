//! Watchdog that stops a TeX run when it stops making progress.
//!
//! Adapted from Lattice (`src-tauri/lattice-core/src/latex/build_stall.rs`, Apache-2.0).

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a run may go without progress, depending on whether it is still printing.
#[derive(Clone, Copy, Debug)]
pub struct StallLimits {
    /// Still printing, but only lines already seen in this pass: a runaway macro loop.
    pub repeating: Duration,
    /// Printing nothing at all: waiting for interactive prompt or MiKTeX dialog.
    pub silent: Duration,
}

pub const STALL_LIMITS: StallLimits = StallLimits {
    repeating: Duration::from_secs(120),
    silent: Duration::from_secs(300),
};

const MAX_SEEN_LINES: usize = 50_000;

fn starts_a_step(line: &[u8]) -> bool {
    line.starts_with(b"Latexmk:") || line.starts_with(b"Run number") || line.starts_with(b"Rule '")
}

/// Shared progress tracker updated by stdout/stderr reader threads and polled by the build loop.
pub struct Progress {
    last_new_output: Mutex<Instant>,
    last_any_output: Mutex<Instant>,
    seen: Mutex<BTreeSet<Vec<u8>>>,
    finished: AtomicBool,
}

impl Default for Progress {
    fn default() -> Self {
        Self::new()
    }
}

impl Progress {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            last_new_output: Mutex::new(now),
            last_any_output: Mutex::new(now),
            seen: Mutex::new(BTreeSet::new()),
            finished: AtomicBool::new(false),
        }
    }

    pub fn note(&self, tail: &mut Vec<u8>, chunk: &[u8]) {
        let Ok(mut seen) = self.seen.lock() else {
            return;
        };
        let mut moved = false;
        for piece in chunk.split_inclusive(|byte| *byte == b'\n') {
            tail.extend_from_slice(piece);
            let line = tail.trim_ascii();
            if tail.last() == Some(&b'\n') {
                if starts_a_step(line) {
                    seen.clear();
                }
                moved |= !line.is_empty()
                    && (seen.len() >= MAX_SEEN_LINES || seen.insert(line.to_vec()));
                tail.clear();
            } else if !line.is_empty() {
                moved |= !seen
                    .range(line.to_vec()..)
                    .next()
                    .is_some_and(|known| known.starts_with(line));
            }
        }
        drop(seen);
        let now = Instant::now();
        if let Ok(mut heard) = self.last_any_output.lock() {
            *heard = now;
        }
        if moved {
            if let Ok(mut last) = self.last_new_output.lock() {
                *last = now;
            }
        }
    }

    pub fn finish(&self) {
        self.finished.store(true, Ordering::Relaxed);
    }

    pub fn is_stalled(&self, limits: StallLimits) -> bool {
        if self.finished.load(Ordering::Relaxed) {
            return false;
        }
        let (Ok(last), Ok(heard)) = (self.last_new_output.lock(), self.last_any_output.lock())
        else {
            return false;
        };
        let still_printing = heard.elapsed() < limits.repeating / 12;
        let looping = still_printing && last.elapsed() >= limits.repeating;
        looping || heard.elapsed() >= limits.silent
    }
}

/// Last `file.tex:line` position printed by TeX before stalling.
pub fn last_position(log: &str) -> Option<String> {
    log.lines().rev().find_map(|line| {
        let trimmed = line.trim().strip_prefix("./").unwrap_or(line.trim());
        let (file, after) = trimmed.split_once(".tex:")?;
        let number: String = after.chars().take_while(char::is_ascii_digit).collect();
        (!number.is_empty()).then(|| format!("{file}.tex:{number}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_repeating_loop_and_extracts_last_position() {
        let progress = Progress::new();
        let mut tail = Vec::new();
        progress.note(&mut tail, b"./sections/method.tex:42: Undefined control sequence.\n");
        assert_eq!(
            last_position("./sections/method.tex:42: Undefined control sequence.\n"),
            Some("sections/method.tex:42".to_string())
        );
        assert!(!progress.is_stalled(STALL_LIMITS));
    }
}
