---
title: gRPC Protocol Reference
description: Every gRPC service and message that custom adapters for Passage use, with all of their fields.
sidebar:
    order: 2
---

This page lists every service and message that [custom gRPC adapters](/advanced/grpc-adapters/) use. If you are writing your first one, start with that guide.

All definitions belong to the package `scrayosnet.passage.adapter`. You find the files [in the repository](https://github.com/scrayosnet/passage/tree/main/passage-adapters/grpc/proto/adapter):

```
proto/adapter/
├── adapter.proto           # Common types
├── status.proto            # Status service
├── authentication.proto    # Authentication service
├── discovery.proto         # Discovery service
├── discovery_action.proto  # DiscoveryAction service
└── localization.proto      # Localization service
```

## Services

| Service | RPC | Request | Response | Config `type` |
|---------|-----|---------|----------|---------------|
| `Status` | `GetStatus` | `StatusRequest` | `StatusResponse` | `grpc` (in `status`) |
| `Authentication` | `Authenticate` | `AuthenticationRequest` | `AuthenticationResponse` | `grpc` (in `authentication`) |
| `Discovery` | `GetTargets` | `TargetRequest` | `TargetsResponse` | `grpc_discovery` (in `discovery`) |
| `DiscoveryAction` | `Apply` | `ApplyRequest` | `ApplyResponse` | `grpc` (in `discovery.actions`) |
| `Localization` | `Localize` | `LocalizationRequest` | `LocalizationResponse` | `grpc` (in `localization`) |

## Common Types (`adapter.proto`)

Several services share these types.

### `Address`

```protobuf
message Address {
    string hostname = 1;
    uint32 port = 2;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `hostname` | string | IP address or hostname, see below |
| `port` | uint32 | Port number |

- In a request, `client_address` contains an IP address, and `server_address` the hostname that the client connected to.
- In a [`Target`](#target) that you return, it has to be an IP address. Hostnames are not accepted. IPv6 works with and without brackets. Up to 2.0.0-rc8, it needs them, as in `[2001:db8::1]`, but the targets that Passage sends to an action lack them.

### `Target`

A server that a player can be sent to.

```protobuf
message Target {
    string identifier = 1;
    Address address = 2;
    repeated MetaEntry meta = 3;
    uint32 priority = 4;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `identifier` | string | Unique name of the server |
| `address` | Address | IP address and port that the player's client connects to |
| `meta` | repeated MetaEntry | Values that [actions](/adapters/discovery-actions/) can use |
| `priority` | uint32 | Lower comes first in `player_fill_strategy`, from 0 to 65535 |

Passage sends the player to the first target in the list and does not look at `priority` itself. Return the targets in order of preference. A single target with an invalid address makes the whole response invalid.

### `MetaEntry`

```protobuf
message MetaEntry {
    string key = 1;
    string value = 2;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `key` | string | Metadata key (e.g., `"type"`, `"players"`) |
| `value` | string | Metadata value (always a string) |

### `ClientInfo`

Describes the connection of the client.

```protobuf
message ClientInfo {
    Address client_address = 1;
    Address server_address = 2;
    uint64 protocol_version = 3;
    string server_address_query = 4;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `client_address` | Address | IP address and port of the client |
| `server_address` | Address | The address the client connected to, without the query a 26.4 client may append |
| `protocol_version` | uint64 | [Protocol version](/adapters/status/#protocol-versions) of the client |
| `server_address_query` | string | The query a 26.4 client may append to the address (`host?_o=...&_id=...`), after the `?` and as sent; empty if none |

### `PlayerInfo`

Name and UUID of the player. In an `AuthenticationRequest`, this is only what the client claims. In an `ApplyRequest`, it has been verified by the route's authentication adapter.

```protobuf
message PlayerInfo {
    string name = 1;
    string id = 2;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `name` | string | Name of the player |
| `id` | string | UUID with hyphens |

### `Profile`

The identity that a player gets.

```protobuf
message Profile {
    string id = 1;
    string name = 2;
    repeated ProfileProperty properties = 3;
    repeated string profile_actions = 4;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `id` | string | UUID, with or without hyphens |
| `name` | string | Name |
| `properties` | repeated ProfileProperty | Skin and cape |
| `profile_actions` | repeated string | Moderation flags. Passage ignores them at the moment |

### `ProfileProperty`

```protobuf
message ProfileProperty {
    string name = 1;
    string value = 2;
    optional string signature = 3;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `name` | string | Property name (e.g., `"textures"`) |
| `value` | string | Base64-encoded property value |
| `signature` | string (optional) | Base64-encoded Mojang signature |

## Status Service (`status.proto`)

Answers the pings of the server list.

```protobuf
service Status {
    rpc GetStatus(StatusRequest) returns (StatusResponse);
}
```

### `StatusRequest`

```protobuf
message StatusRequest {
    Address client_address = 1;
    Address server_address = 2;
    uint64 protocol = 3;
    string server_address_query = 4;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `client_address` | Address | The client's network address |
| `server_address` | Address | The address the client connected to, without the query a 26.4 client may append |
| `protocol` | uint64 | Client's Minecraft protocol version |
| `server_address_query` | string | The query a 26.4 client may append to the address (`host?_o=...&_id=...`), after the `?` and as sent; empty if none |

### `StatusResponse`

```protobuf
message StatusResponse {
    optional StatusData status = 1;
}
```

If `status` is not set, Passage sends an empty default status. Return a gRPC error to not answer at all, which makes the server appear offline.

### `StatusData`

```protobuf
message StatusData {
    ProtocolVersion version = 1;
    optional Players players = 2;
    optional string description = 3;
    optional bytes favicon = 4;
    optional bool enforces_secure_chat = 5;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `version` | ProtocolVersion | Required |
| `players` | Players (optional) | Player count and samples |
| `description` | string (optional) | Message of the day. Has to be valid JSON, so plain text needs inner quotes: `"\"Welcome\""` |
| `favicon` | bytes (optional) | The text `data:image/png;base64,...` with a 64×64 PNG. Raw image data makes the response invalid. The PNG has a [size limit](/adapters/status/#icon) |
| `enforces_secure_chat` | bool (optional) | Whether secure chat is enforced |

### `ProtocolVersion`

```protobuf
message ProtocolVersion {
    string name = 1;
    int32 protocol = 2;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `name` | string | Version label, shown to incompatible clients and used as [`{preferred}`](/advanced/localization/#disconnect_unsupported) |
| `protocol` | int32 | Protocol version. The server looks compatible to clients with exactly this version, so you usually send back the `protocol` of the request |

### `Players`

```protobuf
message Players {
    uint32 online = 1;
    uint32 max = 2;
    repeated PlayerEntry samples = 3;
}
```

### `PlayerEntry`

```protobuf
message PlayerEntry {
    string name = 1;
    string id = 2;
}
```

**Example:**
```json
{
  "status": {
    "version": {"name": "1.20.5+", "protocol": 778},
    "players": {
      "online": 42, "max": 100,
      "samples": [{"name": "Steve", "id": "069a79f4-44e9-4726-a5be-fca90e38aaf5"}]
    },
    "description": "{\"text\":\"Welcome!\",\"color\":\"gold\"}"
  }
}
```

## Authentication Service (`authentication.proto`)

Decides who a player is, and whether they may join. It is not asked if the player has a valid [authentication cookie](/advanced/cookies/#authentication-cookie).

```protobuf
service Authentication {
    rpc Authenticate(AuthenticationRequest) returns (AuthenticationResponse);
}
```

### `AuthenticationRequest`

```protobuf
message AuthenticationRequest {
    ClientInfo client = 1;
    PlayerInfo player = 2;
    bytes shared_secret = 3;
    bytes encoded_public = 4;
    string server_hash = 5;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `client` | ClientInfo | Client and server addresses, protocol version |
| `player` | PlayerInfo | Name and UUID that the client claims, not verified |
| `shared_secret` | bytes | The decrypted shared secret from the client. Empty for 26.4+ clients. |
| `encoded_public` | bytes | The encoded RSA public key. Empty for 26.4+ clients. |
| `server_hash` | string | The `serverId` a 26.4+ client derived from the X25519 key exchange and posted to the session server. Empty for older clients, whose hash is computed from `shared_secret` and `encoded_public`. |

### `AuthenticationResponse`

```protobuf
message AuthenticationResponse {
    oneof reason {
        Profile profile = 1;
        string key = 2;
    }
}
```

| Field | Type | Description |
|-------|------|-------------|
| `profile` | Profile | Lets the player in with this identity |
| `key` | string | Turns the player away with this [message](/advanced/localization/#custom-messages) |

Set exactly one of them. If none is set, the player is turned away with `disconnect_unauthenticated`.

## Discovery Service (`discovery.proto`)

Returns the servers that players can be sent to.

```protobuf
service Discovery {
    rpc GetTargets(TargetRequest) returns (TargetsResponse);
}
```

### `TargetRequest`

```protobuf
message TargetRequest {
    ClientInfo client = 1;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `client` | ClientInfo | Client address, server address, and protocol version |

### `TargetsResponse`

```protobuf
message TargetsResponse {
    repeated Target targets = 1;
}
```

An empty list leads to `disconnect_no_target`, unless a later action adds a target.

**Example request:**
```json
{"client": {"client_address": {"hostname": "198.51.100.7", "port": 54321}, "server_address": {"hostname": "mc.example.net", "port": 25565}, "protocol_version": 778}}
```

**Example response:**
```json
{"targets": [{"identifier": "hub-1", "address": {"hostname": "203.0.113.10", "port": 25565}, "meta": [{"key": "players", "value": "15"}]}]}
```

## Discovery Action Service (`discovery_action.proto`)

Changes the list of targets for one player, or turns the player away.

```protobuf
service DiscoveryAction {
    rpc Apply(ApplyRequest) returns (ApplyResponse);
}
```

### `ApplyRequest`

```protobuf
message ApplyRequest {
    ClientInfo client = 1;
    PlayerInfo player = 2;
    repeated Target targets = 3;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `client` | ClientInfo | Connection of the client |
| `player` | PlayerInfo | The authenticated player |
| `targets` | repeated Target | Targets that are left at this point |

### `ApplyResponse`

```protobuf
message ApplyResponse {
    oneof reason {
        Targets targets = 1;
        string key = 2;
    }
}

message Targets {
    repeated Target targets = 1;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `targets` | Targets | Replaces the list. It may be filtered, sorted or completely new |
| `key` | string | Turns the player away with this [message](/advanced/localization/#custom-messages) |

Set at most one of them. If none is set, the list stays as it is.

## Localization Service (`localization.proto`)

Turns the name of a message into the text that the player reads.

```protobuf
service Localization {
    rpc Localize(LocalizationRequest) returns (LocalizationResponse);
}
```

### `LocalizationRequest`

```protobuf
message LocalizationRequest {
    optional string locale = 1;
    string key = 2;
    map<string, string> params = 3;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `locale` | string (optional) | Language as the client reports it, such as `en_us`. Not set during the login |
| `key` | string | Name of the [message](/advanced/localization/#messages) |
| `params` | map | Values for the text, such as `preferred` in `disconnect_unsupported` |

### `LocalizationResponse`

```protobuf
message LocalizationResponse {
    string message = 1;
}
```

| Field | Type | Description |
|-------|------|-------------|
| `message` | string | Plain text or a JSON text component, see [text format](/advanced/localization/#text-format) |

## Test with grpcurl

Run these in the directory that contains `proto`:

```bash
# Status
grpcurl -plaintext -import-path proto -proto adapter/status.proto \
  -d '{"client_address":{"hostname":"127.0.0.1","port":12345},"server_address":{"hostname":"localhost","port":25565},"protocol":778}' \
  localhost:50051 scrayosnet.passage.adapter.Status/GetStatus

# Authentication
grpcurl -plaintext -import-path proto -proto adapter/authentication.proto \
  -d '{"client":{"client_address":{"hostname":"127.0.0.1","port":12345},"protocol_version":778},"player":{"name":"Steve","id":"069a79f4-44e9-4726-a5be-fca90e38aaf5"}}' \
  localhost:50051 scrayosnet.passage.adapter.Authentication/Authenticate

# Discovery
grpcurl -plaintext -import-path proto -proto adapter/discovery.proto \
  -d '{"client":{"client_address":{"hostname":"127.0.0.1","port":12345},"protocol_version":778}}' \
  localhost:50051 scrayosnet.passage.adapter.Discovery/GetTargets

# Discovery Action
grpcurl -plaintext -import-path proto -proto adapter/discovery_action.proto \
  -d '{"client":{"client_address":{"hostname":"127.0.0.1","port":12345}},"player":{"name":"Steve","id":"069a79f4-44e9-4726-a5be-fca90e38aaf5"},"targets":[{"identifier":"hub-1","address":{"hostname":"203.0.113.10","port":25565}}]}' \
  localhost:50051 scrayosnet.passage.adapter.DiscoveryAction/Apply

# Localization
grpcurl -plaintext -import-path proto -proto adapter/localization.proto \
  -d '{"locale":"en_us","key":"disconnect_timeout"}' \
  localhost:50051 scrayosnet.passage.adapter.Localization/Localize
```
