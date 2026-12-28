//! End-to-end tests for the handlers, driven the way a Minecraft client drives them.
//!
//! The test is the client: it puts real frames on a socket, switches to the cipher when the
//! protocol says to, and reads what comes back. Nothing here reaches into the handlers, so what is
//! proven is the conversation rather than the code that produces it.

use crate::adapter::Route;
use crate::adapter::authentication::DynAuthenticationAdapter;
use crate::adapter::discovery::DynDiscoveryActionAdapter;
use crate::adapter::held::{HeldAuthenticationAdapter, HeldStatusAdapter};
use crate::adapter::localization::DynLocalizationAdapter;
use crate::adapter::status::DynStatusAdapter;
use crate::cookie::{AUTH_COOKIE_SCOPE_KEY, AuthCookie, AuthScope, Cookie, SessionCookie};
use crate::crypto;
use crate::crypto::key_exchange::ClientExchange;
use crate::router::DynRoute;
use crate::router::state::State;
use futures::{SinkExt, StreamExt};
use passage_adapters::authentication::Profile;
use passage_adapters::{
    DisabledAuthenticationAdapter, FixedAuthenticationAdapter, FixedDiscoveryAdapter,
    FixedLocalizationAdapter, FixedStatusAdapter, Target,
};
use passage_core::client::{Client, Connected};
use passage_core::codec::{Aes128Cfb8, Frame, FrameCodec};
use passage_core::common::{ChatMode, DisplayedSkinParts, MainHand, State as Intent};
use passage_core::connection::Options;
use passage_core::packet::{configuration, handshake, login, status};
use passage_core::wire::{Bytes, BytesMut, Options as WireOptions, Reader, Writer};
use passage_core::{Packet, ProtocolVersion, versions};
use regex::Regex;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::DuplexStream;
use tokio::task::JoinHandle;
use tokio_util::codec::Framed;
use uuid::Uuid;

/// The address the test client connects from.
fn peer() -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 25_565))
}

/// The host the route below matches, and what the client puts in its handshake.
const HOST: &str = "mc.justchunks.net";

/// Every protocol version Passage serves, breakpoints and the releases between them alike.
///
/// The conversations below are replayed once per entry. The in-between versions are not padding:
/// a packet whose ID table names the wrong threshold is correct at the breakpoints on either side
/// and wrong only in the middle, which is exactly the shape of bug that reaches production.
const SUPPORTED: std::ops::RangeInclusive<i32> = 766..=778;

/// One route, answered entirely from memory: no session server, no discovery service.
fn routes() -> Arc<[Arc<DynRoute>]> {
    routes_with(
        DynStatusAdapter::Fixed(FixedStatusAdapter::new(
            None,
            versions::V26_3,
            versions::V1_20_5,
            versions::V26_3,
        )),
        DynAuthenticationAdapter::Disabled(DisabledAuthenticationAdapter::new()),
    )
}

/// The same route, with the two adapters a test may want to hold open.
fn routes_with(
    status_adapter: DynStatusAdapter,
    authentication_adapter: DynAuthenticationAdapter,
) -> Arc<[Arc<DynRoute>]> {
    routes_with_messages(status_adapter, authentication_adapter, Default::default())
}

/// The same, with the messages its localization knows.
fn routes_with_messages(
    status_adapter: DynStatusAdapter,
    authentication_adapter: DynAuthenticationAdapter,
    messages: HashMap<String, HashMap<String, String>>,
) -> Arc<[Arc<DynRoute>]> {
    let target = Target {
        identifier: "backend-1".to_owned(),
        address: SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 1), 25_566)),
        priority: 0,
        meta: Default::default(),
    };
    let route = Route {
        hostname: Regex::new(HOST).expect("a pattern"),
        status: status_adapter,
        discovery: vec![DynDiscoveryActionAdapter::FixedDiscovery(
            FixedDiscoveryAdapter::new(vec![target]),
        )],
        authentication: authentication_adapter,
        authentication_scope: AuthScope::Shared("disabled".to_owned()),
        localization: DynLocalizationAdapter::Fixed(FixedLocalizationAdapter::new(
            "en_GB".to_owned(),
            messages,
            true,
        )),
    };
    Arc::from(vec![Arc::new(route)])
}

/// The same route as [`routes`], with the scope that its authentication vouches for.
fn routes_scoped(scope: AuthScope) -> Arc<[Arc<DynRoute>]> {
    let mut routes = routes();
    Arc::get_mut(&mut routes)
        .and_then(|routes| Arc::get_mut(&mut routes[0]))
        .expect("nobody else holds the route")
        .authentication_scope = scope;
    routes
}

/// The secret the auth cookie is signed with, for the transfer that presents one.
const SECRET: &[u8] = b"a-shared-secret";

/// How many seconds an auth cookie counts.
const AUTH_COOKIE_EXPIRY: u64 = 3_600;

/// Runs one connection against the router, and hands back the socket the client holds and what the
/// connection ended for.
fn serve() -> (TestClient, JoinHandle<Option<&'static str>>) {
    serve_with(None)
}

/// The same, for a router that signs auth cookies with `secret`.
fn serve_with(secret: Option<&'static [u8]>) -> (TestClient, JoinHandle<Option<&'static str>>) {
    serve_routes(routes(), secret)
}

/// The same, over a route whose adapters the test built.
fn serve_routes(
    routes: Arc<[Arc<DynRoute>]>,
    secret: Option<&'static [u8]>,
) -> (TestClient, JoinHandle<Option<&'static str>>) {
    serve_for(routes, secret, Options::default().max_lifetime)
}

/// The same, for a connection that may live no longer than `max_lifetime`.
fn serve_for(
    routes: Arc<[Arc<DynRoute>]>,
    secret: Option<&'static [u8]>,
    max_lifetime: Option<Duration>,
) -> (TestClient, JoinHandle<Option<&'static str>>) {
    let (server_io, client_io) = tokio::io::duplex(8192);
    let secret = secret.map(Bytes::from_static);
    let router = Arc::new(crate::router::router().expect("the router builds"));

    let state_routes = Arc::clone(&routes);
    let connection = Client::new(Connected::new(server_io, peer()))
        .state(move |addr: &SocketAddr| {
            State::new(
                Arc::clone(&state_routes),
                *addr,
                secret.clone(),
                AUTH_COOKIE_EXPIRY,
            )
        })
        .dispatch(router)
        .config(Options {
            initial_version: ProtocolVersion::UNKNOWN,
            max_lifetime,
            ..Options::default()
        });

    let served = tokio::spawn(async move {
        let outcome = connection.connect().await.expect("preconnected");
        outcome.error.map(|error| {
            assert!(
                error.is_peer_error(),
                "the connection failed on our side: {error}",
            );
            error.reason()
        })
    });
    (TestClient::new(client_io), served)
}

/// The client half of the conversation: frames in, frames out, and the cipher in between.
struct TestClient {
    framed: Framed<DuplexStream, FrameCodec>,
    version: ProtocolVersion,
    options: WireOptions,
}

impl TestClient {
    fn new(io: DuplexStream) -> Self {
        let options = WireOptions::default();
        Self {
            framed: Framed::new(io, FrameCodec::new(options)),
            version: versions::V26_3,
            options,
        }
    }

    /// Sends a packet, encoded for the version this client speaks.
    async fn send<P: Packet>(&mut self, packet: P) {
        let frame = Frame::of(&packet, self.version, self.options).expect("encodes");
        self.framed.send(frame).await.expect("writes");
    }

    /// Sends the handshake for `address` and the login start of the player `name`.
    async fn start_login(&mut self, address: &str, intent: Intent, name: &str, id: u128) {
        self.send(handshake::ClientIntentionPacket {
            protocol_version: self.version,
            server_address: address.into(),
            server_port: 25_565,
            next_state: intent,
        })
        .await;
        self.send(login::ClientLoginStartPacket {
            name: name.into(),
            uuid: Uuid::from_u128(id),
        })
        .await;
    }

    /// Sends a packet under an ID of the test's choosing, for the versions where the packet has
    /// none of its own: a client below 1.20.5 still sends a login start, and Passage still has to
    /// do something sensible with it.
    async fn send_as<P: Packet>(&mut self, id: i32, packet: P) {
        let mut buf = BytesMut::new();
        {
            let mut writer = Writer::new(&mut buf).with_options(self.options);
            writer.var_int(id);
            packet.encode(&mut writer, self.version).expect("encodes");
        }
        let frame = Frame {
            name: P::NAME,
            id,
            payload: buf.freeze(),
        };
        self.framed.send(frame).await.expect("writes");
    }

    /// Reads the next frame without asking which packet it is, for the versions whose IDs this
    /// crate does not claim to know.
    async fn next_raw(&mut self) -> Option<Frame> {
        self.framed
            .next()
            .await
            .map(|frame| frame.expect("the frame decodes"))
    }

    /// Reads the next packet, which must be the one asked for.
    async fn expect<P: Packet>(&mut self) -> P {
        let frame = self
            .framed
            .next()
            .await
            .expect("the connection stays open")
            .expect("the frame decodes");
        assert_eq!(
            Some(frame.id),
            P::id(self.version),
            "expected {}, got id {:#04x}",
            P::NAME,
            frame.id,
        );
        let mut reader = Reader::new(frame.payload).with_options(self.options);
        reader.var_int("packet_id").expect("the ID leads");
        P::decode(&mut reader, self.version).expect("the packet decodes")
    }

    /// Encrypts everything from here on, the way the client does once it has sent the secret.
    fn encrypt(&mut self, secret: &[u8]) {
        self.framed
            .codec_mut()
            .set_cipher(Box::new(Aes128Cfb8::new(secret).expect("a key")));
    }

    /// Answers the encryption request the way a client of this version does, and returns with the
    /// connection encrypted: the RSA handshake up to 26.3, the key exchange and the options
    /// confirmation from 26.4 on.
    async fn answer_encryption(
        &mut self,
        request: &login::ServerEncryptionRequestPacket,
        name: &str,
    ) {
        if !self.version.at_least(versions::V26_4) {
            let public = crypto::KEY_PAIR.1.clone();
            let secret = b"0123456789abcdef";
            self.send(login::ClientEncryptionResponsePacket::Rsa {
                shared_secret: crypto::encrypt(&public, secret).expect("encrypts").into(),
                verify_token: crypto::encrypt(&public, &request.verify_token)
                    .expect("encrypts")
                    .into(),
            })
            .await;
            // The cipher was queued before the server's next packet, so its half switched at the
            // same point in the stream.
            self.encrypt(secret);
            return;
        }

        assert!(request.verify_token.is_empty(), "26.4 has no verify token");
        let exchange = self.key_exchange(request, name);
        self.send(login::ClientEncryptionResponsePacket::KeyExchange {
            public_key: exchange.public_key.into(),
            signature: exchange.signature,
        })
        .await;

        // Encryption is only switched on once the server asks, and the request is in the clear.
        let apply = self.expect::<login::ServerApplyOptionsPacket>().await;
        assert_eq!(apply.options, login::ConnectionOptions::ENCRYPTION);
        self.send(login::ClientOptionsAppliedPacket).await;
        self.framed
            .codec_mut()
            .set_cipher(Box::new(exchange.cipher));
    }

    /// The client side of a 26.4 key exchange against `request`.
    fn key_exchange(
        &self,
        request: &login::ServerEncryptionRequestPacket,
        name: &str,
    ) -> ClientExchange {
        assert_eq!(request.server_id, crypto::key_exchange::SERVER_NAME);
        ClientExchange::answer(
            &request.public_key,
            request.salt.expect("26.4 sends a salt"),
            name,
            self.version.get(),
            request.should_authenticate,
        )
    }

    /// Asserts the server hung up.
    async fn expect_eof(&mut self) {
        assert!(
            self.framed.next().await.is_none(),
            "expected the server to close the connection",
        );
    }
}

#[tokio::test]
async fn a_status_ping_is_answered_at_every_supported_version() {
    for protocol in SUPPORTED {
        a_status_ping_is_answered_and_the_connection_closed(ProtocolVersion::new(protocol)).await;
    }
}

async fn a_status_ping_is_answered_and_the_connection_closed(version: ProtocolVersion) {
    let (mut client, served) = serve();
    client.version = version;

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: version,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Status,
        })
        .await;
    client.send(status::ClientStatusRequestPacket).await;

    let status = client.expect::<status::ServerStatusResponsePacket>().await;
    assert!(!status.body.is_empty(), "the status is answered");

    client
        .send(status::ClientPingRequestPacket { payload: 0x1234 })
        .await;
    let pong = client.expect::<status::ServerPongResponsePacket>().await;
    assert_eq!(pong.payload, 0x1234);

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), None, "a clean ending");
}

#[tokio::test]
async fn a_hostname_no_route_matches_is_refused() {
    let (mut client, served) = serve();

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: "elsewhere.example".into(),
            server_port: 25_565,
            next_state: Intent::Status,
        })
        .await;

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), Some("no_route"));
}

#[tokio::test]
async fn a_login_runs_to_the_transfer_packet_at_every_supported_version() {
    // The whole conversation, replayed for every version Passage claims to serve. This is what
    // would have caught 26.3 moving the transfer packet and 26.2 adding the session ID: both are
    // invisible at the version the suite used to pin, and fatal one version over.
    for protocol in SUPPORTED {
        a_login_runs_to_the_transfer_packet(ProtocolVersion::new(protocol)).await;
    }
}

async fn a_login_runs_to_the_transfer_packet(version: ProtocolVersion) {
    let (mut client, served) = serve();
    client.version = version;

    // Handshake and login start, in the clear. A 26.4 client may append properties to the host,
    // which neither the route nor the session may take for part of it.
    let address = if version.at_least(versions::V26_4) {
        format!("{HOST}?_o={HOST}:25565&_id=lobby")
    } else {
        HOST.to_owned()
    };
    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: version,
            server_address: address.as_str().into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientLoginStartPacket {
            name: "Hydrofin".into(),
            uuid: Uuid::from_u128(7),
        })
        .await;

    // Up to 26.3, the encryption request carries the token the client has to hand back, and the
    // public key it is encrypted with. From 26.4 on, it opens a key exchange instead.
    let encryption = client
        .expect::<login::ServerEncryptionRequestPacket>()
        .await;
    assert_eq!(
        encryption.verify_token.is_empty(),
        version.at_least(versions::V26_4),
        "only an RSA client has a token to answer with",
    );
    assert!(
        !encryption.should_authenticate,
        "the route authenticates nobody, so the client must not be sent to Mojang",
    );

    // Everything from here is AES-128-CFB8, in both directions.
    client.answer_encryption(&encryption, "Hydrofin").await;

    // The session cookie is asked for once the connection is private. This client has none.
    let request = client.expect::<login::ServerCookieRequestPacket>().await;
    assert_eq!(request.key, SessionCookie::KEY);
    client
        .send(login::ClientCookieResponsePacket {
            key: request.key,
            payload: None,
        })
        .await;

    let success = client.expect::<login::ServerLoginSuccessPacket>().await;
    assert_eq!(success.name, "Hydrofin");
    if version.at_least(versions::V26_2) {
        // The session is minted before the login success rather than at the transfer, so even a
        // client that arrived without one is told which session it is in.
        assert!(
            success.session_id.is_some_and(|id| !id.is_nil()),
            "a client without a session is given one before it is named a session",
        );
    }
    client.send(login::ClientLoginAcknowledgedPacket).await;

    // The configuration phase: the client says who it is, and the server answers with a target.
    client.send(client_information()).await;

    // A client that had no session is given one before it is sent on.
    let store = client
        .expect::<configuration::ServerStoreCookiePacket>()
        .await;
    assert_eq!(store.key, SessionCookie::KEY);
    let session = SessionCookie::decode(None, &store.payload)
        .expect("decodes")
        .expect("a session");
    assert_eq!(session.server_address, HOST);

    let transfer = client.expect::<configuration::ServerTransferPacket>().await;
    assert_eq!(transfer.host, "10.0.0.1");
    assert_eq!(transfer.port, 25_566);

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), None, "a clean ending");
}

#[tokio::test]
async fn a_client_that_brings_a_session_keeps_it_and_is_handed_it_back() {
    // The session is the thread between two hops, so the one the client arrives with is the one it
    // leaves with: a second ID minted here would make the same player look like two, and the
    // address in it has to stay the one the player first connected to rather than being rewritten
    // to whatever hostname this hop was reached under.
    //
    // It is handed back on every hop and not only to a client that had none, because the trace
    // inside it is refreshed to this connection's -- that is what makes the next hop link to the
    // one it came from instead of to the first in the chain.
    let (mut client, served) = serve();

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientLoginStartPacket {
            name: "Hydrofin".into(),
            uuid: Uuid::from_u128(7),
        })
        .await;

    let encryption = client
        .expect::<login::ServerEncryptionRequestPacket>()
        .await;
    client.answer_encryption(&encryption, "Hydrofin").await;

    // The session this client was given on an earlier hop, under a hostname that is not this one.
    let presented = SessionCookie {
        id: Uuid::from_u128(11),
        server_address: "first.justchunks.net".to_owned(),
        server_port: 25_564,
        extra: Default::default(),
    };
    let request = client.expect::<login::ServerCookieRequestPacket>().await;
    assert_eq!(request.key, SessionCookie::KEY);
    client
        .send(login::ClientCookieResponsePacket {
            key: request.key,
            payload: Some(presented.encode(None).expect("encodes")),
        })
        .await;

    let success = client.expect::<login::ServerLoginSuccessPacket>().await;
    assert_eq!(
        success.session_id,
        Some(presented.id),
        "the session the client brought, not a fresh one",
    );
    client.send(login::ClientLoginAcknowledgedPacket).await;
    client.send(client_information()).await;

    let store = client
        .expect::<configuration::ServerStoreCookiePacket>()
        .await;
    assert_eq!(store.key, SessionCookie::KEY);
    let returned = SessionCookie::decode(None, &store.payload)
        .expect("decodes")
        .expect("a session");
    assert_eq!(returned.id, presented.id, "the same session, not a new one");
    assert_eq!(
        returned.server_address, presented.server_address,
        "where the player first came in, not where this hop was reached",
    );
    assert_eq!(returned.server_port, presented.server_port);

    let transfer = client.expect::<configuration::ServerTransferPacket>().await;
    assert_eq!(transfer.host, "10.0.0.1");

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), None, "a clean ending");
}

#[tokio::test]
async fn a_transfer_with_a_valid_auth_cookie_skips_authentication() {
    // From 26.4 on the client signs the key exchange with the name it sent, not the cookie's.
    for version in [versions::V26_3, versions::V26_4] {
        // A cookie without a scope comes from another holder of the secret.
        transfer_with_a_valid_auth_cookie(version, None, "Hydrofin").await;
        transfer_with_a_valid_auth_cookie(version, Some("disabled"), "Hydrofin").await;
    }
}

#[tokio::test]
async fn an_auth_cookie_of_another_authentication_is_ignored() {
    // Otherwise, a route without authentication would vouch for any name on the routes with it.
    for version in [versions::V26_3, versions::V26_4] {
        transfer_with_a_valid_auth_cookie(version, Some("mojang"), "Impostor").await;
    }
}

#[tokio::test]
async fn an_auth_cookie_of_another_player_address_is_ignored() {
    let thief = SocketAddr::from(([198, 51, 100, 7], 25_565));
    let disabled = AuthScope::Shared("disabled".to_owned());
    transfer_with_an_auth_cookie(
        versions::V26_4,
        disabled,
        Some("disabled"),
        thief,
        "Impostor",
    )
    .await;
}

#[tokio::test]
async fn an_auth_cookie_counts_until_it_expires() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time runs forwards")
        .as_secs();
    for (timestamp, expected) in [
        (now - AUTH_COOKIE_EXPIRY + 60, "Hydrofin"),
        (now - AUTH_COOKIE_EXPIRY - 60, "Impostor"),
        // The end of its validity does not fit into the number.
        (u64::MAX, "Hydrofin"),
    ] {
        let (mut client, served) = serve_with(Some(SECRET));
        client
            .start_login(HOST, Intent::Transfer, "Impostor", 1)
            .await;
        let key = client
            .expect::<login::ServerCookieRequestPacket>()
            .await
            .key;
        let cookie = AuthCookie {
            timestamp,
            client_addr: peer(),
            user_name: "Hydrofin".into(),
            user_id: Uuid::from_u128(7),
            target: None,
            profile_properties: Vec::new(),
            extra: [(AUTH_COOKIE_SCOPE_KEY.to_owned(), "disabled".to_owned())].into(),
        };
        let payload = Some(cookie.encode(Some(SECRET)).expect("encodes"));
        client
            .send(login::ClientCookieResponsePacket { key, payload })
            .await;

        let encryption = client.expect().await;
        client.answer_encryption(&encryption, "Impostor").await;
        let key = client
            .expect::<login::ServerCookieRequestPacket>()
            .await
            .key;
        client
            .send(login::ClientCookieResponsePacket { key, payload: None })
            .await;
        let success = client.expect::<login::ServerLoginSuccessPacket>().await;
        assert_eq!(success.name, expected, "issued at {timestamp}, now {now}");
        served.abort();
    }
}

#[tokio::test]
async fn an_auth_cookie_of_a_service_counts_for_one_address_query() {
    // The adapter takes any name, so the name that is logged in tells whether it was asked.
    let routes = routes_scoped(AuthScope::PerAddress("http://a".to_owned()));

    let mut cookie = None;
    for (address, intent, name) in [
        (HOST.to_owned(), Intent::Login, "Guest"),
        (format!("{HOST}?area=staff"), Intent::Transfer, "Asked"),
    ] {
        let (mut client, served) = serve_routes(Arc::clone(&routes), Some(SECRET));
        client.version = versions::V26_4;
        client.start_login(&address, intent, name, 1).await;
        if let Some(payload) = cookie.take() {
            let request = client.expect::<login::ServerCookieRequestPacket>().await;
            assert_eq!(request.key, AuthCookie::KEY);
            let key = request.key;
            client
                .send(login::ClientCookieResponsePacket { key, payload })
                .await;
        }
        let encryption = client.expect().await;
        client.answer_encryption(&encryption, name).await;
        let request = client.expect::<login::ServerCookieRequestPacket>().await;
        assert_eq!(request.key, SessionCookie::KEY);
        let key = request.key;
        client
            .send(login::ClientCookieResponsePacket { key, payload: None })
            .await;
        let success = client.expect::<login::ServerLoginSuccessPacket>().await;
        assert_eq!(success.name, name, "the service has to be asked");

        client.send(login::ClientLoginAcknowledgedPacket).await;
        client.send(client_information()).await;
        let stored = client
            .expect::<configuration::ServerStoreCookiePacket>()
            .await;
        cookie = Some(Some(stored.payload));
        served.abort();
    }
}

#[tokio::test]
async fn an_auth_cookie_of_a_service_counts_for_one_hostname() {
    let service = AuthScope::PerAddress("http://a".to_owned());
    for (host, expected) in [(HOST, "Hydrofin"), ("staff.justchunks.net", "Impostor")] {
        let issued = service.of(&passage_adapters::Client {
            server_address: host.into(),
            protocol_version: versions::V26_4,
            server_port: 25_565,
            ..Default::default()
        });
        let service = service.clone();
        transfer_with_an_auth_cookie(versions::V26_4, service, Some(&issued), peer(), expected)
            .await;
    }
}

/// Transfers to a route without authentication with a cookie that was issued under `scope`.
async fn transfer_with_a_valid_auth_cookie(
    version: ProtocolVersion,
    scope: Option<&str>,
    expected: &str,
) {
    let disabled = AuthScope::Shared("disabled".to_owned());
    transfer_with_an_auth_cookie(version, disabled, scope, peer(), expected).await;
}

/// Transfers "Impostor" to a route of `route_scope`, with a cookie for "Hydrofin" that was issued
/// under `scope` to a client at `client_addr`, and expects to be logged in as `expected`.
async fn transfer_with_an_auth_cookie(
    version: ProtocolVersion,
    route_scope: AuthScope,
    scope: Option<&str>,
    client_addr: SocketAddr,
    expected: &str,
) {
    let routes = routes_scoped(route_scope.clone());
    let (mut client, served) = serve_routes(routes, Some(SECRET));
    client.version = version;

    // The name in the login start is not what a transferred player is known by: the cookie is,
    // because that one is signed.
    client
        .start_login(HOST, Intent::Transfer, "Impostor", 1)
        .await;

    // A transfer is asked for the auth cookie, in the clear, before anything is encrypted.
    let request = client.expect::<login::ServerCookieRequestPacket>().await;
    assert_eq!(request.key, AuthCookie::KEY);

    let issued = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time runs forwards")
        .as_secs()
        - 60;
    let cookie = AuthCookie {
        timestamp: issued,
        client_addr,
        user_name: "Hydrofin".into(),
        user_id: Uuid::from_u128(7),
        target: None,
        profile_properties: Vec::new(),
        extra: scope
            .map(|scope| (AUTH_COOKIE_SCOPE_KEY.to_owned(), scope.to_owned()))
            .into_iter()
            .collect(),
    };
    client
        .send(login::ClientCookieResponsePacket {
            key: request.key,
            payload: Some(cookie.encode(Some(SECRET)).expect("encodes")),
        })
        .await;

    // Having accepted the cookie, the server does not ask the authentication adapter.
    let encryption = client
        .expect::<login::ServerEncryptionRequestPacket>()
        .await;
    assert!(
        !encryption.should_authenticate,
        "the cookie is what vouches for this player",
    );

    client.answer_encryption(&encryption, "Impostor").await;

    let request = client.expect::<login::ServerCookieRequestPacket>().await;
    assert_eq!(request.key, SessionCookie::KEY);
    client
        .send(login::ClientCookieResponsePacket {
            key: request.key,
            payload: None,
        })
        .await;

    let success = client.expect::<login::ServerLoginSuccessPacket>().await;
    assert_eq!(
        success.name, expected,
        "the signed name, unless the cookie does not count"
    );

    // The next cookie names the scope of this route, unless it only passes on one without a scope.
    // That one must not outlive the first, or it could be renewed forever.
    client.send(login::ClientLoginAcknowledgedPacket).await;
    client.send(client_information()).await;
    let stored = client
        .expect::<configuration::ServerStoreCookiePacket>()
        .await;
    assert_eq!(stored.key, AuthCookie::KEY);
    let cookie = AuthCookie::decode(Some(SECRET), &stored.payload)
        .expect("decodes")
        .expect("is signed");
    assert_eq!(cookie.user_name, expected);
    if scope.is_some() {
        let here = route_scope.of(&passage_adapters::Client {
            server_address: HOST.into(),
            protocol_version: version,
            server_port: 25_565,
            ..Default::default()
        });
        assert_eq!(cookie.extra[AUTH_COOKIE_SCOPE_KEY], here);
        assert!(cookie.timestamp > issued);
    } else {
        assert!(cookie.extra.is_empty());
        assert_eq!(cookie.timestamp, issued);
    }
    served.abort();
}

/// The information a client sends once its login was acknowledged.
fn client_information() -> configuration::ClientClientInformationPacket {
    configuration::ClientClientInformationPacket {
        locale: "en_GB".into(),
        view_distance: 12,
        chat_mode: ChatMode::Enabled,
        chat_colors: true,
        displayed_skin_parts: DisplayedSkinParts(0x7f),
        main_hand: MainHand::Right,
        enable_text_filtering: false,
        allow_server_listings: true,
        particle_status: None,
    }
}

/// Opens a login of `version` and stops at the encryption request.
async fn login(
    routes: Arc<[Arc<DynRoute>]>,
    version: ProtocolVersion,
) -> (
    TestClient,
    JoinHandle<Option<&'static str>>,
    login::ServerEncryptionRequestPacket,
) {
    let (mut client, served) = serve_routes(routes, None);
    client.version = version;
    client.start_login(HOST, Intent::Login, "Hydrofin", 7).await;
    let request = client.expect().await;
    (client, served, request)
}

#[cfg(feature = "adapters-http")]
#[tokio::test]
async fn the_client_hashes_the_server_id_the_session_server_is_asked_with() {
    let adapter = || {
        let adapter = passage_adapters_http::MojangAdapter::default();
        DynAuthenticationAdapter::Mojang(adapter.with_server_id("justchunks".to_owned()))
    };
    for (version, expected) in [
        (versions::V1_20_5, "justchunks"),
        (versions::V26_3, "justchunks"),
        // The key exchange has a name of its own in this place.
        (versions::V26_4, crypto::key_exchange::SERVER_NAME),
    ] {
        let status =
            DynStatusAdapter::Fixed(FixedStatusAdapter::new(None, version, version, version));
        let (_client, served, request) = login(routes_with(status, adapter()), version).await;
        assert_eq!(request.server_id, expected);
        served.abort();
    }
}

#[tokio::test]
async fn a_formatted_message_reaches_a_client_that_is_still_logging_in() {
    const MESSAGE: &str = r#"{"text":"Not today","bold":true}"#;
    for version in [versions::V1_20_5, versions::V26_3, versions::V26_4] {
        let status =
            DynStatusAdapter::Fixed(FixedStatusAdapter::new(None, version, version, version));
        let authentication = DynAuthenticationAdapter::Fixed(FixedAuthenticationAdapter::new(None));
        let messages = [("no_profile".to_owned(), MESSAGE.to_owned())].into();
        let routes =
            routes_with_messages(status, authentication, [("en".to_owned(), messages)].into());

        let (mut client, served, request) = login(routes, version).await;
        if version.at_least(versions::V26_4) {
            let exchange = client.key_exchange(&request, "Hydrofin");
            client
                .send(login::ClientEncryptionResponsePacket::KeyExchange {
                    public_key: exchange.public_key.into(),
                    signature: exchange.signature,
                })
                .await;
        } else {
            client.answer_encryption(&request, "Hydrofin").await;
        }
        let disconnect = client.expect::<login::ServerDisconnectPacket>().await;
        assert_eq!(disconnect.reason, MESSAGE);
        client.expect_eof().await;
        assert_eq!(served.await.expect("no panic"), None, "a clean ending");
    }
}

/// Opens a login and stops at the point the server asks for the auth cookie.
async fn awaiting_the_auth_cookie() -> (TestClient, JoinHandle<Option<&'static str>>) {
    let (mut client, served) = serve_with(Some(SECRET));
    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Transfer,
        })
        .await;
    client
        .send(login::ClientLoginStartPacket {
            name: "Hydrofin".into(),
            uuid: Uuid::from_u128(7),
        })
        .await;
    let request = client.expect::<login::ServerCookieRequestPacket>().await;
    assert_eq!(request.key, AuthCookie::KEY);
    (client, served)
}

#[tokio::test]
async fn a_packet_that_is_not_what_the_step_waits_for_is_refused() {
    // The step is what enforces the order, so a client that skips ahead is refused rather than
    // being let into a handler that would have to notice for itself.
    let (mut client, served) = serve();

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientEncryptionResponsePacket::Rsa {
            shared_secret: Bytes::from_static(b"nonsense"),
            verify_token: Bytes::from_static(b"nonsense"),
        })
        .await;

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), Some("unexpected_step"));
}

#[tokio::test]
async fn nothing_but_the_cookie_may_arrive_while_one_is_awaited() {
    // What the read gate used to be for: the step that waits for a cookie waits for nothing else,
    // so a client cannot start a second login underneath an outstanding request.
    let (mut client, served) = awaiting_the_auth_cookie().await;

    client
        .send(login::ClientLoginStartPacket {
            name: "Impostor".into(),
            uuid: Uuid::from_u128(1),
        })
        .await;

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), Some("unexpected_step"));
}

#[tokio::test]
async fn a_cookie_for_a_key_nobody_asked_for_is_refused() {
    // The key is part of the step, so an answer to another question cannot be mistaken for the one
    // that was asked.
    let (mut client, served) = awaiting_the_auth_cookie().await;

    client
        .send(login::ClientCookieResponsePacket {
            key: SessionCookie::KEY.into(),
            payload: None,
        })
        .await;

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), Some("unexpected_cookie"));
}

#[tokio::test]
async fn a_cookie_nobody_asked_for_at_all_is_refused() {
    // Refused by the step rather than by the cookie handler, so the reason is `unexpected_step` and
    // not the `unexpected_cookie` above: no cookie was outstanding, so this is a packet arriving
    // where it does not belong rather than the wrong answer to a question that was asked.
    let (mut client, served) = serve();

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientCookieResponsePacket {
            key: SessionCookie::KEY.into(),
            payload: None,
        })
        .await;

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), Some("unexpected_step"));
}

#[tokio::test]
async fn a_ping_may_not_overtake_the_status_it_is_timing() {
    // The connection is held inside the status adapter, which is where a real one spends its time.
    // A client that pipelines its ping is refused rather than being answered out of order -- before
    // the step machine covered the adapter call, the pong was sent and the answer it was timing was
    // dropped on the floor.
    let (status, release) = HeldStatusAdapter::new();
    let (mut client, served) = serve_routes(
        routes_with(
            DynStatusAdapter::Held(status),
            DynAuthenticationAdapter::Disabled(DisabledAuthenticationAdapter::new()),
        ),
        None,
    );

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Status,
        })
        .await;
    client.send(status::ClientStatusRequestPacket).await;
    client
        .send(status::ClientPingRequestPacket { payload: 0x1234 })
        .await;

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), Some("unexpected_step"));
    release.release();
}

#[tokio::test]
async fn a_second_encryption_response_cannot_arrive_during_authentication() {
    // The session server call is the longest wait in the flow. A duplicate response let through it
    // would authenticate twice and, worse, switch the cipher a second time mid-stream.
    let profile = Profile {
        id: Uuid::from_u128(7),
        name: "Hydrofin".into(),
        properties: Vec::new(),
        profile_actions: Vec::new(),
    };
    let (authentication, release) = HeldAuthenticationAdapter::new(profile);
    let (mut client, served) = serve_routes(
        routes_with(
            DynStatusAdapter::Fixed(FixedStatusAdapter::new(
                None,
                versions::V26_3,
                versions::V1_20_5,
                versions::V26_3,
            )),
            DynAuthenticationAdapter::Held(authentication),
        ),
        None,
    );

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientLoginStartPacket {
            name: "Hydrofin".into(),
            uuid: Uuid::from_u128(7),
        })
        .await;

    let encryption = client
        .expect::<login::ServerEncryptionRequestPacket>()
        .await;
    let public = crypto::KEY_PAIR.1.clone();
    let secret = b"0123456789abcdef";
    let response = login::ClientEncryptionResponsePacket::Rsa {
        shared_secret: crypto::encrypt(&public, secret).expect("encrypts").into(),
        verify_token: crypto::encrypt(&public, &encryption.verify_token)
            .expect("encrypts")
            .into(),
    };

    // The first response starts the authentication, which is held. The second arrives while it is.
    client.send(response.clone()).await;
    client.encrypt(secret);
    client.send(response).await;

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), Some("unexpected_step"));
    release.release();
}

#[tokio::test]
async fn a_client_older_than_the_transfer_packet_is_told_which_version_to_install() {
    // 1.20.4: the last version without the transfer packet, and the whole reason
    // `disconnect_unsupported` exists. It has to arrive as a login disconnect -- a dropped
    // connection is what the client reports as "connection reset", and nothing else.
    const V1_20_4: ProtocolVersion = ProtocolVersion::new(765);
    let (mut client, served) = serve();
    client.version = V1_20_4;

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: V1_20_4,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    // 1.20.4's login start is the same two fields under the same ID. It simply has no ID *in this
    // crate* below 1.20.5, so the frame is addressed by hand -- which is exactly what the client
    // does.
    client
        .send_as(
            0x00,
            login::ClientLoginStartPacket {
                name: "Hydrofin".into(),
                uuid: Uuid::from_u128(7),
            },
        )
        .await;

    // The reply is read raw for the same reason: the disconnect has no ID at 765 either, so
    // `expect` would be asserting against a table that does not cover this client.
    let frame = client
        .next_raw()
        .await
        .expect("an old client is answered rather than dropped");
    assert_eq!(frame.id, 0x00, "the login disconnect");
    let mut reader = Reader::new(frame.payload);
    reader.var_int("packet_id").expect("the ID leads");
    let disconnect =
        login::ServerDisconnectPacket::decode(&mut reader, V1_20_4).expect("the packet decodes");
    // The route's message table is empty, so the localization adapter hands back the key -- which
    // is still the assertion that matters: the client is told *this*, rather than dropped or sent
    // something meant for another situation.
    assert_eq!(
        disconnect,
        login::ServerDisconnectPacket::text("disconnect_unsupported"),
    );

    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), None, "a clean ending");
}

#[tokio::test]
async fn the_client_is_only_sent_to_mojang_when_the_route_will_check_the_answer() {
    // `should_authenticate` is an instruction to the client, not a note to ourselves: when it is
    // set, the client posts to the session server and refuses to continue if that fails. So it has
    // to follow the route's adapter. A route that authenticates nobody and still demands a Mojang
    // session turns away exactly the players it was configured to let in.
    let profile = Profile {
        id: Uuid::from_u128(7),
        name: "Hydrofin".into(),
        properties: Vec::new(),
        profile_actions: Vec::new(),
    };
    let (authentication, release) = HeldAuthenticationAdapter::new(profile);
    let (mut client, served) = serve_routes(
        routes_with(
            DynStatusAdapter::Fixed(FixedStatusAdapter::new(
                None,
                versions::V26_3,
                versions::V1_20_5,
                versions::V26_3,
            )),
            DynAuthenticationAdapter::Held(authentication),
        ),
        None,
    );

    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_3,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientLoginStartPacket {
            name: "Hydrofin".into(),
            uuid: Uuid::from_u128(7),
        })
        .await;

    let encryption = client
        .expect::<login::ServerEncryptionRequestPacket>()
        .await;
    assert!(
        encryption.should_authenticate,
        "an adapter that consults Mojang has to have the client do so first",
    );

    // The counterpart is asserted in `a_login_runs_to_the_transfer_packet`, whose route disables
    // authentication and therefore must not set the flag.
    release.release();
    drop(client);
    let _ = served.await;
}

/// The session hashes an authentication adapter was asked to check, in order.
type Hashes = Arc<std::sync::Mutex<Vec<String>>>;

/// The route of [`routes`], but with an authentication adapter that holds until released, and
/// records the session hash it was asked to check.
fn held_authentication() -> (Arc<[Arc<DynRoute>]>, crate::adapter::held::Release, Hashes) {
    let profile = Profile {
        id: Uuid::from_u128(7),
        name: "Hydrofin".into(),
        properties: Vec::new(),
        profile_actions: Vec::new(),
    };
    let (authentication, release) = HeldAuthenticationAdapter::new(profile);
    let hashes = authentication.hashes();
    let routes = routes_with(
        DynStatusAdapter::Fixed(FixedStatusAdapter::new(
            None,
            versions::V26_4,
            versions::V1_20_5,
            versions::V26_4,
        )),
        DynAuthenticationAdapter::Held(authentication),
    );
    (routes, release, hashes)
}

#[tokio::test]
async fn a_26_4_client_is_asked_to_encrypt_only_once_the_session_server_vouched_for_it() {
    // The session server is asked with the hash both sides derived from the key exchange, and the
    // options that switch encryption on only follow its answer -- in the clear, as the client does
    // not read encrypted before it is asked to.
    let (routes, release, hashes) = held_authentication();
    let (mut client, served, encryption) = login(routes, versions::V26_4).await;
    assert!(encryption.should_authenticate);

    let exchange = client.key_exchange(&encryption, "Hydrofin");
    client
        .send(login::ClientEncryptionResponsePacket::KeyExchange {
            public_key: exchange.public_key.into(),
            signature: exchange.signature,
        })
        .await;
    release.release();

    let apply = client.expect::<login::ServerApplyOptionsPacket>().await;
    assert_eq!(apply.options, login::ConnectionOptions::ENCRYPTION);
    assert_eq!(
        *hashes.lock().expect("not poisoned"),
        vec![exchange.server_hash],
        "the session server is asked about the hash the client posted",
    );

    // Encrypted from here, in both directions, with a key and IV of each direction's own.
    client.send(login::ClientOptionsAppliedPacket).await;
    client
        .framed
        .codec_mut()
        .set_cipher(Box::new(exchange.cipher));
    let request = client.expect::<login::ServerCookieRequestPacket>().await;
    assert_eq!(request.key, SessionCookie::KEY);
    served.abort();
}

#[tokio::test]
async fn a_26_4_client_that_times_out_while_applying_the_options_is_told_so_encrypted() {
    // Once asked to apply the options, the client reads encrypted, so a farewell in that window
    // has to be encrypted as well.
    let (mut client, served) = serve_for(routes(), None, Some(Duration::from_millis(1_200)));
    client.version = versions::V26_4;
    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_4,
            server_address: HOST.into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientLoginStartPacket {
            name: "Hydrofin".into(),
            uuid: Uuid::from_u128(7),
        })
        .await;
    let encryption = client
        .expect::<login::ServerEncryptionRequestPacket>()
        .await;
    let exchange = client.key_exchange(&encryption, "Hydrofin");
    client
        .send(login::ClientEncryptionResponsePacket::KeyExchange {
            public_key: exchange.public_key.into(),
            signature: exchange.signature,
        })
        .await;
    client.expect::<login::ServerApplyOptionsPacket>().await;

    // The client never confirms, and the deadline runs out.
    client
        .framed
        .codec_mut()
        .set_cipher(Box::new(exchange.cipher));
    let disconnect = client.expect::<login::ServerDisconnectPacket>().await;
    assert_eq!(
        disconnect,
        login::ServerDisconnectPacket::text("disconnect_timeout")
    );
    assert_eq!(served.await.expect("joins"), Some("disconnect_timeout"));
}

#[tokio::test]
async fn adapters_see_the_host_and_the_query_of_a_26_4_client_apart() {
    // Adapters are written against the host, as they were before 26.4, and are handed what the
    // client appended to it on its own.
    let (authentication, release) = HeldAuthenticationAdapter::new(Profile {
        id: Uuid::from_u128(7),
        name: "Hydrofin".into(),
        properties: Vec::new(),
        profile_actions: Vec::new(),
    });
    let clients = authentication.clients();
    let (mut client, served) = serve_routes(
        routes_with(
            DynStatusAdapter::Fixed(FixedStatusAdapter::new(
                None,
                versions::V26_4,
                versions::V1_20_5,
                versions::V26_4,
            )),
            DynAuthenticationAdapter::Held(authentication),
        ),
        None,
    );
    client.version = versions::V26_4;
    let query = format!("_o={HOST}:25565&_id=lobby");
    client
        .send(handshake::ClientIntentionPacket {
            protocol_version: versions::V26_4,
            server_address: format!("{HOST}?{query}").as_str().into(),
            server_port: 25_565,
            next_state: Intent::Login,
        })
        .await;
    client
        .send(login::ClientLoginStartPacket {
            name: "Hydrofin".into(),
            uuid: Uuid::from_u128(7),
        })
        .await;
    let encryption = client
        .expect::<login::ServerEncryptionRequestPacket>()
        .await;
    let exchange = client.key_exchange(&encryption, "Hydrofin");
    client
        .send(login::ClientEncryptionResponsePacket::KeyExchange {
            public_key: exchange.public_key.into(),
            signature: exchange.signature,
        })
        .await;
    release.release();
    client.expect::<login::ServerApplyOptionsPacket>().await;

    let clients = clients.lock().expect("not poisoned");
    let [seen] = clients.as_slice() else {
        panic!("the adapter is asked once, not {} times", clients.len());
    };
    assert_eq!(seen.server_address, HOST);
    assert_eq!(seen.server_address_query, query.as_str());
    drop(clients);
    served.abort();
}

#[tokio::test]
async fn a_26_4_client_with_a_forged_signature_is_told_so_in_the_clear() {
    // Nothing is encrypted before the options are applied, so the refusal is readable -- unlike
    // the RSA handshake, where the client already encrypts when it could be refused.
    let (routes, release, hashes) = held_authentication();
    let (mut client, served, encryption) = login(routes, versions::V26_4).await;

    let mut exchange = client.key_exchange(&encryption, "Hydrofin");
    exchange.signature[0] ^= 1;
    client
        .send(login::ClientEncryptionResponsePacket::KeyExchange {
            public_key: exchange.public_key.into(),
            signature: exchange.signature,
        })
        .await;

    let disconnect = client.expect::<login::ServerDisconnectPacket>().await;
    assert_eq!(
        disconnect,
        login::ServerDisconnectPacket::text("disconnect_invalid_session"),
    );
    client.expect_eof().await;
    assert_eq!(served.await.expect("no panic"), None);
    assert!(
        hashes.lock().expect("not poisoned").is_empty(),
        "a forged exchange never reaches the session server",
    );
    release.release();
}

#[tokio::test]
async fn a_26_4_client_cannot_answer_with_the_rsa_handshake() {
    // The shape of the response follows the version, so an RSA answer from a 26.4 client is not
    // even read as one: the key it would decode as is no X25519 key.
    let (routes, release, _) = held_authentication();
    let (mut client, served, _) = login(routes, versions::V26_4).await;
    client
        .send_as(
            0x01,
            login::ClientEncryptionResponsePacket::KeyExchange {
                public_key: Bytes::from_static(b"nonsense"),
                signature: [0; login::KEY_EXCHANGE_SIGNATURE_LEN],
            },
        )
        .await;
    client.expect_eof().await;
    assert_eq!(
        served.await.expect("no panic"),
        Some("invalid_key_exchange")
    );
    release.release();
}
