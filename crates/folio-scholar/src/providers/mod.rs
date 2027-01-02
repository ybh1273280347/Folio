//! Online academic metadata providers (arXiv Atom API + Semantic Scholar Graph API).

pub mod arxiv;
pub mod s2;

pub const BACKOFF_RATE_LIMIT_SECS: i64 = 5 * 60;

use std::{
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// One gate per provider across all windows. Keep the permit through the HTTP
// response so queued requests see a 429 before they can start another request.
#[derive(Default)]
struct RequestGate {
    last_start: Option<Instant>,
    blocked_until: Option<Instant>,
}

enum GateError {
    Cancelled,
    CoolingDown,
}

impl RequestGate {
    fn enter<'a>(
        gate: &'a Mutex<Self>,
        interval: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<MutexGuard<'a, Self>, GateError> {
        const SLICE: Duration = Duration::from_millis(40);
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(GateError::Cancelled);
            }
            let mut state = match gate.try_lock() {
                Ok(state) => state,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    std::thread::sleep(SLICE);
                    continue;
                }
            };
            if state
                .blocked_until
                .is_some_and(|until| until > Instant::now())
            {
                return Err(GateError::CoolingDown);
            }
            if let Some(last) = state.last_start {
                let wait = interval.saturating_sub(last.elapsed());
                if !wait.is_zero() {
                    drop(state);
                    std::thread::sleep(wait.min(SLICE));
                    continue;
                }
            }
            state.last_start = Some(Instant::now());
            return Ok(state);
        }
    }

    fn finish(permit: Option<MutexGuard<'_, Self>>, status: u16) {
        if status == 429
            && let Some(mut state) = permit
        {
            state.blocked_until = Some(Instant::now() + Duration::from_secs(BACKOFF_RATE_LIMIT_SECS as u64));
        }
    }
}

#[test]
fn rate_limit_blocks_the_next_request_without_waiting() {
    let gate = Mutex::new(RequestGate::default());
    RequestGate::finish(Some(gate.lock().unwrap()), 429);
    assert!(matches!(
        RequestGate::enter(&gate, Duration::ZERO, None),
        Err(GateError::CoolingDown)
    ));
}
