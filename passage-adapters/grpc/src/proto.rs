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
        let address = raw_addr.try_into()?;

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
        // IPv6 addresses are sent without brackets, but services may use either form.
        let hostname = value
            .hostname
            .strip_prefix('[')
            .and_then(|hostname| hostname.strip_suffix(']'))
            .unwrap_or(&value.hostname);
        Ok(Self::new(
            IpAddr::from_str(hostname).map_err(|err| AdapterError::FailedParse {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(hostname: &str, port: u32) -> Result<SocketAddr, AdapterError> {
        let target = Target {
            identifier: "backend-1".to_owned(),
            address: Some(Address {
                hostname: hostname.to_owned(),
                port,
            }),
            meta: vec![],
            priority: 0,
        };
        passage_adapters::Target::try_from(target).map(|target| target.address)
    }

    #[test]
    fn a_target_survives_the_round_trip_through_a_service() {
        for address in ["203.0.113.10:25565", "[2001:db8::1]:25565"] {
            let address: SocketAddr = address.parse().expect("an address");
            let target = passage_adapters::Target {
                identifier: "backend-1".to_owned(),
                address,
                priority: 3,
                meta: Default::default(),
            };
            let returned = passage_adapters::Target::try_from(Target::from(&target))
                .expect("the target we sent is one we accept");
            assert_eq!(returned.address, address);
        }
    }

    #[test]
    fn an_ipv6_address_may_have_brackets() {
        let expected = "[2001:db8::1]:25565".parse().expect("an address");
        assert_eq!(parse("[2001:db8::1]", 25_565).expect("parses"), expected);
    }

    #[test]
    fn an_invalid_address_is_refused() {
        assert!(parse("[2001:db8::1", 25_565).is_err());
        assert!(parse("backend.example.net", 25_565).is_err());
        assert!(parse("203.0.113.10", 70_000).is_err());
    }
}
