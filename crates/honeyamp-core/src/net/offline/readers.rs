//! A decoder can play several seconds of packets between two reads of a saved file.
//! A service decision must also reach the copies it has already read.

use super::Grant;
use rusqlite::Connection;
use std::sync::{
    Arc, Mutex, PoisonError, Weak,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(crate) struct Readers(Mutex<Vec<Weak<Permit>>>);

pub(crate) struct Permit {
    grant: Grant,
    retired: AtomicBool,
}

impl Permit {
    pub(crate) fn retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }
}

impl Readers {
    /// Register before the final database check in open_saved. All copies decoded
    /// under the same grant share a flag, even across a gapless transition.
    pub(crate) fn watch(&self, grant: &Grant) -> Arc<Permit> {
        let mut readers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        readers.retain(|entry| entry.strong_count() != 0);
        if let Some(permit) = readers.iter().filter_map(Weak::upgrade).find(|p| {
            !p.retired()
                && p.grant.provider == grant.provider
                && p.grant.scope == grant.scope
                && p.grant.revision == grant.revision
                && p.grant.rights.expires == grant.rights.expires
        }) {
            return permit;
        }
        let permit = Arc::new(Permit { grant: grant.clone(), retired: AtomicBool::new(false) });
        readers.push(Arc::downgrade(&permit));
        permit
    }

    /// Check committed decisions on the writer's thread, outside the list lock.
    /// A late response cannot restore an older reader or cancel a newer one.
    pub(crate) fn refresh(&self, db: &Connection, provider: &str) {
        let active: Vec<_> = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|p| p.grant.provider == provider && !p.retired())
            .collect();
        for permit in active {
            if !permit.grant.current(db).unwrap_or(false) {
                permit.retired.store(true, Ordering::Release);
            }
        }
    }
}
