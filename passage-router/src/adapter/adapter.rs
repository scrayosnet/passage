use crate::cookie::AuthScope;
use passage_adapters::authentication::{Profile, SessionProof};
use passage_adapters::{
    AuthenticationAdapter, Client, DiscoveryActionAdapter, LocalizationAdapter, Player, Result,
    ServerStatus, StatusAdapter, Target, reject_reason,
};
use regex::Regex;
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

/// A shared, immutable slice of routes. The inner `Arc` allows individual routes to be cloned
/// cheaply across connections.
pub type Routes<Stat, Disc, Auth, Loca> = Arc<[Arc<Route<Stat, Disc, Auth, Loca>>]>;

/// A virtual-host routing rule that ties a hostname regex to a set of adapters.
///
/// Incoming connections are matched against [`Route::hostname`]; the first matching route is
/// selected. The route then acts as the single adapter entry-point for the connection, delegating
/// to each inner adapter in turn.
#[derive(Clone, Debug)]
pub struct Route<Stat, Disc, Auth, Loca> {
    /// Regular expression matched against the server address the client sent in the handshake.
    pub hostname: Regex,
    /// Adapter used to answer status ping requests for this route.
    pub status: Stat,
    /// Adapter pipeline used to discover and select a backend target for this route.
    pub discovery: Disc,
    /// Adapter used to authenticate the connecting player for this route.
    pub authentication: Auth,
    /// Names what [`Route::authentication`] vouches for. An auth cookie only skips the
    /// authentication of routes with the scope it was issued under.
    pub authentication_scope: AuthScope,
    /// Adapter used to resolve localised messages for this route.
    pub localization: Loca,
}

impl<Stat, Disc, Auth, Loca> Route<Stat, Disc, Auth, Loca>
where
    Stat: StatusAdapter,
    Disc: DiscoveryActionAdapter,
    Auth: AuthenticationAdapter,
    Loca: LocalizationAdapter,
{
    /// Runs the full discovery pipeline and returns the single selected [`Target`].
    ///
    /// The first target of the resulting list is selected, matching the priority semantics of
    /// [`Target::priority`] where lower values are preferred. Discovery actions are therefore
    /// expected to order their most preferred target first.
    ///
    /// Returns `Err` if the pipeline produces no candidates.
    pub async fn select(&self, client: &Client, player: &Player) -> Result<Target> {
        let mut targets = Vec::new();
        self.discovery.apply(client, player, &mut targets).await?;
        targets
            .into_iter()
            .next()
            .ok_or_else(|| reject_reason("adapters", "disconnect_no_target"))
    }
}

impl<Stat, Disc, Auth, Loca> Display for Route<Stat, Disc, Auth, Loca>
where
    Stat: Debug,
    Disc: Debug,
    Auth: Debug,
    Loca: Debug,
{
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Route")
            .field("hostname", &self.hostname)
            .field("status_adapter", &self.status)
            .field("discovery_adapter", &self.discovery)
            .field("authentication_adapter", &self.authentication)
            .field("localization_adapter", &self.localization)
            .finish()
    }
}

impl<Stat, Disc, Auth, Loca> StatusAdapter for Route<Stat, Disc, Auth, Loca>
where
    Stat: StatusAdapter,
    Disc: DiscoveryActionAdapter,
    Auth: AuthenticationAdapter,
    Loca: LocalizationAdapter,
{
    async fn status(&self, client: &Client) -> Result<Option<ServerStatus>> {
        self.status.status(client).await
    }
}

impl<Stat, Disc, Auth, Loca> DiscoveryActionAdapter for Route<Stat, Disc, Auth, Loca>
where
    Stat: StatusAdapter,
    Disc: DiscoveryActionAdapter,
    Auth: AuthenticationAdapter,
    Loca: LocalizationAdapter,
{
    async fn apply(
        &self,
        client: &Client,
        player: &Player,
        targets: &mut Vec<Target>,
    ) -> Result<()> {
        self.discovery.apply(client, player, targets).await
    }
}

impl<Stat, Disc, Auth, Loca> AuthenticationAdapter for Route<Stat, Disc, Auth, Loca>
where
    Stat: StatusAdapter,
    Disc: DiscoveryActionAdapter,
    Auth: AuthenticationAdapter,
    Loca: LocalizationAdapter,
{
    async fn authenticate(
        &self,
        client: &Client,
        player: &Player,
        proof: &SessionProof<'_>,
    ) -> Result<Profile> {
        self.authentication
            .authenticate(client, player, proof)
            .await
    }
}

impl<Stat, Disc, Auth, Loca> LocalizationAdapter for Route<Stat, Disc, Auth, Loca>
where
    Stat: StatusAdapter,
    Disc: DiscoveryActionAdapter,
    Auth: AuthenticationAdapter,
    Loca: LocalizationAdapter,
{
    async fn localize(
        &self,
        locale: Option<&str>,
        key: &str,
        params: &[(&'static str, String)],
    ) -> Result<String> {
        self.localization.localize(locale, key, params).await
    }
}
