use crate::DnsError;
use hickory_resolver::Resolver;
use hickory_resolver::config::LookupIpStrategy;
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::proto::rr::RData::SRV;
use passage_adapters::discovery::DiscoveryAdapter;
use passage_adapters::{Client, Target, metrics};
use std::collections::HashMap;
use std::fmt::{Debug, Formatter};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{Span, debug, field, info, instrument, trace, warn};

/// The name of the adapter. It is primarily used for logging and metrics.
const ADAPTER_TYPE: &str = "dns_discovery_adapter";

/// A [`RecordType`] configures which record type should be queried by the adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordType {
    /// SRV records for service discovery (includes port in DNS response).
    Srv,
    /// A/AAAA records (requires default port to be specified).
    A {
        /// The port to use for A/AAAA records.
        port: u16,
    },
}

/// DNS-based discovery adapter that resolves targets from DNS records. On creation, the adapter will
/// start a background task that periodically refreshes the targets. The task is automatically stopped
/// once the adapter is dropped.
pub struct DnsDiscoveryAdapter {
    /// The resolved targets. This thread-safe container is shared between the instance and its refresh
    /// task.
    inner: Arc<RwLock<Vec<Target>>>,

    /// The cancellation token used to stop the background refresh task.
    token: CancellationToken,
}

impl Debug for DnsDiscoveryAdapter {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "DnsDiscoveryAdapter")
    }
}

impl DnsDiscoveryAdapter {
    /// Creates a new DNS discovery adapter and starts the background refresh task.
    pub async fn new(
        domain: String,
        refresh_duration: u64,
        record_type: RecordType,
    ) -> Result<Self, DnsError> {
        if refresh_duration == 0 {
            return Err(DnsError::InvalidRefreshInterval);
        }
        Self::with_resolver(Self::resolver()?, domain, refresh_duration, record_type)
    }

    /// Builds a resolver that uses the name servers and search domains of the host, which is what
    /// knows internal names. IPv4 comes first, because every player can reach it.
    fn resolver() -> Result<Resolver<TokioRuntimeProvider>, DnsError> {
        Resolver::builder_tokio()
            .and_then(|mut builder| {
                builder.options_mut().ip_strategy = LookupIpStrategy::Ipv4AndIpv6;
                builder.build()
            })
            .map_err(|err| DnsError::BuildFailed { cause: err })
    }

    /// Creates the adapter on top of an existing `resolver`.
    fn with_resolver(
        resolver: Resolver<TokioRuntimeProvider>,
        domain: String,
        refresh_duration: u64,
        record_type: RecordType,
    ) -> Result<Self, DnsError> {
        let refresh_interval = Duration::from_secs(refresh_duration);
        let inner: Arc<RwLock<Vec<Target>>> = Arc::new(RwLock::new(Vec::new()));
        let token = CancellationToken::new();

        // Start the background refresh task with the cancellation token for stopping and the shared
        // target container. The task is configured to skip any missed ticks in case the query is delayed.
        let _inner = Arc::clone(&inner);
        let _token = token.clone();
        let _domain = domain.clone();
        let mut interval = tokio::time::interval(refresh_interval);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tokio::spawn(async move {
            info!("starting DNS discovery background task");
            loop {
                tokio::select! {
                    biased;
                    _ = _token.cancelled() => break,
                    _ = interval.tick() => {
                        debug!("refreshing targets from DNS");
                    },
                }

                // query DNS based on record type
                let targets = match record_type {
                    RecordType::Srv => Self::query_srv(&resolver, &_domain).await,
                    RecordType::A { port } => Self::query_a(&resolver, &_domain, port).await,
                };

                match targets {
                    Ok(new_targets) => {
                        debug!(count = new_targets.len(), "discovered targets from DNS");
                        let mut inner = _inner.write().await;
                        *inner = new_targets;
                    }
                    Err(err) => {
                        warn!(err = ?err, "failed to query DNS");
                    }
                }
            }
            info!("stopping DNS discovery background task");
        });

        Ok(Self { inner, token })
    }

    /// Resolves `name` to its addresses. A name without any is an empty list and not an error, so
    /// that the targets go away with their records.
    async fn lookup_ips(
        resolver: &Resolver<TokioRuntimeProvider>,
        name: &str,
    ) -> Result<Vec<IpAddr>, DnsError> {
        match resolver.lookup_ip(name).await {
            Ok(lookup) => Ok(lookup.iter().collect()),
            Err(err) if err.is_no_records_found() => Ok(Vec::new()),
            Err(err) => Err(DnsError::LookupFailed { cause: err }),
        }
    }

    /// Queries SRV records and returns targets. A record whose target cannot be resolved is skipped,
    /// and only an error if no other is left.
    #[instrument(
        level = "debug",
        skip_all,
        fields(
            otel.kind = "client",
            adapter = ADAPTER_TYPE,
            dns.question.name = domain,
            dns.question.type = "SRV",
            targets = field::Empty,
        ),
    )]
    async fn query_srv(
        resolver: &Resolver<TokioRuntimeProvider>,
        domain: &str,
    ) -> Result<Vec<Target>, DnsError> {
        let response = match resolver.srv_lookup(domain).await {
            Ok(response) => response,
            Err(err) if err.is_no_records_found() => return Ok(Vec::new()),
            Err(err) => return Err(DnsError::LookupFailed { cause: err }),
        };

        let mut targets = Vec::new();
        let mut failure = None;

        for srv in response.answers() {
            let SRV(srv) = &srv.data else { continue };
            let target_name = srv.target.to_utf8();
            let port = srv.port;

            // Resolve the target hostname to IP addresses
            let ips = match Self::lookup_ips(resolver, &target_name).await {
                Ok(ips) => ips,
                Err(err) => {
                    warn!(err = %err, target = %target_name, "failed to resolve an SRV target");
                    failure = Some(err);
                    continue;
                }
            };

            for ip in ips {
                let address = SocketAddr::new(ip, port);
                let identifier = format!("{}:{}", target_name, port);
                targets.push(Target {
                    identifier: identifier.clone(),
                    address,
                    priority: 0,
                    meta: HashMap::from([
                        ("priority".to_string(), srv.priority.to_string()),
                        ("weight".to_string(), srv.weight.to_string()),
                        ("domain".to_string(), domain.to_string()),
                    ]),
                });
            }
        }

        if let Some(err) = failure.filter(|_| targets.is_empty()) {
            return Err(err);
        }
        Span::current().record("targets", targets.len());
        Ok(targets)
    }

    /// Queries A/AAAA records and returns targets.
    #[instrument(
        level = "debug",
        skip_all,
        fields(
            otel.kind = "client",
            adapter = ADAPTER_TYPE,
            dns.question.name = domain,
            dns.question.type = "A",
            targets = field::Empty,
        ),
    )]
    async fn query_a(
        resolver: &Resolver<TokioRuntimeProvider>,
        domain: &str,
        port: u16,
    ) -> Result<Vec<Target>, DnsError> {
        let mut targets = Vec::new();

        for ip in Self::lookup_ips(resolver, domain).await? {
            let address = SocketAddr::new(ip, port);
            let identifier = format!("{}:{}", domain, port);

            targets.push(Target {
                identifier: identifier.clone(),
                address,
                priority: 0,
                meta: HashMap::from([("domain".to_string(), domain.to_string())]),
            });
        }

        Span::current().record("targets", targets.len());
        Ok(targets)
    }
}

impl Drop for DnsDiscoveryAdapter {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

impl DiscoveryAdapter for DnsDiscoveryAdapter {
    #[instrument(level = "info", skip_all, fields(adapter = ADAPTER_TYPE))]
    async fn discover(&self, _client: &Client) -> passage_adapters::Result<Vec<Target>> {
        let start = Instant::now();
        let servers = self.inner.read().await.clone();
        metrics::adapter_duration::record(ADAPTER_TYPE, start);
        trace!(len = servers.len(), "passing the resolved DNS targets");
        Ok(servers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hickory_resolver::config::{ConnectionConfig, NameServerConfig, ResolverConfig};
    use std::net::Ipv4Addr;
    use tokio::net::UdpSocket;

    const TYPE_A: u16 = 1;
    const TYPE_SRV: u16 = 33;

    /// Encodes a name as the labels of a DNS message.
    fn name(name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for label in name.split('.') {
            bytes.push(label.len() as u8);
            bytes.extend(label.as_bytes());
        }
        bytes.push(0);
        bytes
    }

    /// The data of an SRV record with priority 1, weight 5 and port 25566.
    fn srv(target: &str) -> Vec<u8> {
        let mut data = vec![0, 1, 0, 5, 0x63, 0xDE];
        data.extend(name(target));
        data
    }

    /// A name server that knows a few SRV records and the A record of a lobby, and the resolver that
    /// asks it. Everything about `broken.example.net` fails, and other names do not exist.
    async fn resolver() -> Resolver<TokioRuntimeProvider> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("binds");
        let port = socket.local_addr().expect("an address").port();
        tokio::spawn(async move {
            let mut query = [0u8; 512];
            loop {
                let (_, peer) = socket.recv_from(&mut query).await.expect("reads");
                // The question starts after the header, and its name ends with an empty label.
                let end = 12 + query[12..].iter().position(|b| *b == 0).expect("a name") + 1;
                let kind = u16::from_be_bytes([query[end], query[end + 1]]);
                let question = &query[12..end + 4];
                let asks = |domain: &str| question.starts_with(&name(domain));
                let records = match kind {
                    TYPE_A if asks("lobby.example.net") => vec![vec![203, 0, 113, 10]],
                    TYPE_SRV if asks("_minecraft._tcp.example.net") => {
                        vec![srv("lobby.example.net")]
                    }
                    TYPE_SRV if asks("_partly._tcp.example.net") => vec![
                        srv("broken.example.net"),
                        srv("gone.example.net"),
                        srv("lobby.example.net"),
                    ],
                    TYPE_SRV if asks("_broken._tcp.example.net") => vec![srv("broken.example.net")],
                    _ => Vec::new(),
                };
                // No error, a failure of the server, or a name that does not exist.
                let code = match records.is_empty() {
                    false => 0x80,
                    true if asks("broken.example.net") => 0x82,
                    true if asks("lobby.example.net") => 0x80,
                    true => 0x83,
                };

                let mut answer = query[..2].to_vec();
                answer.extend([0x81, code, 0, 1, 0, records.len() as u8, 0, 0, 0, 0]);
                answer.extend(question);
                for data in records {
                    // The name of the question, the type, the class, a minute, and the record.
                    answer.extend([0xC0, 12]);
                    answer.extend(kind.to_be_bytes());
                    answer.extend([0, 1, 0, 0, 0, 60]);
                    answer.extend((data.len() as u16).to_be_bytes());
                    answer.extend(data);
                }
                socket.send_to(&answer, peer).await.expect("writes");
            }
        });

        let mut connection = ConnectionConfig::udp();
        connection.port = port;
        let mut server = NameServerConfig::udp(IpAddr::V4(Ipv4Addr::LOCALHOST));
        server.connections = vec![connection];
        Resolver::builder_with_config(
            ResolverConfig::from_name_servers(vec![server]),
            TokioRuntimeProvider::default(),
        )
        .build()
        .expect("a resolver")
    }

    /// Waits for the targets of the first refresh.
    async fn discover(domain: &str, record_type: RecordType) -> Vec<Target> {
        let adapter = DnsDiscoveryAdapter::with_resolver(
            resolver().await,
            domain.to_owned(),
            30,
            record_type,
        )
        .expect("an adapter");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let targets = adapter
                    .discover(&Client::default())
                    .await
                    .expect("the adapter does not fail");
                if !targets.is_empty() {
                    return targets;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the domain resolves")
    }

    #[tokio::test]
    async fn an_srv_record_becomes_a_target_with_its_port() {
        let targets = discover("_minecraft._tcp.example.net", RecordType::Srv).await;
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].address.to_string(), "203.0.113.10:25566");
        assert_eq!(targets[0].meta["priority"], "1");
        assert_eq!(targets[0].meta["weight"], "5");
    }

    #[tokio::test]
    async fn an_a_record_becomes_a_target_with_the_configured_port() {
        let targets = discover("lobby.example.net", RecordType::A { port: 25_565 }).await;
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].address.to_string(), "203.0.113.10:25565");
    }

    #[tokio::test]
    async fn a_name_without_records_has_no_targets() {
        // Such as a service that was scaled to zero. A failure keeps the last known targets instead.
        let resolver = resolver().await;
        let targets = DnsDiscoveryAdapter::query_srv(&resolver, "_gone._tcp.example.net").await;
        assert_eq!(targets.expect("is no error").len(), 0);
        let targets = DnsDiscoveryAdapter::query_a(&resolver, "gone.example.net", 25_565).await;
        assert_eq!(targets.expect("is no error").len(), 0);
        DnsDiscoveryAdapter::query_a(&resolver, "broken.example.net", 25_565)
            .await
            .expect_err("the server failed");
        DnsDiscoveryAdapter::query_srv(&resolver, "_broken._tcp.example.net")
            .await
            .expect_err("the server failed for the only target");
    }

    #[tokio::test]
    async fn an_srv_target_that_cannot_be_resolved_is_skipped() {
        let targets = discover("_partly._tcp.example.net", RecordType::Srv).await;
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].address.to_string(), "203.0.113.10:25566");
    }

    #[tokio::test]
    async fn the_resolver_asks_the_name_servers_of_the_host() {
        let host = hickory_resolver::system_conf::read_system_conf().expect("reads");
        let resolver = DnsDiscoveryAdapter::resolver().expect("builds");
        assert!(!host.0.name_servers().is_empty());
        assert_eq!(
            resolver.options().ip_strategy,
            LookupIpStrategy::Ipv4AndIpv6
        );
    }

    #[tokio::test]
    async fn a_refresh_interval_of_zero_is_an_error_and_no_panic() {
        let adapter = DnsDiscoveryAdapter::new("example.net".to_owned(), 0, RecordType::Srv).await;
        assert!(matches!(adapter, Err(DnsError::InvalidRefreshInterval)));
    }
}
