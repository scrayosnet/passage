use crate::DnsError;
use hickory_resolver::Resolver;
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::proto::rr::RData::SRV;
use passage_adapters::discovery::DiscoveryAdapter;
use passage_adapters::{Client, Target, metrics};
use std::collections::HashMap;
use std::fmt::{Debug, Formatter};
use std::net::SocketAddr;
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
        // The name servers and search domains of the host, which is what knows internal names.
        let resolver = Resolver::builder_tokio()
            .and_then(|builder| builder.build())
            .map_err(|err| DnsError::BuildFailed { cause: err })?;
        Self::with_resolver(resolver, domain, refresh_duration, record_type)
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

    /// Queries SRV records and returns targets.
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
        let response = resolver
            .srv_lookup(domain)
            .await
            .map_err(|err| DnsError::LookupFailed { cause: err })?;

        let mut targets = Vec::new();

        for srv in response.answers() {
            let SRV(srv) = &srv.data else { continue };
            let target_name = srv.target.to_utf8();
            let port = srv.port;

            // Resolve the target hostname to IP addresses
            let lookup = resolver
                .lookup_ip(target_name.as_str())
                .await
                .map_err(|err| DnsError::LookupFailed { cause: err })?;

            for ip in lookup.iter() {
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
        let lookup = resolver
            .lookup_ip(domain)
            .await
            .map_err(|err| DnsError::LookupFailed { cause: err })?;

        let mut targets = Vec::new();

        for ip in lookup.iter() {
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
    use std::net::{IpAddr, Ipv4Addr};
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

    /// A name server that knows one SRV record and the A record it points to, and the resolver that
    /// asks it.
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
                let data = match kind {
                    TYPE_A if question.starts_with(&name("lobby.example.net")) => {
                        Some(vec![203, 0, 113, 10])
                    }
                    TYPE_SRV if question.starts_with(&name("_minecraft._tcp.example.net")) => {
                        // Priority 1, weight 5, port 25566.
                        let mut data = vec![0, 1, 0, 5, 0x63, 0xDE];
                        data.extend(name("lobby.example.net"));
                        Some(data)
                    }
                    _ => None,
                };

                let mut answer = query[..2].to_vec();
                answer.extend([0x81, 0x80, 0, 1, 0, data.is_some().into(), 0, 0, 0, 0]);
                answer.extend(question);
                if let Some(data) = data {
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
    async fn a_refresh_interval_of_zero_is_an_error_and_no_panic() {
        let adapter = DnsDiscoveryAdapter::new("example.net".to_owned(), 0, RecordType::Srv).await;
        assert!(matches!(adapter, Err(DnsError::InvalidRefreshInterval)));
    }
}
