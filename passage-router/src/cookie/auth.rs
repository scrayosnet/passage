use crate::cookie::{Cookie, CookieError, HASH_LEN, sign, verify};
use passage_adapters::Client;
use passage_adapters::authentication::ProfileProperty;
use passage_core::wire::{ByteString, Bytes};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use tokio_util::bytes::{BufMut, BytesMut};
use uuid::Uuid;

/// The auth cookie key.
pub const AUTH_COOKIE_KEY: &str = "passage:authentication";

/// The key in [`AuthCookie::extra`] that names the authentication scope the cookie was issued under.
pub const AUTH_COOKIE_SCOPE_KEY: &str = "authentication";

/// The [`AuthCookie`] holds the authenticated player information for the connecting client. The cookie
/// is signed using a shared secret. As such, servers the client connects to may skip any additional
/// authentication and use this instead. It also may include the transfer target for further security.
///
/// Generally, the cookie should be checked for expiry to prevent replay attacks. Use the cookie creation
/// time to check.
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthCookie {
    /// The time at which the auth cookie was created.
    pub timestamp: u64,

    /// The address of the client that (initially) connected.
    pub client_addr: SocketAddr,

    /// The (authenticated) name of the player.
    pub user_name: ByteString,

    /// The (authenticated) id of the player.
    pub user_id: Uuid,

    /// The (optional) target the client is transferred to. This will be set by passage but may be
    /// omitted by other tools.
    pub target: Option<ByteString>,

    /// The (authenticated) profile properties of the player.
    pub profile_properties: Vec<ProfileProperty>,

    /// Any additional system-specific (secured) information. This includes the OpenTelemetry tracing
    /// information.
    #[serde(default)]
    pub extra: HashMap<String, String>,
}

/// Names what an authentication vouches for, for auth cookies to be bound to.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum AuthScope {
    /// The authentication gives everyone the same answer, wherever they connect to.
    Shared(String),

    /// The service at this address decides, and is told the address, the query and the protocol
    /// version that the client connects with. An answer only counts for those, even if others lead
    /// to the same route.
    PerAddress(String),
}

impl AuthScope {
    /// The scope for this `client`. The client can read it, so it only includes a hash of addresses.
    #[must_use]
    pub fn of(&self, client: &Client) -> String {
        match self {
            Self::Shared(scope) => scope.clone(),
            Self::PerAddress(service) => {
                let (host, port) = (&client.server_address, client.server_port);
                let version = client.protocol_version.get();
                // The client sets these two itself, and they change from one connection to the next.
                let query = client.server_address_query.split('&');
                let query = query
                    .filter(|property| !matches!(property.split('=').next(), Some("_o" | "_id")));
                let query = query.collect::<Vec<_>>().join("&");
                // The client chooses the host, so the hash has to be long enough that nobody finds
                // two with the same one. A host has no `?`, which keeps it apart from the query.
                let hash = Sha256::digest(format!("{service}\n{version}\n{port}\n{host}?{query}"));
                let hash = hash.iter().take(16).map(|byte| format!("{byte:02x}"));
                format!("grpc:{}", hash.collect::<String>())
            }
        }
    }
}

impl AuthCookie {
    /// Whether this cookie may stand in for the authentication of `scope`.
    ///
    /// Passage always names the scope. A cookie without one was issued by another holder of the
    /// secret, or by a release that did not know scopes, and is trusted as before.
    #[must_use]
    pub fn vouches_for(&self, scope: &str) -> bool {
        self.extra
            .get(AUTH_COOKIE_SCOPE_KEY)
            .is_none_or(|issued| issued == scope)
    }
}

impl Cookie for AuthCookie {
    const KEY: &'static str = AUTH_COOKIE_KEY;

    fn encode(&self, secret: Option<&[u8]>) -> Result<Bytes, CookieError> {
        let Some(secret) = secret else {
            return Err(CookieError::SecretRequired);
        };

        let mut bytes = BytesMut::with_capacity(HASH_LEN + 64);
        bytes.put_bytes(0, HASH_LEN);
        serde_json::to_writer((&mut bytes).writer(), self)?;
        sign(&mut bytes, secret);
        Ok(bytes.freeze())
    }

    fn decode(secret: Option<&[u8]>, signed: &[u8]) -> Result<Option<Self>, CookieError> {
        let Some(secret) = secret else {
            return Err(CookieError::SecretRequired);
        };

        let Some(bytes) = verify(signed, secret) else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(bytes)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(host: &str, query: &str) -> String {
        AuthScope::PerAddress("http://auth:50051".to_owned()).of(&Client {
            server_address: host.into(),
            server_address_query: query.into(),
            server_port: 25_565,
            ..Default::default()
        })
    }

    #[test]
    fn the_scope_of_a_service_is_too_long_to_find_two_hostnames_with_the_same_one() {
        // With 8 bytes, it took two minutes to find one hostname of each kind.
        let player = scope("k3zos6yoovmfb.plays.example.net", "");
        let staff = scope("v6nnwdugxkwum.staff.example.net", "");
        assert_ne!(player, staff);
        assert_eq!(player.len(), "grpc:".len() + 2 * 16);
    }

    #[test]
    fn the_scope_of_a_service_covers_the_protocol_version() {
        let scope = |version| {
            AuthScope::PerAddress("http://auth:50051".to_owned()).of(&Client {
                protocol_version: version,
                ..Default::default()
            })
        };
        assert_ne!(
            scope(passage_core::versions::V26_3),
            scope(passage_core::versions::V26_4),
        );
    }

    #[test]
    fn the_scope_of_a_service_covers_the_query_but_not_what_the_client_adds() {
        let host = "mc.example.net";
        let plain = scope(host, "");
        assert_eq!(scope(host, "_o=mc.example.net:25565&_id=1"), plain);
        assert_ne!(scope(host, "area=staff"), plain);
        assert_eq!(
            scope(host, "_o=mc.example.net:25565&area=staff&_id=2"),
            scope(host, "area=staff"),
        );
        assert_ne!(scope(host, "_other=1"), plain);
    }
}
