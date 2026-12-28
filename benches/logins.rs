//! Puts the real binary under load with whole logins, from the handshake to the transfer packet.
//!
//! Every player is a TCP connection of its own that speaks the protocol of 26.3, RSA handshake and
//! encryption included. Only the session server of Mojang is left out, so the numbers are those of
//! Passage and not those of the internet connection. A single login that does not end in the
//! expected transfer fails the run.
//!
//! ```text
//! cargo bench -p passage --bench logins
//! ```
//!
//! `TOKIO_WORKER_THREADS=1` limits Passage to one thread. The players have threads of their own.

use futures::{SinkExt, StreamExt};
use passage_core::codec::{Aes128Cfb8, Frame, FrameCodec};
use passage_core::common::{ChatMode, DisplayedSkinParts, MainHand, State as Intent};
use passage_core::packet::{configuration, handshake, login};
use passage_core::wire::{Options, Reader};
use passage_core::{Packet, ProtocolVersion, versions};
use passage_router::crypto;
use rsa::PublicKey;
use rsa::pkcs8::DecodePublicKey;
use std::error::Error;
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::Barrier;
use tokio_util::codec::Framed;
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// The version the players speak. It is the last one with the RSA handshake, whose private key
/// operation is the most expensive part of a login.
const VERSION: ProtocolVersion = versions::V26_3;

/// How long a single login may take before the run fails.
const PATIENCE: Duration = Duration::from_secs(30);

/// Players that log in over and over again.
const PLAYERS: usize = 100;
/// Logins of each of them.
const ROUNDS: usize = 100;
/// Players that all join at the same moment.
const CROWD: usize = 1_000;

const CONFIG: &str = r#"
routes:
- hostname: ".*"
  authentication:
    type: disabled
  discovery:
    type: fixed_discovery
    targets:
    - identifier: "lobby-1"
      address: "10.0.0.1:25566"
"#;

/// A running Passage, which is stopped with the benchmark.
struct Passage {
    process: Child,
    address: SocketAddr,
}

impl Passage {
    async fn start() -> Result<Self> {
        let config = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("logins.yaml");
        std::fs::write(&config, CONFIG)?;
        let address = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let process = Command::new(env!("CARGO_BIN_EXE_passage"))
            .current_dir(env!("CARGO_TARGET_TMPDIR"))
            .env("CONFIG_FILE", &config)
            .env("PASSAGE_ADDRESS", address.to_string())
            .env("RUST_LOG", "warn")
            .stdout(Stdio::null())
            .spawn()?;
        let passage = Self { process, address };

        let started = Instant::now();
        while TcpStream::connect(address).await.is_err() {
            if started.elapsed() > PATIENCE {
                return Err("Passage did not start".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(passage)
    }

    /// The memory Passage occupies, in MiB.
    fn memory(&self) -> Result<f64> {
        let output = Command::new("ps")
            .args(["-o", "rss=", "-p", &self.process.id().to_string()])
            .output()?;
        let kibibytes: f64 = String::from_utf8(output.stdout)?.trim().parse()?;
        Ok(kibibytes / 1024.0)
    }
}

impl Drop for Passage {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// One player, from the first byte to the transfer packet.
struct Player {
    framed: Framed<TcpStream, FrameCodec>,
    options: Options,
}

impl Player {
    async fn send<P: Packet>(&mut self, packet: P) -> Result<()> {
        let frame = Frame::of(&packet, VERSION, self.options)?;
        Ok(self.framed.send(frame).await?)
    }

    async fn expect<P: Packet>(&mut self) -> Result<P> {
        let frame = self.framed.next().await.ok_or("Passage hung up")??;
        if Some(frame.id) != P::id(VERSION) {
            return Err(format!("expected {}, got id {:#04x}", P::NAME, frame.id).into());
        }
        let mut reader = Reader::new(frame.payload).with_options(self.options);
        reader.var_int("packet_id")?;
        Ok(P::decode(&mut reader, VERSION)?)
    }

    /// Logs in and returns how long it took.
    async fn log_in(address: SocketAddr) -> Result<Duration> {
        tokio::time::timeout(PATIENCE, Self::play(address)).await?
    }

    async fn play(address: SocketAddr) -> Result<Duration> {
        let started = Instant::now();
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        let options = Options::default();
        let mut player = Self {
            framed: Framed::new(stream, FrameCodec::new(options)),
            options,
        };

        player
            .send(handshake::ClientIntentionPacket {
                protocol_version: VERSION,
                server_address: "mc.example.net".into(),
                server_port: 25_565,
                next_state: Intent::Login,
            })
            .await?;
        player
            .send(login::ClientLoginStartPacket {
                name: "Hydrofin".into(),
                uuid: Uuid::new_v4(),
            })
            .await?;

        let request: login::ServerEncryptionRequestPacket = player.expect().await?;
        let key = PublicKey::from_public_key_der(&request.public_key)?;
        let secret = *Uuid::new_v4().as_bytes();
        player
            .send(login::ClientEncryptionResponsePacket::Rsa {
                shared_secret: crypto::encrypt(&key, &secret)?.into(),
                verify_token: crypto::encrypt(&key, &request.verify_token)?.into(),
            })
            .await?;
        let cipher = Aes128Cfb8::new(&secret).ok_or("not a key")?;
        player.framed.codec_mut().set_cipher(Box::new(cipher));

        let request: login::ServerCookieRequestPacket = player.expect().await?;
        player
            .send(login::ClientCookieResponsePacket {
                key: request.key,
                payload: None,
            })
            .await?;
        let _: login::ServerLoginSuccessPacket = player.expect().await?;
        player.send(login::ClientLoginAcknowledgedPacket).await?;
        player
            .send(configuration::ClientClientInformationPacket {
                locale: "en_us".into(),
                view_distance: 12,
                chat_mode: ChatMode::Enabled,
                chat_colors: true,
                displayed_skin_parts: DisplayedSkinParts(0x7f),
                main_hand: MainHand::Right,
                enable_text_filtering: false,
                allow_server_listings: true,
                particle_status: None,
            })
            .await?;

        let _: configuration::ServerStoreCookiePacket = player.expect().await?;
        let transfer: configuration::ServerTransferPacket = player.expect().await?;
        if (&*transfer.host, transfer.port) != ("10.0.0.1", 25_566) {
            return Err(format!("sent to {}:{}", &*transfer.host, transfer.port).into());
        }
        Ok(started.elapsed())
    }
}

/// Lets `players` log in `rounds` times each, starting at the same moment, and prints the result.
async fn run(name: &str, passage: &Passage, players: usize, rounds: usize) -> Result<()> {
    let start = Arc::new(Barrier::new(players + 1));
    let tasks: Vec<_> = (0..players)
        .map(|_| {
            let (start, address) = (Arc::clone(&start), passage.address);
            tokio::spawn(async move {
                start.wait().await;
                let mut times = Vec::with_capacity(rounds);
                for _ in 0..rounds {
                    times.push(Player::log_in(address).await?);
                }
                Ok::<_, Box<dyn Error + Send + Sync>>(times)
            })
        })
        .collect();

    start.wait().await;
    let started = Instant::now();
    let mut times = Vec::with_capacity(players * rounds);
    for task in tasks {
        times.extend(task.await??);
    }
    let elapsed = started.elapsed();

    times.sort_unstable();
    let at = |share: f64| times[((times.len() - 1) as f64 * share) as usize].as_secs_f64() * 1e3;
    println!("{name}");
    println!(
        "  logins      {} of {}, none failed",
        times.len(),
        players * rounds
    );
    println!("  duration    {:.2} s", elapsed.as_secs_f64());
    println!(
        "  throughput  {:.0} logins/s",
        times.len() as f64 / elapsed.as_secs_f64()
    );
    println!(
        "  per login   {:.1} ms median, {:.1} ms p99, {:.1} ms slowest",
        at(0.5),
        at(0.99),
        at(1.0)
    );
    println!("  memory      {:.0} MiB", passage.memory()?);
    Ok(())
}

fn main() -> Result<()> {
    // Not `tokio::main`, which would limit the players by `TOKIO_WORKER_THREADS` as well.
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism()?.get())
        .enable_all()
        .build()?
        .block_on(benchmark())
}

async fn benchmark() -> Result<()> {
    let passage = Passage::start().await?;
    println!("idle memory   {:.0} MiB", passage.memory()?);
    run("one player at a time", &passage, 1, 500).await?;
    run("100 players without a break", &passage, PLAYERS, ROUNDS).await?;
    run("1,000 players at the same moment", &passage, CROWD, 1).await
}
