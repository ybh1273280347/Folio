use super::DocumentBuffer;
use std::io;

#[derive(Debug)]
pub(in crate::workspace) enum SaveOpenBuffersError {
    Blocked(String),
    Conflict(String),
    Failed { path: String, error: io::Error },
}

pub(super) enum Policy {
    /// Headless builds reject known conflicts and deletions before writing anything.
    Preflight,
    /// The UI saves in document order, stopping at the first unsuccessful save.
    InOrder,
}

pub(super) struct SaveBatch(Vec<String>);

pub(super) fn prepare<'a>(
    buffers: impl IntoIterator<Item = (&'a str, &'a DocumentBuffer)>,
    policy: Policy,
) -> Result<SaveBatch, SaveOpenBuffersError> {
    let mut paths = Vec::new();
    for (path, buffer) in buffers {
        let conflicted = buffer.conflict().is_some();
        if matches!(policy, Policy::Preflight) && (conflicted || buffer.is_deleted()) {
            return Err(SaveOpenBuffersError::Blocked(path.to_owned()));
        }
        if buffer.is_dirty() || conflicted {
            paths.push(path.to_owned());
        }
    }
    Ok(SaveBatch(paths))
}

impl SaveBatch {
    pub(super) fn save_with(
        self,
        mut save: impl FnMut(&str) -> io::Result<bool>,
    ) -> Result<(), SaveOpenBuffersError> {
        for path in self.0 {
            match save(&path) {
                Ok(true) => {}
                Ok(false) => return Err(SaveOpenBuffersError::Conflict(path)),
                Err(error) => return Err(SaveOpenBuffersError::Failed { path, error }),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod behavior_tests;
