use crate::error::MissingFieldError;
use passage_adapters::{
    AdapterError, Client, Player, ServerPlayer, ServerPlayers, ServerStatus, ServerVersion,
};
use serde_json::value::RawValue;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

tonic::include_proto!("scrayosnet.passage.adapter");

impl From<&passage_adapters::Target> for Target {
    fn from(value: &passage_adapters::Target) -> Self {
        Self {
            identifier: value.identifier.clone(),
            address: Some(Address {
                hostname: value.address.ip().to_string(),
                port: u32::from(value.address.port()),
            }),
            meta: value
                .meta
                .iter()
                .map(|(k, v)| MetaEntry {
                    key: k.clone(),
                    value: v.clone(),
                })
                .collect(),
            priority: value.priority as u32,
        }
    }
}

impl TryFrom<Target> for passage_adapters::Target {
    type Error = AdapterError;

    fn try_from(value: Target) -> Result<Self, Self::Error> {
        let Some(raw_addr) = value.address.clone() else {
            return Err(AdapterError::FailedParse {
                adapter_type: "grpc",
                cause: Box::new(MissingFieldError { field: "address" }),
            });
        };
        let address = SocketAddr::from_str(&format!("{}:{}", raw_addr.hostname, raw_addr.port))
            .map_err(|err| AdapterError::FailedParse {
                adapter_type: "grpc",
                cause: err.into(),
            })?;

        Ok(Self {
            identifier: value.identifier,
            address,
            priority: value.priority as u16,
            meta: value
                .meta
                .into_iter()
                .map(|entry| (entry.key, entry.value))
                .collect(),
        })
    }
}

impl TryFrom<Profile> for passage_adapters::authentication::Profile {
    type Error = AdapterError;

    fn try_from(value: Profile) -> Result<Self, Self::Error> {
        let user_id =
            value
                .id
                .try_into()
                .map_err(|err: uuid::Error| AdapterError::FailedParse {
                    adapter_type: "grpc",
                    cause: err.into(),
                })?;

        Ok(Self {
            id: user_id,
            name: value.name.into(),
            properties: value.properties.into_iter().map(Into::into).collect(),
            profile_actions: value.profile_actions.into_iter().map(Into::into).collect(),
        })
    }
}

impl From<ProfileProperty> for passage_adapters::authentication::ProfileProperty {
    fn from(value: ProfileProperty) -> Self {
        Self {
            name: value.name.into(),
            value: value.value.into(),
            signature: value.signature.map(Into::into),
        }
    }
}

impl TryFrom<StatusData> for ServerStatus {
    type Error = AdapterError;

    fn try_from(value: StatusData) -> Result<Self, Self::Error> {
        let description = value
            .description
            .map(RawValue::from_string)
            .transpose()
            .map_err(|err| AdapterError::FailedParse {
                adapter_type: "grpc",
                cause: err.into(),
            })?;

        let favicon = value
            .favicon
            .map(String::from_utf8)
            .transpose()
            .map_err(|err| AdapterError::FailedParse {
                adapter_type: "grpc",
                cause: err.into(),
            })?;

        Ok(Self {
            version: value
                .version
                .map(Into::into)
                .ok_or(AdapterError::FailedParse {
                    adapter_type: "grpc",
                    cause: Box::new(MissingFieldError {
                        field: "status.version",
                    }),
                })?,
            players: value.players.map(Into::into),
            description,
            favicon,
            enforces_secure_chat: value.enforces_secure_chat,
        })
    }
}

impl From<ProtocolVersion> for ServerVersion {
    fn from(value: ProtocolVersion) -> Self {
        Self {
            name: value.name,
            protocol: value.protocol.into(),
        }
    }
}

impl From<Players> for ServerPlayers {
    fn from(value: Players) -> Self {
        let samples: Option<Vec<ServerPlayer>> = if value.samples.is_empty() {
            None
        } else {
            Some(
                value
                    .samples
                    .iter()
                    .map(|raw| ServerPlayer {
                        name: raw.name.clone(),
                        id: raw.id.clone(),
                    })
                    .collect(),
            )
        };

        Self {
            online: value.online,
            max: value.max,
            sample: samples,
        }
    }
}

impl TryFrom<Address> for SocketAddr {
    type Error = AdapterError;

    fn try_from(value: Address) -> Result<Self, Self::Error> {
        Ok(Self::new(
            IpAddr::from_str(&value.hostname).map_err(|err| AdapterError::FailedParse {
                adapter_type: "grpc",
                cause: err.into(),
            })?,
            u16::try_from(value.port).map_err(|err| AdapterError::FailedParse {
                adapter_type: "grpc",
                cause: err.into(),
            })?,
        ))
    }
}

impl From<Client> for ClientInfo {
    fn from(value: Client) -> Self {
        Self {
            client_address: Some(Address {
                hostname: value.address.ip().to_string(),
                port: u32::from(value.address.port()),
            }),
            server_address: Some(Address {
                hostname: value.server_address.to_string(),
                port: u32::from(value.server_port),
            }),
            protocol_version: value.protocol_version.get() as u64,
            server_address_query: value.server_address_query.to_string(),
        }
    }
}

impl From<Player> for PlayerInfo {
    fn from(value: Player) -> Self {
        Self {
            name: value.name,
            id: value.id.to_string(),
        }
    }
}
