//! The one packet of the handshake phase, which every connection begins with.
//!
//! It is the only packet whose ID is fixed across all versions, and it has to be: it is what
//! *tells* the connection which version the client speaks, so nothing before it can depend on one.
//! The intent it carries decides what the connection becomes -- a status ping, a login, or a
//! transfer arriving from another server.

use crate::common::{State, versions};
use crate::wire::{Reader, WireError, Writer};
use crate::{Packet, Phase, ProtocolVersion};
use bytestring::ByteString;

/// The longest server address a client before 26.4 sends.
const MAX_SERVER_ADDRESS_LEN: usize = 255;

/// The longest server address from 26.4 on, which may carry properties after the host
/// (`host?key=value&...`).
const MAX_SERVER_ADDRESS_LEN_26_4: usize = 1_024;

/// The [`ClientIntentionPacket`].
///
/// [Minecraft Docs](https://minecraft.wiki/w/Java_Edition_protocol/Packets#Handshake)
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ClientIntentionPacket {
    /// The pretended protocol version.
    pub protocol_version: ProtocolVersion,
    /// The pretended server address. From 26.4 on, it may carry properties after the host, see
    /// [`ClientIntentionPacket::host`].
    pub server_address: ByteString,
    /// The pretended server port.
    pub server_port: u16,
    /// The protocol states to initiate.
    pub next_state: State,
}

impl Packet for ClientIntentionPacket {
    const NAME: &'static str = "client::intention";
    const PHASE: Phase = Phase::Handshake;
    const IDS: &'static [(ProtocolVersion, i32)] = &[(ProtocolVersion::UNKNOWN, 0x00)];

    fn decode(r: &mut Reader, version: ProtocolVersion) -> Result<Self, WireError> {
        // The limit follows the version the packet itself announces, as no other is known yet.
        let protocol_version = ProtocolVersion::from(r.var_int("protocol_version")?);
        let limit = if protocol_version.placed().at_least(versions::V26_4) {
            MAX_SERVER_ADDRESS_LEN_26_4
        } else {
            MAX_SERVER_ADDRESS_LEN
        };
        Ok(Self {
            protocol_version,
            server_address: r.string("server_address", limit)?,
            server_port: r.u16("server_port")?,
            next_state: r.property(version, "next_state")?,
        })
    }

    fn encode(&self, w: &mut Writer<'_>, version: ProtocolVersion) -> Result<(), WireError> {
        w.var_int(self.protocol_version.get());
        w.string("server_address", &self.server_address)?;
        w.u16(self.server_port);
        w.property(version, "next_state", &self.next_state)?;
        Ok(())
    }
}

impl ClientIntentionPacket {
    /// The host the client dialed, without the properties a 26.4 client may append to it
    /// (`host?_o=original:port&_id=...`). Older clients send no properties, so this is the whole
    /// address for them.
    #[must_use]
    pub fn host(&self) -> &str {
        self.server_address
            .split_once('?')
            .map_or(&*self.server_address, |(host, _)| host)
    }

    /// The properties a 26.4 client appended to the host, after the `?` and exactly as sent. Empty
    /// if there are none.
    #[must_use]
    pub fn query(&self) -> &str {
        self.server_address
            .split_once('?')
            .map_or("", |(_, query)| query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::BytesMut;

    fn intention(version: ProtocolVersion, address: &str) -> ClientIntentionPacket {
        ClientIntentionPacket {
            protocol_version: version,
            server_address: address.into(),
            server_port: 25_565,
            next_state: State::Login,
        }
    }

    fn decode(packet: &ClientIntentionPacket) -> Result<ClientIntentionPacket, WireError> {
        let mut buf = BytesMut::new();
        packet
            .encode(&mut Writer::new(&mut buf), ProtocolVersion::UNKNOWN)
            .expect("encodes");
        ClientIntentionPacket::decode(&mut Reader::new(buf.freeze()), ProtocolVersion::UNKNOWN)
    }

    #[test]
    fn the_host_and_the_properties_a_26_4_client_appends_are_kept_apart() {
        let packet = intention(
            versions::V26_4,
            "mc.justchunks.net?_o=justchunks.net:25565&_id=a",
        );
        assert_eq!(packet.host(), "mc.justchunks.net");
        assert_eq!(packet.query(), "_o=justchunks.net:25565&_id=a");

        let packet = intention(versions::V26_3, "mc.justchunks.net");
        assert_eq!(packet.host(), "mc.justchunks.net");
        assert_eq!(packet.query(), "");
    }

    #[test]
    fn only_a_26_4_client_may_send_a_long_address() {
        // The limit is read from the version in the packet itself, as nothing else is known yet.
        let long = format!("mc.justchunks.net?_id={}", "a".repeat(600));
        assert_eq!(
            decode(&intention(versions::V26_4, &long)).expect("decodes"),
            intention(versions::V26_4, &long),
        );
        assert!(decode(&intention(versions::V26_3, &long)).is_err());
        // A snapshot cannot be placed against the breakpoints, so it keeps the old limit.
        assert!(decode(&intention(ProtocolVersion::new(0x4000_0000 | 1), &long)).is_err());
    }
}
