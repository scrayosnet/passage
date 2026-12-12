//! An adapter that does not answer until a test says so.
//!
//! Every built-in adapter resolves without ever yielding, so nothing a test drives through them can
//! observe a connection *while* an adapter call is outstanding -- which is exactly the window the
//! step machine has to hold shut.

use passage_adapters::authentication::{AuthenticationAdapter, Profile, SessionProof};
use passage_adapters::status::StatusAdapter;
use passage_adapters::{Client, Player, Result, ServerStatus, ServerVersion};
use passage_core::ProtocolVersion;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// A status adapter that waits for [`release`](HeldStatusAdapter::release) before it answers.
#[derive(Debug, Default)]
pub struct HeldStatusAdapter {
    /// Notified when the answer may be given.
    released: Arc<Notify>,
}

impl HeldStatusAdapter {
    /// Creates the adapter, and the handle that lets it answer.
    pub fn new() -> (Self, Release) {
        let released = Arc::new(Notify::new());
        (
            Self {
                released: Arc::clone(&released),
            },
            Release(released),
        )
    }
}

/// Lets a held adapter answer.
pub struct Release(Arc<Notify>);

impl Release {
    /// Answers every call that is waiting, and the next one to arrive.
    pub fn release(&self) {
        self.0.notify_waiters();
        self.0.notify_one();
    }
}

impl StatusAdapter for HeldStatusAdapter {
    async fn status(&self, _client: &Client) -> Result<Option<ServerStatus>> {
        self.released.notified().await;
        Ok(Some(ServerStatus {
            version: ServerVersion {
                name: "held".into(),
                protocol: ProtocolVersion::UNKNOWN,
            },
            players: None,
            description: None,
            favicon: None,
            enforces_secure_chat: None,
        }))
    }
}

/// An authentication adapter that waits for [`Release::release`] before it answers.
#[derive(Debug)]
pub struct HeldAuthenticationAdapter {
    /// Notified when the answer may be given.
    released: Arc<Notify>,

    /// The profile it answers with, once it does.
    profile: Profile,

    /// The session hash of every call, in order.
    hashes: Arc<Mutex<Vec<String>>>,

    /// The client of every call, in order.
    clients: Arc<Mutex<Vec<Client>>>,
}

impl HeldAuthenticationAdapter {
    /// Creates the adapter, and the handle that lets it answer with `profile`.
    pub fn new(profile: Profile) -> (Self, Release) {
        let released = Arc::new(Notify::new());
        (
            Self {
                released: Arc::clone(&released),
                profile,
                hashes: Arc::default(),
                clients: Arc::default(),
            },
            Release(released),
        )
    }

    /// The session hashes the adapter is asked to check, in order, for a test to read after the
    /// adapter moved into a route.
    pub fn hashes(&self) -> Arc<Mutex<Vec<String>>> {
        Arc::clone(&self.hashes)
    }

    /// The clients the adapter is asked about, in order.
    pub fn clients(&self) -> Arc<Mutex<Vec<Client>>> {
        Arc::clone(&self.clients)
    }
}

impl AuthenticationAdapter for HeldAuthenticationAdapter {
    async fn authenticate(
        &self,
        client: &Client,
        _player: &Player,
        proof: &SessionProof<'_>,
    ) -> Result<Profile> {
        if let Ok(mut hashes) = self.hashes.lock() {
            hashes.push(proof.server_hash(""));
        }
        if let Ok(mut clients) = self.clients.lock() {
            clients.push(client.clone());
        }
        self.released.notified().await;
        Ok(self.profile.clone())
    }
}
