use crate::endpoint;
use crate::proto::authentication_client::AuthenticationClient;
use crate::proto::{AuthenticationRequest, authentication_response};
use passage_adapters::authentication::{AuthenticationAdapter, Profile, SessionProof};
use passage_adapters::{AdapterError, Client, Player, metrics, reject, reject_reason};
use std::fmt::{Debug, Formatter};
use tokio::time::Instant;
use tonic::transport::Channel;
use tracing::{debug, instrument};

/// The name of the adapter. It is primarily used for logging and metrics.
const ADAPTER_TYPE: &str = "grpc_authentication_adapter";

/// The fully qualified gRPC service this adapter calls, as
/// [`rpc.service`](https://opentelemetry.io/docs/specs/semconv/rpc/rpc-spans/) wants it.
const RPC_SERVICE: &str = "scrayosnet.passage.adapter.Authentication";

/// Authentication adapter that delegates player validation to an external gRPC service.
///
/// The service receives the full encryption handshake material and returns either a player profile
/// or a rejection reason.
pub struct GrpcAuthenticationAdapter {
    /// The client by which requests are made.
    client: AuthenticationClient<Channel>,
}

impl Debug for GrpcAuthenticationAdapter {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", ADAPTER_TYPE)
    }
}

impl GrpcAuthenticationAdapter {
    /// Connects to the gRPC service at `address` and returns an initialized adapter.
    pub async fn new<D>(address: D) -> Result<Self, AdapterError>
    where
        D: TryInto<tonic::transport::Endpoint>,
        D::Error: Into<tonic::codegen::StdError>,
    {
        Ok(Self {
            client: AuthenticationClient::connect(endpoint(ADAPTER_TYPE, address)?)
                .await
                .map_err(|err| AdapterError::FailedInitialization {
                    adapter_type: ADAPTER_TYPE,
                    cause: err.into(),
                })?,
        })
    }

    async fn authenticate(
        &self,
        client: &Client,
        player: &Player,
        proof: &SessionProof<'_>,
    ) -> Result<Profile, AdapterError> {
        let (shared_secret, encoded_public, server_hash) = match proof {
            SessionProof::Rsa {
                shared_secret,
                encoded_public,
            } => (
                shared_secret.to_vec(),
                encoded_public.to_vec(),
                String::new(),
            ),
            SessionProof::KeyExchange { server_hash } => {
                (Vec::new(), Vec::new(), (*server_hash).to_owned())
            }
        };
        let request = tonic::Request::new(AuthenticationRequest {
            client: Some(client.clone().into()),
            player: Some(player.clone().into()),
            shared_secret,
            encoded_public,
            server_hash,
        });
        let response = self
            .client
            .clone()
            .authenticate(request)
            .await
            .map_err(|err| AdapterError::FailedFetch {
                adapter_type: ADAPTER_TYPE,
                cause: err.into(),
            })?;
        match response.into_inner().reason {
            None => Err(reject(ADAPTER_TYPE)),
            Some(authentication_response::Reason::Key(key)) => {
                Err(reject_reason(ADAPTER_TYPE, key))
            }
            Some(authentication_response::Reason::Profile(profile)) => Ok(profile.try_into()?),
        }
    }
}

impl AuthenticationAdapter for GrpcAuthenticationAdapter {
    #[instrument(
        level = "info",
        name = "authenticate",
        skip_all,
        fields(
            otel.kind = "client",
            otel.name = "scrayosnet.passage.adapter.Authentication/Authenticate",
            rpc.system = "grpc",
            rpc.service = RPC_SERVICE,
            rpc.method = "Authenticate",
            adapter = ADAPTER_TYPE,
        ),
    )]
    async fn authenticate(
        &self,
        client: &Client,
        player: &Player,
        proof: &SessionProof<'_>,
    ) -> Result<Profile, AdapterError> {
        let start = Instant::now();
        let profile = self.authenticate(client, player, proof).await;
        metrics::adapter_duration::record(ADAPTER_TYPE, start);
        if let Err(err) = &profile {
            debug!(err = %err, "the authentication service did not return a profile");
        }
        profile
    }
}
