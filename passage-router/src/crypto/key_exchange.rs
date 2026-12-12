//! The login key exchange of 26.4 and later, which replaced the RSA handshake.
//!
//! The server sends an X25519 key and a salt, the client answers with its own key and an HMAC over
//! the exchange. Both sides run the same derivation: X25519 for the shared secret, HKDF-SHA256 for a
//! separate AES key per direction plus two HMAC keys -- one for the client's signature, one for the
//! `serverId` both post to the session server. The IVs are drawn from `java.util.Random`, seeded
//! with the signature, because that is what the vanilla implementation does.

use crate::crypto::Error;
use hmac::{Hmac, KeyInit, Mac};
use passage_core::codec::{Aes128Cfb8, SECRET_LEN};
use passage_core::packet::login::KEY_EXCHANGE_SIGNATURE_LEN;
use rand::TryRng;
use rand::rngs::SysRng;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

type HmacSha256 = Hmac<Sha256>;

/// The name of the server side in the derivation, which is also the server ID of the encryption
/// request. The vanilla server sends `server`.
pub const SERVER_NAME: &str = "server";

/// The DER prefix of an X.509 `SubjectPublicKeyInfo` holding an X25519 key, which is how Java
/// encodes the key on the wire. The raw 32-byte key follows it.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00,
];

/// The length of an encoded X25519 public key.
const ENCODED_KEY_LEN: usize = SPKI_PREFIX.len() + 32;

/// The fixed part of the HKDF salt, which follows the per-connection salt. Vanilla writes it as the
/// three longs `3195254534265565831`, `8302438179253405948` and `6794457759077931664`.
const FIXED_SALT: [u8; 24] = {
    let longs: [i64; 3] = [
        3_195_254_534_265_565_831,
        8_302_438_179_253_405_948,
        6_794_457_759_077_931_664,
    ];
    let mut salt = [0; 24];
    let mut i = 0;
    while i < 24 {
        salt[i] = longs[i / 8].to_be_bytes()[i % 8];
        i += 1;
    }
    salt
};

/// The separator between the fields of the signed and hashed messages.
const SEPARATOR: &[u8] = b"+";

/// The length of the HMAC prefix the `serverId` is encoded from.
const SERVER_HASH_LEN: usize = 25;

/// The server side of one key exchange: a fresh X25519 key and salt per login. The vanilla server
/// reuses its key for a while; a new one per login costs next to nothing and binds less to it.
pub struct KeyExchange {
    secret: StaticSecret,
    public: PublicKey,
    salt: i64,
}

impl std::fmt::Debug for KeyExchange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyExchange")
            .field("salt", &self.salt)
            .finish_non_exhaustive()
    }
}

impl KeyExchange {
    /// Starts a new exchange with a random key and salt.
    pub fn generate() -> Result<Self, Error> {
        let mut rng = SysRng;
        let mut secret = [0; 32];
        rng.try_fill_bytes(&mut secret)?;
        let mut salt = [0; 8];
        rng.try_fill_bytes(&mut salt)?;
        Ok(Self::from_parts(secret, i64::from_be_bytes(salt)))
    }

    /// Starts an exchange from a known key and salt.
    fn from_parts(secret: [u8; 32], salt: i64) -> Self {
        let secret = StaticSecret::from(secret);
        let public = PublicKey::from(&secret);
        Self {
            secret,
            public,
            salt,
        }
    }

    /// The salt that goes into the encryption request.
    pub fn salt(&self) -> i64 {
        self.salt
    }

    /// The public key as it goes into the encryption request.
    pub fn encoded_public(&self) -> Vec<u8> {
        encode_public(&self.public)
    }

    /// Derives the keys of the session from the client's answer, seen from the server.
    ///
    /// `client_name` is the name from the login start, `protocol` the raw protocol version of the
    /// handshake, and `authenticate` what the encryption request asked of the client. All of them go
    /// into the signature, so a client that saw anything else signs something else.
    pub fn derive(
        &self,
        client_public: &[u8],
        client_name: &str,
        protocol: i32,
        authenticate: bool,
    ) -> Result<SessionKeys, Error> {
        let client_key = decode_public(client_public).ok_or(Error::InvalidPublicKey)?;
        let shared = self.secret.diffie_hellman(&client_key);
        // A low-order key makes the secret independent of ours, which the JDK refuses as well.
        if !shared.was_contributory() {
            return Err(Error::InvalidPublicKey);
        }
        derive_keys(
            shared.as_bytes(),
            self.salt,
            &self.encoded_public(),
            client_public,
            client_name,
            protocol,
            authenticate,
        )
    }
}

/// The derivation both sides run once they agree on the shared secret, named from the server's
/// point of view.
fn derive_keys(
    shared: &[u8; 32],
    salt_value: i64,
    server_public: &[u8],
    client_public: &[u8],
    client_name: &str,
    protocol: i32,
    authenticate: bool,
) -> Result<SessionKeys, Error> {
    let connection = format!("a={SERVER_NAME};b={client_name};protocol={protocol}");
    let auth = format!("a={SERVER_NAME};b={client_name}");

    let mut salt = [0; 8 + FIXED_SALT.len()];
    salt[..8].copy_from_slice(&salt_value.to_be_bytes());
    salt[8..].copy_from_slice(&FIXED_SALT);
    let prk = hmac(&salt, &[shared])?;

    let server_to_client: [u8; SECRET_LEN] =
        expand(&prk, format!("a_to_b;{connection}").as_bytes())?;
    let client_to_server: [u8; SECRET_LEN] =
        expand(&prk, format!("b_to_a;{connection}").as_bytes())?;
    let auth_key: [u8; 32] = expand(&prk, format!("authenticate;{auth}").as_bytes())?;
    let integrity_key: [u8; 32] = expand(&prk, format!("verify;{auth}").as_bytes())?;

    let signature = hmac(
        &integrity_key,
        &[
            &protocol.to_be_bytes(),
            SEPARATOR,
            &salt_value.to_be_bytes(),
            SEPARATOR,
            &[if authenticate { 1 } else { 2 }],
            SEPARATOR,
            SERVER_NAME.as_bytes(),
            SEPARATOR,
            server_public,
            SEPARATOR,
            client_name.as_bytes(),
            SEPARATOR,
            client_public,
        ],
    )?;
    let server_hash = hmac(&auth_key, &[server_public, SEPARATOR, client_public])?;
    let server_hash = base32_hex(&server_hash[..SERVER_HASH_LEN]);

    // Vanilla draws both IVs from one `java.util.Random` seeded with the signature, server to
    // client first.
    let mut random = JavaRandom::new(java_hash_code(&signature));
    let mut server_to_client_iv = [0; SECRET_LEN];
    let mut client_to_server_iv = [0; SECRET_LEN];
    random.next_bytes(&mut server_to_client_iv);
    random.next_bytes(&mut client_to_server_iv);

    Ok(SessionKeys {
        server_to_client,
        server_to_client_iv,
        client_to_server,
        client_to_server_iv,
        signature,
        server_hash,
    })
}

/// The keys of one session, seen from the server.
pub struct SessionKeys {
    server_to_client: [u8; SECRET_LEN],
    server_to_client_iv: [u8; SECRET_LEN],
    client_to_server: [u8; SECRET_LEN],
    client_to_server_iv: [u8; SECRET_LEN],
    signature: [u8; KEY_EXCHANGE_SIGNATURE_LEN],
    server_hash: String,
}

impl std::fmt::Debug for SessionKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionKeys")
            .field("server_hash", &self.server_hash)
            .finish_non_exhaustive()
    }
}

/// The client side of one key exchange, for tests that play the client.
#[cfg(test)]
pub(crate) struct ClientExchange {
    /// The client's key, as it goes into the encryption response.
    pub public_key: Vec<u8>,
    /// The client's signature, as it goes into the encryption response.
    pub signature: [u8; KEY_EXCHANGE_SIGNATURE_LEN],
    /// The `serverId` the client would post to the session server.
    pub server_hash: String,
    /// The cipher of the client side, which writes what the server reads.
    pub cipher: Aes128Cfb8,
}

#[cfg(test)]
impl ClientExchange {
    /// Answers an encryption request the way a 26.4 client does.
    pub(crate) fn answer(
        server_public: &[u8],
        salt: i64,
        client_name: &str,
        protocol: i32,
        authenticate: bool,
    ) -> Self {
        let mut secret = [0; 32];
        SysRng.try_fill_bytes(&mut secret).expect("randomness");
        let secret = StaticSecret::from(secret);
        let public_key = encode_public(&PublicKey::from(&secret));
        let server_key = decode_public(server_public).expect("an X25519 key");
        let shared = secret.diffie_hellman(&server_key);
        let keys = derive_keys(
            shared.as_bytes(),
            salt,
            server_public,
            &public_key,
            client_name,
            protocol,
            authenticate,
        )
        .expect("derives");
        Self {
            public_key,
            signature: keys.signature,
            server_hash: keys.server_hash.clone(),
            cipher: Aes128Cfb8::with_keys(
                &keys.client_to_server,
                &keys.client_to_server_iv,
                &keys.server_to_client,
                &keys.server_to_client_iv,
            ),
        }
    }
}

impl SessionKeys {
    /// Whether the client's signature is the one these keys expect, compared in constant time.
    pub fn verify(&self, signature: &[u8]) -> bool {
        signature.len() == self.signature.len()
            && signature
                .iter()
                .zip(self.signature)
                .fold(0, |diff, (a, b)| diff | (a ^ b))
                == 0
    }

    /// The `serverId` the client posted to the session server.
    pub fn server_hash(&self) -> &str {
        &self.server_hash
    }

    /// The cipher of the server side: it writes with the server-to-client pair and reads with the
    /// client-to-server one.
    pub fn cipher(&self) -> Aes128Cfb8 {
        Aes128Cfb8::with_keys(
            &self.server_to_client,
            &self.server_to_client_iv,
            &self.client_to_server,
            &self.client_to_server_iv,
        )
    }
}

/// Encodes an X25519 key the way Java does: as an X.509 `SubjectPublicKeyInfo`.
fn encode_public(key: &PublicKey) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(ENCODED_KEY_LEN);
    encoded.extend_from_slice(&SPKI_PREFIX);
    encoded.extend_from_slice(key.as_bytes());
    encoded
}

/// Decodes an X25519 key encoded by [`encode_public`]. Anything else -- another curve, another
/// encoding of the same structure -- is refused, as it would sign differently than it decodes.
fn decode_public(encoded: &[u8]) -> Option<PublicKey> {
    let raw = encoded.strip_prefix(&SPKI_PREFIX)?;
    let raw: [u8; 32] = raw.try_into().ok()?;
    Some(PublicKey::from(raw))
}

/// The HMAC-SHA256 of the concatenated `parts` under `key`.
fn hmac(key: &[u8], parts: &[&[u8]]) -> Result<[u8; 32], Error> {
    let mut mac = HmacSha256::new_from_slice(key).map_err(|_| Error::KeyDerivation)?;
    for part in parts {
        mac.update(part);
    }
    Ok(mac.finalize().into_bytes().into())
}

/// The HKDF-SHA256 expand step (RFC 5869) for an output of at most one hash length.
fn expand<const N: usize>(prk: &[u8; 32], info: &[u8]) -> Result<[u8; N], Error> {
    let block = hmac(prk, &[info, &[1]])?;
    block
        .get(..N)
        .and_then(|out| out.try_into().ok())
        .ok_or(Error::KeyDerivation)
}

/// RFC 4648 base32 with the extended hex alphabet, for input made of whole 5-byte groups.
fn base32_hex(data: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHIJKLMNOPQRSTUV";
    let mut out = String::with_capacity(data.len() * 8 / 5);
    for group in data.as_chunks::<5>().0 {
        let bits = group.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
        for shift in (0..8).rev() {
            out.push(char::from(
                ALPHABET[((bits >> (shift * 5)) & 0x1F) as usize],
            ));
        }
    }
    out
}

/// `java.util.Arrays.hashCode(byte[])`.
fn java_hash_code(data: &[u8]) -> i32 {
    data.iter().fold(1i32, |hash, &b| {
        hash.wrapping_mul(31).wrapping_add(i32::from(b as i8))
    })
}

/// The linear congruential generator of `java.util.Random`, as far as `nextBytes` needs it.
struct JavaRandom {
    seed: i64,
}

impl JavaRandom {
    const MULTIPLIER: i64 = 0x5_DEEC_E66D;
    const MASK: i64 = (1 << 48) - 1;

    fn new(seed: i32) -> Self {
        Self {
            seed: (i64::from(seed) ^ Self::MULTIPLIER) & Self::MASK,
        }
    }

    fn next_int(&mut self) -> i32 {
        self.seed = (self.seed.wrapping_mul(Self::MULTIPLIER).wrapping_add(0xB)) & Self::MASK;
        (self.seed >> 16) as i32
    }

    fn next_bytes(&mut self, bytes: &mut [u8]) {
        for chunk in bytes.chunks_mut(4) {
            let mut value = self.next_int();
            for byte in chunk {
                *byte = value as u8;
                value >>= 8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use passage_core::codec::Cipher;

    fn hex(value: &str) -> Vec<u8> {
        (0..value.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&value[i..i + 2], 16).expect("hex"))
            .collect()
    }

    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A known answer from the vanilla client and server of 26.4-pre-2, as published with Velocity's
    /// implementation of the same exchange.
    struct Vector {
        client_name: &'static str,
        protocol: i32,
        salt: i64,
        authenticate: bool,
        server_private: &'static str,
        server_public: &'static str,
        client_public: &'static str,
        signature: &'static str,
        server_hash: &'static str,
        server_to_client: &'static str,
        client_to_server: &'static str,
        server_to_client_iv: &'static str,
        client_to_server_iv: &'static str,
        server_to_client_ciphertext: &'static str,
        client_to_server_ciphertext: &'static str,
    }

    const PLAINTEXT: &[u8] = b"Velocity 26.4 known answer";

    const AUTHENTICATED: Vector = Vector {
        client_name: "Notch",
        protocol: 1_073_742_174,
        salt: 81_985_529_216_486_895,
        authenticate: true,
        server_private: "5478c5613ba5000d00189e7f8daaf69f92294f8cd2cbf552f618108edc7958db",
        server_public: "302a300506032b656e0321009ae55a19e16e7cca1090d28a0a0bfdf3f6520baa21396b47f6c5d674a5223700",
        client_public: "302a300506032b656e0321000c3663bd4d628c6631ddced483ebb76e191ef4fde62c542d8b2c188f2879296b",
        signature: "3eefb2ea1d95bb3bd207aa58f9a88b945f48be3e53e495c48c8efac18d9d6360",
        server_hash: "0TE8IQADBPBPAVDLKLA1GAB3RV2I4SMO70PVR0KT",
        server_to_client: "3c66b44c0119a5559cc5b953c65f4a3e",
        client_to_server: "2c2b3e679fc77fe1b5a8e5d2664357be",
        server_to_client_iv: "5a1715088275f81730b426785b2fdfd3",
        client_to_server_iv: "ac4217eb7a356e779a4f3003b45f6c56",
        server_to_client_ciphertext: "81fb4e4676a3b50bfbb87fd71a057e43e332065b238d2b3db420",
        client_to_server_ciphertext: "56c76158ed4885db198b9fc2700773d6ebe4367bf88337e22ece",
    };

    const UNAUTHENTICATED: Vector = Vector {
        client_name: "jeb_",
        protocol: 778,
        salt: -6_066_532_066_870_390_270,
        authenticate: false,
        server_private: "86a5435e64e5147b0b69c2196f8487bf38c712565899d24b422805e7a265a617",
        server_public: "302a300506032b656e032100613def833aa695f6230f4af2aff7b04a2808d9dbfe72f7abd5a62e1bbc9cae1e",
        client_public: "302a300506032b656e032100c7e04f4d9e5fc4a8be68ef5cc5fd3284d2b2979fd65eee51c662750daff4912a",
        signature: "4687badc15ec05eba3e9d58bf374f9f58a81d2b33104ccf96c64eb0fe7693c95",
        server_hash: "7CVI49CH73VC35CK9GSSPT1SKODQMFNMIPUDHB2R",
        server_to_client: "bfc18072ffc000dfc11d396e152eb3ff",
        client_to_server: "cb01a8fcd46a15435ecab7f39b4dcee5",
        server_to_client_iv: "d9c89dcf53074fdc8ca632eeb89e73f1",
        client_to_server_iv: "33795b90bd6bc2b1798aa680a0d814a8",
        server_to_client_ciphertext: "2910000c58f24830980113b3d63bee8cdfde90fd0ecfb30dfc6d",
        client_to_server_ciphertext: "fe87bd0aa8e81ab37a6e79d10d98de94604db18c6321e6d03fc6",
    };

    fn assert_matches_vanilla(v: &Vector) {
        let secret: [u8; 32] = hex(v.server_private).try_into().expect("32 bytes");
        let exchange = KeyExchange::from_parts(secret, v.salt);
        assert_eq!(to_hex(&exchange.encoded_public()), v.server_public);

        let keys = exchange
            .derive(
                &hex(v.client_public),
                v.client_name,
                v.protocol,
                v.authenticate,
            )
            .expect("derives");
        assert_eq!(to_hex(&keys.signature), v.signature, "signature");
        assert_eq!(keys.server_hash(), v.server_hash, "server hash");
        assert_eq!(to_hex(&keys.server_to_client), v.server_to_client);
        assert_eq!(to_hex(&keys.client_to_server), v.client_to_server);
        assert_eq!(to_hex(&keys.server_to_client_iv), v.server_to_client_iv);
        assert_eq!(to_hex(&keys.client_to_server_iv), v.client_to_server_iv);
        assert!(keys.verify(&hex(v.signature)));

        // Our cipher against the bytes vanilla put on the wire, in both directions.
        let mut cipher = keys.cipher();
        let mut outbound = PLAINTEXT.to_vec();
        cipher.encrypt(&mut outbound);
        assert_eq!(to_hex(&outbound), v.server_to_client_ciphertext);
        let mut inbound = hex(v.client_to_server_ciphertext);
        cipher.decrypt(&mut inbound);
        assert_eq!(inbound, PLAINTEXT);
    }

    #[test]
    fn matches_vanilla_authenticated() {
        assert_matches_vanilla(&AUTHENTICATED);
    }

    #[test]
    fn matches_vanilla_unauthenticated() {
        assert_matches_vanilla(&UNAUTHENTICATED);
    }

    #[test]
    fn a_wrong_signature_is_refused() {
        let v = &AUTHENTICATED;
        let secret: [u8; 32] = hex(v.server_private).try_into().expect("32 bytes");
        let keys = KeyExchange::from_parts(secret, v.salt)
            .derive(
                &hex(v.client_public),
                v.client_name,
                v.protocol,
                v.authenticate,
            )
            .expect("derives");
        let mut signature = hex(v.signature);
        signature[0] ^= 1;
        assert!(!keys.verify(&signature));
        assert!(!keys.verify(&signature[..31]));
    }

    #[test]
    fn what_the_signature_covers_changes_it() {
        // The signature binds the version and whether the client was told to authenticate, but the
        // server hash only the two keys.
        let v = &AUTHENTICATED;
        let secret: [u8; 32] = hex(v.server_private).try_into().expect("32 bytes");
        let exchange = KeyExchange::from_parts(secret, v.salt);
        let base = exchange
            .derive(&hex(v.client_public), v.client_name, v.protocol, true)
            .expect("derives");
        let no_auth = exchange
            .derive(&hex(v.client_public), v.client_name, v.protocol, false)
            .expect("derives");
        let other_protocol = exchange
            .derive(&hex(v.client_public), v.client_name, v.protocol + 1, true)
            .expect("derives");
        assert_ne!(base.signature, no_auth.signature);
        assert_eq!(base.server_to_client, no_auth.server_to_client);
        assert_ne!(base.signature, other_protocol.signature);
        assert_ne!(base.server_to_client, other_protocol.server_to_client);
        assert_eq!(base.server_hash, other_protocol.server_hash);
    }

    #[test]
    fn a_key_that_is_not_x25519_is_refused() {
        let exchange = KeyExchange::generate().expect("randomness");
        // Too short, another curve's OID (X448), and a low-order point.
        assert!(exchange.derive(&[1, 2, 3], "Notch", 778, true).is_err());
        let mut x448 = hex(AUTHENTICATED.client_public);
        x448[8] = 0x6f;
        assert!(exchange.derive(&x448, "Notch", 778, true).is_err());
        let mut zero = SPKI_PREFIX.to_vec();
        zero.extend_from_slice(&[0; 32]);
        assert!(exchange.derive(&zero, "Notch", 778, true).is_err());
    }

    #[test]
    fn every_exchange_has_its_own_key_and_salt() {
        let a = KeyExchange::generate().expect("randomness");
        let b = KeyExchange::generate().expect("randomness");
        assert_ne!(a.encoded_public(), b.encoded_public());
        assert_ne!(a.salt(), b.salt());
        assert_eq!(a.encoded_public().len(), ENCODED_KEY_LEN);
    }

    #[test]
    fn base32_hex_follows_rfc_4648() {
        assert_eq!(base32_hex(b""), "");
        assert_eq!(base32_hex(b"fooba"), "CPNMUOJ1");
        assert_eq!(base32_hex(&[0; 10]), "0000000000000000");
        assert_eq!(base32_hex(&[0xFF; 5]), "VVVVVVVV");
    }

    #[test]
    fn java_random_matches_the_jdk() {
        // `new Random(42).nextInt()` is -1170105035 on every JDK.
        assert_eq!(JavaRandom::new(42).next_int(), -1_170_105_035);
        // `Arrays.hashCode(new byte[]{1, -1})` is (31 + 1) * 31 - 1.
        assert_eq!(java_hash_code(&[1, 0xFF]), 991);
    }
}
