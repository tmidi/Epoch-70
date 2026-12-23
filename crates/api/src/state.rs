//! What every handler can reach.

use patchfleet_db::Db;

/// Without `Debug`: the session key must not reach a log.
#[derive(Clone)]
pub struct AppState {
    pub(crate) db: Db,
    pub(crate) session_key: [u8; 32],
}

impl AppState {
    pub fn new(db: Db, session_key: [u8; 32]) -> Self {
        AppState { db, session_key }
    }
}
