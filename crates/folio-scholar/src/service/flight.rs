use std::{
    collections::HashMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
pub(super) enum FlightError {
    Cancelled,
    Failed(String),
}

impl From<String> for FlightError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

#[derive(Default)]
struct Slot<T> {
    result: Mutex<Option<Result<T, FlightError>>>,
    ready: Condvar,
}

pub(super) struct Singleflight<T> {
    active: Mutex<HashMap<String, Arc<Slot<T>>>>,
}

impl<T: Clone + Default> Singleflight<T> {
    pub(super) fn new() -> Self {
        Self {
            active: Mutex::default(),
        }
    }

    pub(super) fn execute(
        &self,
        key: &str,
        cancel: Option<&AtomicBool>,
        work: impl FnOnce() -> Result<T, FlightError>,
    ) -> Result<T, String> {
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Ok(T::default());
            }
            let mut active = self.active.lock().unwrap();
            if let Some(slot) = active.get(key).cloned() {
                drop(active);
                let result = slot
                    .ready
                    .wait_while(slot.result.lock().unwrap(), |r| r.is_none())
                    .unwrap();
                match result.as_ref().unwrap() {
                    // Only the leader was cancelled. A live waiter can take over.
                    Err(FlightError::Cancelled) => continue,
                    Err(FlightError::Failed(err)) => return Err(err.clone()),
                    Ok(value) => return Ok(value.clone()),
                }
            }
            let slot = Arc::new(Slot::default());
            active.insert(key.to_owned(), slot.clone());
            drop(active);
            let outcome = work();
            self.active.lock().unwrap().remove(key);
            *slot.result.lock().unwrap() = Some(outcome.clone());
            slot.ready.notify_all();
            return match outcome {
                Err(FlightError::Cancelled) => Ok(T::default()),
                Err(FlightError::Failed(err)) => Err(err),
                Ok(value) => Ok(value),
            };
        }
    }
}
