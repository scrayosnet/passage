use crate::template::{Template, TemplateValues};
use crate::{AgonesError, GameServerAllocation, GameServerAllocationSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::{Api, Client};
use opentelemetry::trace::TraceContextExt;
use passage_adapters::backoff::ExponentialBackoff;
use passage_adapters::discovery::DiscoveryAdapter;
use passage_adapters::{AdapterError, Target, metrics};
use serde_json::Value;
use std::fmt::{Debug, Formatter};
use std::net::IpAddr;
use tokio::time::Instant;
use tracing::{Span, debug, field, instrument, trace, warn};
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// The name of the adapter. It is primarily used for logging and metrics.
const ADAPTER_TYPE: &str = "agones_discovery_adapter";

/// Configuration for [`AgonesDiscoveryAdapter`].
#[derive(Debug, Clone, Default)]
pub struct AgonesDiscoveryAdapterConfig {
    /// Kubernetes namespace to search for `GameServer` resources. `None` searches all namespaces.
    pub namespace: Option<String>,
    /// Ordered list of `GameServerAllocation` selector templates used to find an eligible server.
    pub selectors: Vec<Template>,
    /// Priority list that influences allocation order within matching selectors.
    pub priorities: Vec<Template>,
    /// Agones scheduling strategy (`"Packed"` or `"Distributed"`).
    pub scheduling: Option<String>,
    /// Optional metadata template injected into the allocation request.
    pub metadata: Option<Template>,
    /// Back-off strategy for retrying unallocated responses.
    pub backoff: ExponentialBackoff,
}

/// Discovery adapter that allocates a `GameServer` from an [Agones](https://agones.dev) fleet.
///
/// Each call to [`DiscoveryAdapter::discover`] submits a `GameServerAllocation` to the Kubernetes
/// API. If the allocation returns `"UnAllocated"` or the API is overloaded, the adapter retries
/// according to the configured [`ExponentialBackoff`] strategy.
#[derive(Clone)]
pub struct AgonesDiscoveryAdapter {
    config: AgonesDiscoveryAdapterConfig,
    api: Api<GameServerAllocation>,
}

impl Debug for AgonesDiscoveryAdapter {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "AgonesDiscoveryAdapter")
    }
}

impl AgonesDiscoveryAdapter {
    /// Creates a new adapter using the default in-cluster Kubernetes configuration.
    pub async fn new(config: AgonesDiscoveryAdapterConfig) -> Result<Self, AdapterError> {
        let kube_config = kube::Config::infer()
            .await
            .map_err(|err| failed_initialization(err.into()))?;
        Self::new_with_config(kube_config, config)
    }

    /// Creates a new adapter that connects to Kubernetes as `kube_config` says, except that failed
    /// requests are only repeated by the adapter itself.
    pub fn new_with_config(
        mut kube_config: kube::Config,
        config: AgonesDiscoveryAdapterConfig,
    ) -> Result<Self, AdapterError> {
        // The client would repeat failed requests up to 15 times, even if a server may already have
        // been allocated.
        kube_config.default_retry = false;
        let client =
            Client::try_from(kube_config).map_err(|err| failed_initialization(err.into()))?;

        // Build the client with the optional namespace.
        let api: Api<GameServerAllocation> = if let Some(namespace) = &config.namespace {
            Api::namespaced(client, namespace)
        } else {
            Api::all(client)
        };

        Ok(Self { config, api })
    }

    /// Submits a `GameServerAllocation` and returns the resulting [`Target`], retrying on
    /// `"UnAllocated"` responses up to the configured back-off limit.
    ///
    /// Returns `Ok(None)` if no server could be allocated within the attempt budget.
    #[instrument(
        level = "info",
        skip_all,
        fields(
            otel.kind = "client",
            adapter = ADAPTER_TYPE,
            k8s.namespace.name = self.config.namespace.as_deref(),
            attempts = field::Empty,
            target = field::Empty,
        ),
    )]
    pub async fn allocate(
        &self,
        client: &passage_adapters::Client,
    ) -> Result<Option<Target>, AdapterError> {
        // Build the allocation request.
        let trace_id = Span::current()
            .context()
            .span()
            .span_context()
            .trace_id()
            .to_string();
        #[rustfmt::skip]
        let template_values = TemplateValues::from([
            ("{{ .Client.ProtocolVersion }}".to_string(), Value::String(client.protocol_version.to_string())),
            ("{{ .Client.ServerAddress }}".to_string(), Value::String(client.server_address.to_string())),
            ("{{ .Client.ServerAddressQuery }}".to_string(), Value::String(client.server_address_query.to_string())),
            ("{{ .Client.ServerPort }}".to_string(), Value::String(client.server_port.to_string())),
            ("{{ .Client.Address }}".to_string(), Value::String(client.address.to_string())),
            ("{{ .Request.TraceId }}".to_string(), Value::String(trace_id)),
        ]);
        let selectors = self
            .config
            .selectors
            .iter()
            .map(|selector| selector.template(&template_values))
            .collect();
        let priorities = self
            .config
            .priorities
            .iter()
            .map(|selector| selector.template(&template_values))
            .collect();
        let metadata = self
            .config
            .metadata
            .as_ref()
            .map(|selector| selector.template(&template_values));
        let allocation = GameServerAllocation {
            metadata: ObjectMeta::default(),
            spec: GameServerAllocationSpec {
                selectors: Some(selectors),
                priorities: Some(priorities),
                scheduling: self.config.scheduling.clone(),
                metadata,
            },
            status: None,
        };

        // Try to allocate a server with up to max attempts.
        let span = Span::current();
        for attempt in 1..(self.config.backoff.max_attempts + 1) {
            // Make the allocation request.
            span.record("attempts", attempt);
            trace!(attempt, "submitting a game server allocation");
            let result = self
                .api
                .create(&kube::api::PostParams::default(), &allocation)
                .await;
            let result = match result {
                Ok(result) => result,
                Err(err) if is_transient(&err) && attempt < self.config.backoff.max_attempts => {
                    warn!(err = %err, attempt, "agones allocation failed, retrying");
                    self.back_off(attempt).await;
                    continue;
                }
                Err(err) => {
                    return Err(AdapterError::FailedFetch {
                        adapter_type: ADAPTER_TYPE,
                        cause: Box::new(err),
                    });
                }
            };
            let Some(status) = &result.status else {
                warn!("agones allocation returned no allocation status");
                return Ok(None);
            };

            // Convert the allocation (if any) into a target.
            match status.state.as_deref() {
                Some("Allocated") => {
                    let target = resolve_address(result)
                        .await
                        .and_then(Target::try_from)
                        .map_err(|err| AdapterError::FailedParse {
                            adapter_type: ADAPTER_TYPE,
                            cause: Box::new(err),
                        })?;
                    span.record("target", field::display(&target.identifier));
                    debug!(
                        target = %target.identifier,
                        address = %target.address,
                        attempt,
                        "allocated a game server",
                    );
                    return Ok(Some(target));
                }
                Some("UnAllocated") => debug!("agones allocation returned unallocated, retrying"),
                state => warn!(state = ?state, "agones allocation returned unsupported state"),
            };

            // Wait for the next try.
            self.back_off(attempt).await;
        }

        warn!(
            attempts = self.config.backoff.max_attempts,
            "failed to allocate gameserver after max attempts"
        );
        Ok(None)
    }

    /// Waits before the attempt that follows `attempt`, unless that was the last one.
    async fn back_off(&self, attempt: u64) {
        if let Some(delay) = self.config.backoff.delay_after(attempt).await {
            trace!(?delay, "backing off before the next allocation attempt");
            tokio::time::sleep(delay).await;
        }
    }
}

/// The error for an adapter that cannot be created because of `cause`.
fn failed_initialization(cause: Box<dyn std::error::Error + Send + Sync>) -> AdapterError {
    AdapterError::FailedInitialization {
        adapter_type: ADAPTER_TYPE,
        cause,
    }
}

/// Whether the API server refused the request for a reason that may be gone in a moment: it has too
/// much to do, or it cannot reach Agones right now, for example because that restarts.
///
/// It also answers 503 if it lost the connection to Agones, so only the messages count that rule out
/// that Agones got the request. Other errors do not say whether a server has been allocated before the answer got lost. Another
/// attempt would allocate a second one, and nobody would ever join the first.
fn is_transient(err: &kube::Error) -> bool {
    let kube::Error::Api(status) = err else {
        return false;
    };
    let unreachable = ["service unavailable", "dial tcp"];
    match status.code {
        429 => true,
        503 => unreachable.iter().any(|text| status.message.contains(text)),
        _ => false,
    }
}

/// Replaces the hostname that some clusters report as the address of a server with its IP address.
/// IPv4 is preferred, because every player can reach it.
///
/// The hostname is only looked up if no external IP is reported, because it may resolve to a private
/// address inside the cluster, as on AWS.
async fn resolve_address(
    mut allocation: GameServerAllocation,
) -> Result<GameServerAllocation, AgonesError> {
    let identifier = allocation.metadata.name.clone().unwrap_or_default();
    let Some(status) = allocation.status.as_mut() else {
        return Ok(allocation);
    };
    let Some(address) = status
        .address
        .as_mut()
        .filter(|address| address.parse::<IpAddr>().is_err())
    else {
        return Ok(allocation);
    };

    let external = status.addresses.iter();
    let mut ips: Vec<IpAddr> = external
        .filter(|address| address.kind == "ExternalIP")
        .filter_map(|address| address.address.parse().ok())
        .collect();
    if ips.is_empty() {
        match tokio::net::lookup_host((address.as_str(), 0)).await {
            Ok(addresses) => ips.extend(addresses.map(|address| address.ip())),
            Err(err) => {
                debug!(err = %err, hostname = %address, "failed to look up a game server");
            }
        }
    }
    let ip = ips
        .iter()
        .find(|ip| ip.is_ipv4())
        .or(ips.first())
        .ok_or_else(|| AgonesError::UnresolvedHostname {
            identifier,
            hostname: address.clone(),
        })?;
    *address = ip.to_string();
    Ok(allocation)
}

impl DiscoveryAdapter for AgonesDiscoveryAdapter {
    async fn discover(
        &self,
        client: &passage_adapters::Client,
    ) -> passage_adapters::Result<Vec<Target>> {
        let start = Instant::now();
        let servers = self.allocate(client).await?.into_iter().collect();
        metrics::adapter_duration::record(ADAPTER_TYPE, start);
        Ok(servers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    /// The code of an answer that never arrives, because the connection ends without one.
    const LOST: u16 = 0;

    /// Serves `answers`, one per request, as the Kubernetes API would, and counts the requests.
    async fn adapter(answers: Vec<(u16, Value)>) -> (AgonesDiscoveryAdapter, JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("an address");
        let served = tokio::spawn(async move {
            let mut requests = 0;
            for (code, body) in answers {
                let (mut stream, _) = listener.accept().await.expect("accepts");
                requests += 1;
                let mut request = Vec::new();
                // The allocation ends with the only field after `priorities`.
                while !request.ends_with(b"}") {
                    let read = stream.read_buf(&mut request).await.expect("reads");
                    assert_ne!(read, 0, "the request is incomplete");
                }
                if code == LOST {
                    continue;
                }
                let body = match body {
                    Value::String(text) => text,
                    body => body.to_string(),
                };
                let answer = format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len(),
                );
                stream.write_all(answer.as_bytes()).await.expect("writes");
            }
            requests
        });

        let url = format!("http://{address}").parse().expect("a URL");
        let config = AgonesDiscoveryAdapterConfig {
            backoff: ExponentialBackoff {
                initial_secs: 0,
                max_attempts: 3,
                jitter: 0.0,
                ..ExponentialBackoff::default()
            },
            ..Default::default()
        };
        let adapter = AgonesDiscoveryAdapter::new_with_config(kube::Config::new(url), config)
            .expect("an adapter");
        (adapter, served)
    }

    fn allocated(address: &str) -> (u16, Value) {
        let body = json!({
            "apiVersion": "allocation.agones.dev/v1",
            "kind": "GameServerAllocation",
            "metadata": { "name": "lobby-1" },
            "spec": {},
            "status": {
                "state": "Allocated",
                "address": address,
                "ports": [{ "name": "game", "port": 7001 }],
            },
        });
        (201, body)
    }

    fn failure(code: u16) -> (u16, Value) {
        let body = json!({
            "apiVersion": "v1",
            "kind": "Status",
            "status": "Failure",
            "message": "no",
            "reason": "Unknown",
            "code": code,
        });
        (code, body)
    }

    /// The plain text with which the API server reports that it could not pass the request on.
    fn unreachable(message: &str) -> (u16, Value) {
        (503, Value::String(message.to_owned()))
    }

    /// Waits until all answers are given, and returns how many requests it took.
    async fn requests(served: JoinHandle<usize>) -> usize {
        tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .expect("every answer is asked for")
            .expect("no panic")
    }

    #[tokio::test]
    async fn a_hostname_is_resolved() {
        let (adapter, _served) = adapter(vec![allocated("localhost")]).await;
        let target = adapter
            .allocate(&passage_adapters::Client::default())
            .await
            .expect("allocates")
            .expect("a target");
        assert_eq!(target.address.to_string(), "127.0.0.1:7001");
    }

    #[tokio::test]
    async fn the_external_ip_wins_over_what_the_hostname_resolves_to_here() {
        // AWS resolves the public hostname of a node to its private address inside the network.
        let (code, mut body) = allocated("localhost");
        body["status"]["addresses"] = json!([
            { "type": "InternalIP", "address": "127.0.0.1" },
            { "type": "ExternalIP", "address": "203.0.113.10" },
            { "type": "ExternalDNS", "address": "localhost" },
        ]);
        let (adapter, _served) = adapter(vec![(code, body)]).await;
        let target = adapter
            .allocate(&passage_adapters::Client::default())
            .await
            .expect("allocates")
            .expect("a target");
        assert_eq!(target.address.to_string(), "203.0.113.10:7001");
    }

    #[tokio::test]
    async fn an_unknown_hostname_is_an_error() {
        let (adapter, _served) = adapter(vec![allocated("lobby.invalid")]).await;
        let result = adapter.allocate(&passage_adapters::Client::default()).await;
        assert!(
            matches!(result, Err(AdapterError::FailedParse { .. })),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn an_overloaded_api_is_asked_again() {
        let answers = vec![
            unreachable("service unavailable\n"),
            failure(429),
            allocated("203.0.113.10"),
        ];
        let (adapter, served) = adapter(answers).await;
        let target = adapter
            .allocate(&passage_adapters::Client::default())
            .await
            .expect("allocates");
        assert!(target.is_some());
        assert_eq!(requests(served).await, 3);
    }

    #[tokio::test]
    async fn an_api_that_stays_overloaded_is_an_error() {
        let (adapter, served) = adapter(vec![unreachable("dial tcp: connection refused"); 3]).await;
        let result = adapter.allocate(&passage_adapters::Client::default()).await;
        assert!(
            matches!(result, Err(AdapterError::FailedFetch { .. })),
            "{result:?}"
        );
        assert_eq!(requests(served).await, 3);
    }

    #[tokio::test]
    async fn other_errors_are_not_retried() {
        // A missing permission does not go away, and the rest may have allocated a server.
        let lost = (LOST, Value::Null);
        let errors = [403, 500, 502, 503, 504].map(failure);
        for error in errors.into_iter().chain([lost, unreachable("EOF")]) {
            let code = error.0;
            let (adapter, served) = adapter(vec![error, allocated("203.0.113.10")]).await;
            let result = adapter.allocate(&passage_adapters::Client::default()).await;
            assert!(result.is_err(), "{code}");
            // The second answer is still waiting for its request.
            assert!(!served.is_finished(), "{code}");
            served.abort();
        }
    }
}
