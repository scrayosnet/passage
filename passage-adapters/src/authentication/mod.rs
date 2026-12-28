pub mod disabled;
pub mod fixed;

use crate::{Client, Player, error::Result};
use num_bigint::BigInt;
use sha1::{Digest, Sha1};
use std::fmt::Debug;

/// The [`AuthenticationAdapter`] is used to provide custom logic for validating a connecting player
/// against an authentication authority. The default configuration intents using the HTTP adapter
/// `MojangAdapter,` which implements the official Minecraft authentication protocol.
///
/// Implementations verify that the player who sent the login request is who they claim to be.
/// The [`SessionProof`] comes from the Minecraft encryption handshake and is what the session
/// server checks the player's claim against.
///
/// A successful call returns the player's full [`Profile`]. Returning [`Err`] causes the
/// connection to be dropped with an appropriate disconnect message.
pub trait AuthenticationAdapter: Debug + Send + Sync {
    /// Whether the client has to prove itself to Mojang's session server before this adapter can
    /// verify it.
    ///
    /// This decides the `should_authenticate` flag of the encryption request, which is an
    /// instruction to the *client*: when it is set, the client posts to the session server and
    /// refuses to continue if that fails. An adapter that never asks Mojang anything must answer
    /// `false`. Defaults to `true`.
    fn requires_session(&self) -> bool {
        true
    }

    /// The server ID this adapter hashes into the session hash of the RSA handshake. The client is
    /// sent the same one, because both sides have to compute the same hash. Defaults to none.
    fn server_id(&self) -> &str {
        ""
    }

    /// Authenticates a connecting player.
    fn authenticate(
        &self,
        client: &Client,
        player: &Player,
        proof: &SessionProof<'_>,
    ) -> impl Future<Output = Result<Profile>> + Send;
}

/// The outcome of the encryption handshake, which ties a session server login of the client to this
/// connection. Its shape depends on the protocol version of the client.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SessionProof<'a> {
    /// The RSA handshake, up to 26.3. The session hash is derived from the server ID, the shared
    /// secret and the public key, see [`minecraft_hash`].
    Rsa {
        /// The decrypted shared secret the client chose.
        shared_secret: &'a [u8],
        /// The DER-encoded RSA public key of this server.
        encoded_public: &'a [u8],
    },
    /// The X25519 key exchange, from 26.4 on. Both sides already derived the session hash from the
    /// exchange, so it is handed over as is.
    KeyExchange {
        /// The `serverId` the client posted to the session server.
        server_hash: &'a str,
    },
}

impl SessionProof<'_> {
    /// The `serverId` the client posted to the session server. `server_id` only goes into the hash
    /// of the [`Rsa`](SessionProof::Rsa) handshake; the key exchange fixed its own.
    #[must_use]
    pub fn server_hash(&self, server_id: &str) -> String {
        match self {
            Self::Rsa {
                shared_secret,
                encoded_public,
            } => minecraft_hash(server_id, shared_secret, encoded_public),
            Self::KeyExchange { server_hash } => (*server_hash).to_owned(),
        }
    }
}

/// Represents a single Minecraft user profile with all current properties.
///
/// Each Minecraft account is associated with exactly one profile that reflects the visual and
/// technical state that the player is in. Some fields can be influenced by the player while other
/// fields are strictly set by the system.
///
/// The `properties` usually only include one property called `textures`, but this may change over
/// time, so it is kept as an array as that is what's specified in the JSON. The `profile_actions`
/// are empty for non-sanctioned accounts.
pub type Profile = passage_core::common::Profile;

/// Represents a single property of a Minecraft user profile.
///
/// A property defines one specific aspect of a user profile. The most prominent property is called
/// `textures` and contains information on the skin and visual appearance of the user. Each property
/// name is unique for an individual user.
///
/// All properties are cryptographic signed to verify the authenticity of the provided data. The
/// `signature` of the property is signed with Yggdrasil's private key and therefore its
/// authenticity can be verified by the Minecraft client.
pub type ProfileProperty = passage_core::common::ProfileProperty;

/// Computes the Minecraft session server hash from the server ID, shared secret, and encoded
/// public key.
///
/// The resulting string uses Minecraft's non-standard signed hex format: negative values are
/// prefixed with `-` instead of using two's complement. This value must be sent to the Mojang
/// session server to verify that the client performed the encryption handshake.
pub fn minecraft_hash(server_id: &str, shared_secret: &[u8], encoded_public: &[u8]) -> String {
    // create a new hasher instance, take the digest and convert it to Minecraft's format
    let mut hasher = Sha1::new();
    hasher.update(server_id);
    hasher.update(shared_secret);
    hasher.update(encoded_public);
    BigInt::from_signed_bytes_be(&hasher.finalize()).to_str_radix(16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_exchange_proof_is_its_own_hash() {
        let proof = SessionProof::KeyExchange {
            server_hash: "0TE8IQADBPBPAVDLKLA1GAB3RV2I4SMO70PVR0KT",
        };
        assert_eq!(
            proof.server_hash("ignored"),
            "0TE8IQADBPBPAVDLKLA1GAB3RV2I4SMO70PVR0KT"
        );
    }

    #[test]
    fn an_rsa_proof_is_hashed_with_the_server_id() {
        let proof = SessionProof::Rsa {
            shared_secret: b"verysecuresecret",
            encoded_public: b"key",
        };
        assert_eq!(
            proof.server_hash("justchunks"),
            minecraft_hash("justchunks", b"verysecuresecret", b"key"),
        );
    }

    #[test]
    fn can_hash() {
        let shared_secret = b"verysecuresecret";
        let encoded = b"verysecuresecret";
        let _ = minecraft_hash("justchunks", shared_secret, encoded);
    }
}
