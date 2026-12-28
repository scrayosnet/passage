use crate::DnsError;
use hickory_resolver::config::{ResolverConfig, ResolverOpts};
use hickory_resolver::net::NetError;
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::proto::op::Query;
use hickory_resolver::proto::rr::RData::SRV;
use hickory_resolver::proto::rr::{Name, RData, RecordType as DnsType};
use hickory_resolver::system_conf::read_system_conf;
use hickory_resolver::{Hosts, Resolver};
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

/// Looks names up in the search domains of the host. The resolver can do so itself, but it only tells
/// how the last lookup went, so a name server that fails could look like a name without records.
struct SearchResolver {
    resolver: Resolver<TokioRuntimeProvider>,
    /// The domains that are appended to a name that is not fully qualified, in this order.
    search: Vec<Name>,
    /// The hosts file. The resolver reads it too, but only for the name it is asked for.
    hosts: Hosts,
}

impl SearchResolver {
    /// Uses the name servers and search domains of the host, which is what knows internal names.
    fn from_host() -> Result<Self, NetError> {
        let (config, options) = read_system_conf()?;
        Self::new(config, options)
    }

    fn new(config: ResolverConfig, options: ResolverOpts) -> Result<Self, NetError> {
        // The domain of the host is often one of its search domains as well.
        let mut search = Vec::new();
        for domain in config.domain().into_iter().chain(config.search()) {
            if !search.contains(domain) {
                search.push(domain.clone());
            }
        }
        let resolver = Resolver::builder_with_config(config, TokioRuntimeProvider::default())
            .with_options(options)
            .build()?;
        Ok(Self {
            resolver,
            search,
            hosts: Hosts::from_system().unwrap_or_default(),
        })
    }

    /// The fully qualified names that `name` may stand for, in the order they are tried.
    fn candidates(&self, name: &str) -> Result<Vec<Name>, NetError> {
        let name = Name::from_utf8(name)?;
        if name.is_fqdn() {
            return Ok(vec![name]);
        }
        let mut absolute = name.clone();
        absolute.set_fqdn(true);

        // A domain that makes the name too long cannot have it.
        let searched = self.search.iter();
        let mut names: Vec<Name> = searched
            .filter_map(|domain| name.clone().append_domain(domain).ok())
            .collect();
        let absolute_first =
            usize::from(name.num_labels()) > self.resolver.options().ndots || name.is_localhost();
        names.insert(if absolute_first { 0 } else { names.len() }, absolute);
        Ok(names)
    }

    /// The records of the `types` that the first name with any has. None at all is an empty list and
    /// not an error, so that targets go away with their records.
    ///
    /// A failure ends the search, because a later name may belong to somebody else, such as a wildcard
    /// in a search domain or a public domain. The name as it is written wins if the hosts file has it.
    async fn lookup(&self, name: &str, types: &[DnsType]) -> Result<Vec<RData>, DnsError> {
        let failed = |cause| DnsError::LookupFailed { cause };
        let written = Name::from_utf8(name).map_err(|err| failed(err.into()))?;
        let known: Vec<RData> = types
            .iter()
            .filter_map(|kind| {
                let query = Query::query(written.clone(), *kind);
                self.hosts.lookup_static_host(&query)
            })
            .flat_map(|lookup| lookup.answers().to_vec())
            .map(|record| record.data)
            .collect();
        if !known.is_empty() {
            return Ok(known);
        }

        for name in self.candidates(name).map_err(failed)? {
            let mut records = Vec::new();
            let mut failure = None;
            for kind in types {
                match self.resolver.lookup(name.clone(), *kind).await {
                    Ok(lookup) => {
                        let answers = lookup.answers().iter().map(|record| &record.data);
                        records.extend(answers.filter(|data| data.record_type() == *kind).cloned());
                    }
                    Err(err) if err.is_no_records_found() => {}
                    Err(err) => failure = Some(failed(err)),
                }
            }
            if !records.is_empty() {
                return Ok(records);
            }
            if let Some(failure) = failure {
                return Err(failure);
            }
        }
        Ok(Vec::new())
    }

    /// Resolves `name` to its addresses. IPv4 comes first, because every player can reach it.
    async fn lookup_ips(&self, name: &str) -> Result<Vec<IpAddr>, DnsError> {
        if let Ok(ip) = name.parse() {
            return Ok(vec![ip]);
        }
        let records = self.lookup(name, &[DnsType::A, DnsType::AAAA]).await?;
        Ok(records.iter().filter_map(RData::ip_addr).collect())
    }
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
        let resolver =
            SearchResolver::from_host().map_err(|err| DnsError::BuildFailed { cause: err })?;
        Self::with_resolver(resolver, domain, refresh_duration, record_type)
    }

    /// Creates the adapter on top of an existing `resolver`.
    fn with_resolver(
        resolver: SearchResolver,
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
                    RecordType::Srv => {
                        let known = _inner.read().await.clone();
                        Self::query_srv(&resolver, &_domain, &known).await
                    }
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

    /// Queries SRV records and returns targets. A record whose target cannot be resolved keeps the
    /// addresses it has in `known`, and is only an error if no target is left.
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
        resolver: &SearchResolver,
        domain: &str,
        known: &[Target],
    ) -> Result<Vec<Target>, DnsError> {
        let mut targets = Vec::new();
        let mut failure = None;

        for record in resolver.lookup(domain, &[DnsType::SRV]).await? {
            let SRV(srv) = record else { continue };
            let target_name = srv.target.to_utf8();
            let port = srv.port;
            let identifier = format!("{}:{}", target_name, port);

            // Resolve the target hostname to IP addresses
            let ips = match resolver.lookup_ips(&target_name).await {
                Ok(ips) => ips,
                Err(err) => {
                    warn!(err = %err, target = %target_name, "failed to resolve an SRV target");
                    failure = Some(err);
                    let known = known.iter().filter(|known| known.identifier == identifier);
                    let mut ips: Vec<_> = known.map(|known| known.address.ip()).collect();
                    // Several records may name the same target.
                    ips.sort_unstable();
                    ips.dedup();
                    ips
                }
            };

            for ip in ips {
                let address = SocketAddr::new(ip, port);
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
        resolver: &SearchResolver,
        domain: &str,
        port: u16,
    ) -> Result<Vec<Target>, DnsError> {
        let mut targets = Vec::new();

        for ip in resolver.lookup_ips(domain).await? {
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
    use hickory_resolver::config::{ConnectionConfig, NameServerConfig};
    use std::net::Ipv4Addr;
    use tokio::net::UdpSocket;

    const TYPE_A: u16 = 1;
    const TYPE_SRV: u16 = 33;

    const NO_ERROR: u8 = 0;
    const SERVER_FAILURE: u8 = 2;
    const NO_SUCH_NAME: u8 = 3;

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
    async fn resolver() -> SearchResolver {
        searching_resolver(|name, kind| match (name, kind) {
            ("broken.example.net", _) => (SERVER_FAILURE, vec![]),
            ("lobby.example.net", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 10]]),
            ("lobby.example.net", _) => (NO_ERROR, vec![]),
            ("_minecraft._tcp.example.net", TYPE_SRV) => (NO_ERROR, vec![srv("lobby.example.net")]),
            ("_partly._tcp.example.net", TYPE_SRV) => (
                NO_ERROR,
                vec![
                    srv("broken.example.net"),
                    srv("gone.example.net"),
                    srv("lobby.example.net"),
                ],
            ),
            ("_broken._tcp.example.net", TYPE_SRV) => (NO_ERROR, vec![srv("broken.example.net")]),
            _ => (NO_SUCH_NAME, vec![]),
        })
        .await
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
        let targets =
            DnsDiscoveryAdapter::query_srv(&resolver, "_gone._tcp.example.net", &[]).await;
        assert_eq!(targets.expect("is no error").len(), 0);
        let targets = DnsDiscoveryAdapter::query_a(&resolver, "gone.example.net", 25_565).await;
        assert_eq!(targets.expect("is no error").len(), 0);
        DnsDiscoveryAdapter::query_a(&resolver, "broken.example.net", 25_565)
            .await
            .expect_err("the server failed");
        DnsDiscoveryAdapter::query_srv(&resolver, "_broken._tcp.example.net", &[])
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
        let (config, options) = read_system_conf().expect("reads");
        let resolver = SearchResolver::from_host().expect("builds");
        assert!(!config.name_servers().is_empty());
        assert_eq!(resolver.resolver.options().ndots, options.ndots);
        assert!(
            config
                .search()
                .iter()
                .all(|domain| resolver.search.contains(domain))
        );
    }

    #[tokio::test]
    async fn search_domains_are_tried_in_the_order_of_the_host() {
        let names = async |ndots, name| {
            let mut config = ResolverConfig::from_name_servers(vec![]);
            config.add_search("ns.svc.cluster.local.".parse().expect("a name"));
            config.add_search("cluster.local.".parse().expect("a name"));
            let mut options = ResolverOpts::default();
            options.ndots = ndots;
            let resolver = SearchResolver::new(config, options).expect("a resolver");
            let names = resolver.candidates(name).expect("a name");
            names.iter().map(Name::to_utf8).collect::<Vec<_>>()
        };
        assert_eq!(names(5, "mc.example.net.").await, ["mc.example.net."]);
        assert_eq!(
            names(5, "lobby").await,
            [
                "lobby.ns.svc.cluster.local.",
                "lobby.cluster.local.",
                "lobby."
            ]
        );
        assert_eq!(
            names(1, "mc.example.net").await,
            [
                "mc.example.net.",
                "mc.example.net.ns.svc.cluster.local.",
                "mc.example.net.cluster.local."
            ]
        );
    }

    #[tokio::test]
    async fn an_address_and_a_name_in_a_search_domain_are_resolved() {
        let resolver = searching_resolver(|name, kind| match (name, kind) {
            ("lobby.corp.example", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 10]]),
            _ => (NO_SUCH_NAME, vec![]),
        })
        .await;
        for name in ["lobby", "203.0.113.10"] {
            let ips = resolver.lookup_ips(name).await.expect("resolves");
            assert_eq!(ips, [IpAddr::from([203, 0, 113, 10])]);
        }
    }

    #[tokio::test]
    async fn a_refresh_interval_of_zero_is_an_error_and_no_panic() {
        let adapter = DnsDiscoveryAdapter::new("example.net".to_owned(), 0, RecordType::Srv).await;
        assert!(matches!(adapter, Err(DnsError::InvalidRefreshInterval)));
    }

    /// A name server that answers each question with the code and the records of `answer`, without
    /// letting anyone cache them, and a resolver with the search domain `corp.example` that asks it.
    async fn searching_resolver(
        answer: impl Fn(&str, u16) -> (u8, Vec<Vec<u8>>) + Send + 'static,
    ) -> SearchResolver {
        searching_resolver_of("corp.example.", ResolverOpts::default(), answer).await
    }

    /// The same, for a host with the search domain `search` and the `options`.
    async fn searching_resolver_of(
        search: &str,
        options: ResolverOpts,
        answer: impl Fn(&str, u16) -> (u8, Vec<Vec<u8>>) + Send + 'static,
    ) -> SearchResolver {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("binds");
        let port = socket.local_addr().expect("an address").port();
        tokio::spawn(async move {
            let mut query = [0u8; 512];
            loop {
                let (_, peer) = socket.recv_from(&mut query).await.expect("reads");
                let (mut labels, mut at) = (Vec::new(), 12);
                while query[at] != 0 {
                    let end = at + 1 + usize::from(query[at]);
                    labels.push(String::from_utf8_lossy(&query[at + 1..end]).to_lowercase());
                    at = end;
                }
                let kind = u16::from_be_bytes([query[at + 1], query[at + 2]]);
                let (code, records) = answer(&labels.join("."), kind);

                let mut reply = query[..2].to_vec();
                reply.extend([0x81, 0x80 | code, 0, 1, 0, records.len() as u8, 0, 0, 0, 0]);
                reply.extend(&query[12..at + 5]);
                for data in records {
                    reply.extend([0xC0, 12]);
                    reply.extend(kind.to_be_bytes());
                    reply.extend([0, 1, 0, 0, 0, 0]);
                    reply.extend((data.len() as u16).to_be_bytes());
                    reply.extend(data);
                }
                socket.send_to(&reply, peer).await.expect("writes");
            }
        });

        let mut connection = ConnectionConfig::udp();
        connection.port = port;
        let mut server = NameServerConfig::udp(IpAddr::V4(Ipv4Addr::LOCALHOST));
        server.connections = vec![connection];
        let mut config = ResolverConfig::from_name_servers(vec![server]);
        config.set_domain(search.parse().expect("a name"));
        SearchResolver::new(config, options).expect("a resolver")
    }

    /// The identifiers an adapter knows before and after its name server starts to fail.
    async fn before_and_after_a_failure(
        domain: &str,
        record_type: RecordType,
        answer: impl Fn(&str, u16, bool) -> (u8, Vec<Vec<u8>>) + Send + 'static,
    ) -> [Vec<String>; 2] {
        let failing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let state = Arc::clone(&failing);
        let resolver = searching_resolver(move |name, kind| {
            answer(name, kind, state.load(std::sync::atomic::Ordering::SeqCst))
        })
        .await;
        let adapter =
            DnsDiscoveryAdapter::with_resolver(resolver, domain.to_owned(), 1, record_type)
                .expect("an adapter");
        let known = async || {
            let targets = adapter.discover(&Client::default()).await;
            let targets = targets.expect("the adapter does not fail").into_iter();
            targets.map(|target| target.identifier).collect::<Vec<_>>()
        };
        tokio::time::sleep(Duration::from_millis(500)).await;
        let before = known().await;
        failing.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        [before, known().await]
    }

    #[tokio::test]
    async fn a_search_domain_does_not_hide_a_failure_of_the_a_lookup() {
        let [before, after] = before_and_after_a_failure(
            "lobby.example.net",
            RecordType::A { port: 25_565 },
            |name, kind, failing| match (name, kind) {
                ("lobby.example.net", _) if failing => (SERVER_FAILURE, vec![]),
                ("lobby.example.net", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 10]]),
                ("lobby.example.net", _) => (NO_ERROR, vec![]),
                _ => (NO_SUCH_NAME, vec![]),
            },
        )
        .await;
        assert_eq!(before, ["lobby.example.net:25565"]);
        assert_eq!(after, before, "a failure keeps the last known targets");
    }

    #[tokio::test]
    async fn a_wildcard_in_a_search_domain_does_not_replace_targets_during_a_failure() {
        let resolver = searching_resolver(|name, kind| match (name, kind) {
            ("lobby.example.net", _) => (SERVER_FAILURE, vec![]),
            (name, TYPE_A) if name.ends_with(".corp.example") => {
                (NO_ERROR, vec![vec![198, 51, 100, 66]])
            }
            _ => (NO_SUCH_NAME, vec![]),
        })
        .await;
        let targets = DnsDiscoveryAdapter::query_a(&resolver, "lobby.example.net", 25_565).await;
        assert!(targets.is_err(), "{targets:?}");
    }

    #[tokio::test]
    async fn a_trailing_dot_skips_a_search_domain_that_fails() {
        let resolver = searching_resolver(|name, kind| match (name, kind) {
            ("lobby", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 10]]),
            ("lobby", _) => (NO_ERROR, vec![]),
            _ => (SERVER_FAILURE, vec![]),
        })
        .await;
        let ips = resolver.lookup_ips("lobby.").await.expect("resolves");
        assert_eq!(ips, [IpAddr::from([203, 0, 113, 10])]);
        let failed = resolver.lookup_ips("lobby").await;
        assert!(failed.is_err(), "{failed:?}");
    }

    #[tokio::test]
    async fn a_public_domain_does_not_replace_targets_while_a_search_domain_fails() {
        // In Kubernetes, `lobby.dev` is the service `lobby` of the namespace `dev` first of all, but
        // `.dev` is a public top-level domain as well.
        let failing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let state = Arc::clone(&failing);
        let mut options = ResolverOpts::default();
        options.ndots = 5;
        let resolver = searching_resolver_of("svc.cluster.local.", options, move |name, kind| {
            let failing = state.load(std::sync::atomic::Ordering::SeqCst);
            match (name, kind) {
                ("lobby.dev.svc.cluster.local", _) if failing => (SERVER_FAILURE, vec![]),
                ("lobby.dev.svc.cluster.local", TYPE_A) => (NO_ERROR, vec![vec![10, 96, 0, 10]]),
                ("lobby.dev", TYPE_A) => (NO_ERROR, vec![vec![198, 51, 100, 66]]),
                _ => (NO_ERROR, vec![]),
            }
        })
        .await;
        let record_type = RecordType::A { port: 25_565 };
        let adapter =
            DnsDiscoveryAdapter::with_resolver(resolver, "lobby.dev".to_owned(), 1, record_type)
                .expect("an adapter");
        let known = async || {
            let targets = adapter.discover(&Client::default()).await;
            let targets = targets.expect("the adapter does not fail").into_iter();
            targets
                .map(|target| target.address.to_string())
                .collect::<Vec<_>>()
        };

        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(known().await, ["10.96.0.10:25565"]);
        failing.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        assert_eq!(
            known().await,
            ["10.96.0.10:25565"],
            "a failure keeps the last known targets"
        );
    }

    #[tokio::test]
    async fn the_hosts_file_wins_over_a_search_domain() {
        let mut resolver = searching_resolver(|name, kind| match (name, kind) {
            ("lobby.corp.example", TYPE_A) => (NO_ERROR, vec![vec![198, 51, 100, 66]]),
            _ => (NO_SUCH_NAME, vec![]),
        })
        .await;
        resolver
            .hosts
            .read_hosts_conf(&b"10.0.0.5 lobby\n"[..])
            .expect("a hosts file");
        let ips = resolver.lookup_ips("lobby").await.expect("resolves");
        assert_eq!(ips, [IpAddr::from([10, 0, 0, 5])]);
    }

    #[tokio::test]
    async fn a_search_domain_does_not_hide_a_failure_of_the_srv_lookup() {
        let [before, after] = before_and_after_a_failure(
            "_minecraft._tcp.example.net",
            RecordType::Srv,
            |name, kind, failing| match (name, kind) {
                ("_minecraft._tcp.example.net", _) if failing => (SERVER_FAILURE, vec![]),
                ("_minecraft._tcp.example.net", TYPE_SRV) => {
                    (NO_ERROR, vec![srv("lobby.example.net")])
                }
                ("lobby.example.net", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 10]]),
                ("lobby.example.net", _) => (NO_ERROR, vec![]),
                _ => (NO_SUCH_NAME, vec![]),
            },
        )
        .await;
        assert_eq!(before.len(), 1);
        assert_eq!(after, before, "a failure keeps the last known targets");
    }

    #[tokio::test]
    async fn a_missing_a_record_does_not_hide_a_failure_of_the_aaaa_lookup() {
        // The name ends with a dot, so no search domain is involved.
        let [before, after] = before_and_after_a_failure(
            "lobby.example.net.",
            RecordType::A { port: 25_565 },
            |_, kind, failing| match kind {
                TYPE_A => (NO_ERROR, vec![]),
                _ if failing => (SERVER_FAILURE, vec![]),
                _ => (
                    NO_ERROR,
                    vec![Ipv4Addr::LOCALHOST.to_ipv6_mapped().octets().to_vec()],
                ),
            },
        )
        .await;
        assert_eq!(before.len(), 1);
        assert_eq!(after, before, "a failure keeps the last known targets");
    }

    #[tokio::test]
    async fn ipv4_addresses_come_first() {
        let ipv6 = Ipv4Addr::LOCALHOST.to_ipv6_mapped();
        let resolver = searching_resolver(move |_, kind| match kind {
            TYPE_A => (NO_ERROR, vec![vec![203, 0, 113, 10]]),
            _ => (NO_ERROR, vec![ipv6.octets().to_vec()]),
        })
        .await;
        let ips = resolver.lookup_ips("lobby.example.net").await;
        assert_eq!(
            ips.expect("resolves"),
            [IpAddr::from([203, 0, 113, 10]), IpAddr::from(ipv6)],
        );
    }

    #[tokio::test]
    async fn records_with_the_same_target_do_not_multiply_it_during_a_failure() {
        let [before, after] = before_and_after_a_failure(
            "_minecraft._tcp.example.net",
            RecordType::Srv,
            |name, kind, failing| match (name, kind) {
                ("_minecraft._tcp.example.net", TYPE_SRV) => (
                    NO_ERROR,
                    vec![srv("lobby.example.net"), srv("lobby.example.net")],
                ),
                ("lobby.example.net", _) if failing => (SERVER_FAILURE, vec![]),
                ("lobby.example.net", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 1]]),
                ("lobby.example.net", _) => (NO_ERROR, vec![]),
                _ => (NO_SUCH_NAME, vec![]),
            },
        )
        .await;
        assert_eq!(before.len(), 2);
        assert_eq!(after, before);
    }

    #[tokio::test]
    async fn a_failed_lookup_does_not_drop_a_known_srv_target() {
        let [before, after] = before_and_after_a_failure(
            "_minecraft._tcp.example.net",
            RecordType::Srv,
            |name, kind, failing| match (name, kind) {
                ("_minecraft._tcp.example.net", TYPE_SRV) => (
                    NO_ERROR,
                    vec![srv("lobby-1.example.net"), srv("lobby-2.example.net")],
                ),
                ("lobby-2.example.net", _) if failing => (SERVER_FAILURE, vec![]),
                ("lobby-1.example.net", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 1]]),
                ("lobby-2.example.net", TYPE_A) => (NO_ERROR, vec![vec![203, 0, 113, 2]]),
                ("lobby-1.example.net" | "lobby-2.example.net", _) => (NO_ERROR, vec![]),
                _ => (NO_SUCH_NAME, vec![]),
            },
        )
        .await;
        assert_eq!(before.len(), 2);
        assert_eq!(after, before, "lobby-2 never went away");
    }
}
