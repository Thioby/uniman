use crate::session::Session;
use serde_json::Value;
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Default)]
pub struct RelayCache(Mutex<Option<(Session, Value)>>);

impl RelayCache {
    pub fn recall(&self, session: &Session) -> Option<Value> {
        self.lock().as_ref().filter(|(owner, _)| owner == session).map(|(_, relays)| relays.clone())
    }

    pub fn remember(&self, session: &Session, relays: Value) {
        *self.lock() = Some((session.clone(), relays));
    }

    fn lock(&self) -> MutexGuard<'_, Option<(Session, Value)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
