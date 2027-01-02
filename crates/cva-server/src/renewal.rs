//! How long a connection that follows a project lasts, on a server where users sign in.
//!
//! The proxy only looks at who somebody is when a connection opens, and a connection can stay open
//! for days. So it has to be renewed: by an ordinary request that names it, which only arrives if
//! the proxy still has a session for its user. A connection that is not renewed in time ends, and
//! so does one whose session is over, or whose user may no longer use the server.

use {
    crate::{error::ApiError, ids::random_uuid},
    cva_protocol::{ServerMessage, UserInfo},
    std::{
        collections::HashMap,
        sync::{Arc, Mutex, MutexGuard, PoisonError},
        time::{Duration, SystemTime},
    },
    tokio::{
        select,
        sync::watch,
        time::{Instant, sleep_until},
    },
    uuid::Uuid,
};

/// How often a viewer is asked to renew its connection.
pub(crate) const RENEW_EVERY: Duration = Duration::from_secs(5 * 60);

/// How long a connection lasts without being renewed. A request or two can get lost.
const RENEW_WITHIN: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
struct State {
    /// When the connection ends unless it is renewed before.
    renew_by: Instant,

    /// When its user has to sign in again, whatever is renewed. `None` if that is later than a
    /// time can say, as whoever runs the server can set any limit.
    session_ends: Option<Instant>,

    /// What to tell the viewer before the connection is closed, if it has to end for another
    /// reason than these times.
    ended: Option<ServerMessage>,
}

impl State {
    fn new(user: &UserInfo) -> Self {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let left = Duration::from_secs(user.session_ends).saturating_sub(now);
        let now = Instant::now();
        Self { renew_by: now + RENEW_WITHIN, session_ends: now.checked_add(left), ended: None }
    }
}

struct Entry {
    /// The [ID](UserInfo::id) of the user that the connection belongs to until it closes.
    user: String,
    state: watch::Sender<State>,
}

/// The connections that have to be renewed, by what their viewers know them by.
#[derive(Clone, Default)]
pub(crate) struct Renewals(Arc<Mutex<HashMap<String, Entry>>>);

/// One such connection, for as long as this is kept.
pub(crate) struct Life {
    id: String,
    state: watch::Receiver<State>,
    renewals: Renewals,
}

impl Renewals {
    fn entries(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        // Nothing can panic halfway through a change.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A connection of this user begins.
    pub(crate) fn open(&self, user: &UserInfo) -> Result<Life, ApiError> {
        // Whoever knows this can keep the connection open, so nobody should guess it.
        let id = Uuid::from_bytes(random_uuid()?.0).to_string();
        let (sender, state) = watch::channel(State::new(user));
        self.entries().insert(id.clone(), Entry { user: user.id.clone(), state: sender });
        Ok(Life { id, state, renewals: self.clone() })
    }

    /// The user of a request asks to keep the connection `id` open. That only counts for their
    /// own. `false` if there is no such connection of theirs.
    pub(crate) fn renew(&self, id: &str, user: &UserInfo) -> bool {
        let entries = self.entries();
        let Some(entry) = entries.get(id).filter(|entry| entry.user == user.id) else {
            return false;
        };
        let renewed = State::new(user);
        entry.state.send_modify(|state| {
            state.renew_by = renewed.renew_by;
            // The proxy may have a newer token for them by now.
            state.session_ends = renewed.session_ends;
        });
        true
    }

    /// Ends all connections of a user, who may no longer use the server. Nothing else does
    /// without sign-in.
    #[cfg(feature = "sign-in")]
    pub(crate) fn end_all_of(&self, user: &str) {
        let error = "you may no longer use this server".to_owned();
        let message = ServerMessage::NoLongerAllowed { error };
        for entry in self.entries().values().filter(|entry| entry.user == user) {
            entry.state.send_modify(|state| state.ended = Some(message.clone()));
        }
    }
}

impl Life {
    /// What the viewer renews the connection by.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Waits until the connection has to end, and gives what to tell the viewer before it is
    /// closed.
    pub(crate) async fn ended(&mut self) -> ServerMessage {
        loop {
            let state = self.state.borrow_and_update().clone();
            if let Some(message) = state.ended {
                return message;
            }
            // Its session is over, or nobody showed in time that there still is one.
            let end = state.session_ends.map_or(state.renew_by, |ends| ends.min(state.renew_by));
            select! {
                () = sleep_until(end) => {
                    return ServerMessage::SignInAgain;
                }
                changed = self.state.changed() => {
                    // Nothing can renew it any more.
                    if changed.is_err() {
                        return ServerMessage::SignInAgain;
                    }
                }
            }
        }
    }
}

impl Drop for Life {
    fn drop(&mut self) {
        self.renewals.entries().remove(&self.id);
    }
}
