---
title: Target Discovery
description: 'Tell Passage which Minecraft servers there are: from a fixed list, DNS records, Agones game servers or your own gRPC service.'
sidebar:
    order: 3
---

Discovery answers which servers a player could be sent to. The result is a list of targets. [Actions](/adapters/discovery-actions/) can then filter and sort it, and the player goes to the first target that remains.

## What a target looks like

| Field | Description |
|-------|-------------|
| `identifier` | A unique name, used in logs, traces and the authentication cookie |
| `address` | IP address and port that the player's client connects to |
| `priority` | Lower comes first when `player_fill_strategy` sorts the list |
| `meta` | Any number of text values, such as `region: "eu"`, that actions can use |

:::caution[Players connect to this address themselves]
Passage never talks to your servers. It hands the address to the player's client, which then connects directly. The address therefore has to be reachable from the player's computer. An internal address such as `10.0.0.5` or a Kubernetes service name does not work on a public network, and neither do hostnames, because the field only accepts an IP address and a port.
:::

Your servers also have to allow players that arrive by transfer. See [Prepare your backend servers](/setup/backend-servers/).

If the list is empty in the end, or discovery fails, the player reads [`disconnect_no_target`](/advanced/localization/#disconnect_no_target).

## Fixed (default)

A list written down in the configuration.

```yaml
discovery:
  type: fixed_discovery
  targets:
  - identifier: "lobby-1"
    address: "203.0.113.10:25565"
    meta:
      type: "lobby"
      region: "eu"
  - identifier: "lobby-2"
    address: "203.0.113.11:25565"
    meta:
      type: "lobby"
      region: "us"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `targets` | array | `[]` | The targets, in order of preference |
| `targets[].identifier` | string | *required* | Unique name |
| `targets[].address` | string | *required* | IP address and port. IPv6 goes in brackets: `"[2001:db8::1]:25565"` |
| `targets[].priority` | integer | `0` | Lower comes first |
| `targets[].meta` | map | `{}` | Text values. Put numbers in quotes |

The list never changes while Passage runs. Without actions, everyone goes to the first target, even if it is offline.

## DNS

Looks up a domain regularly and turns the records into targets.

:::danger[Does not work up to 2.0.0-rc8]
In these versions, the adapter starts without any name servers. Every lookup fails with `failed to query DNS` in the log, and players read `disconnect_no_target`. Use a newer version or another adapter.
:::

```yaml
# SRV records contain the address and the port
discovery:
  type: dns_discovery
  record_type: srv
  domain: "_minecraft._tcp.lobbies.example.net"
  refresh_interval: 30
```

```yaml
# A and AAAA records contain only the address
discovery:
  type: dns_discovery
  record_type: a
  domain: "lobbies.example.net"
  port: 25565
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `record_type` | string | *required* | `srv`, or `a` for A and AAAA records |
| `domain` | string | *required* | The name to look up |
| `port` | integer | `25565` | Port of the servers, only with `record_type: a` |
| `refresh_interval` | integer | `30` | Seconds between two lookups. Has to be greater than 0 |

Passage asks the name servers of the machine or container it runs on, so internal names work as well. An entry for the name in its hosts file wins over DNS.

A name without a dot at the end is also looked up in the search domains of the machine, such as `svc.cluster.local` in Kubernetes. If a name server does not answer or reports an error, Passage does not try the remaining names, because they may belong to somebody else. A name that does not exist is no such error. End the name with a dot to skip the search domains:

```yaml
discovery:
  type: dns_discovery
  record_type: a
  domain: "lobbies.example.net."
```

Every IP address becomes a target of its own. The targets are named after the hostname and port, so with `a` they all have the same identifier. IPv4 addresses come first. If a name has no records anymore, its targets are gone with the next lookup. If the lookup fails, Passage keeps the last list and logs a warning.

| Metadata | Description |
|----------|-------------|
| `domain` | The name that was looked up |
| `priority`, `weight` | Values of the SRV record, only with `record_type: srv` |

Passage does not sort by SRV priority. If you use priorities, pick the preferred ones with a [`meta_filter`](/adapters/discovery-actions/#meta-filter):

```yaml
discovery:
  type: dns_discovery
  record_type: srv
  domain: "_minecraft._tcp.lobbies.example.net"
  actions:
  - type: meta_filter
    rules:
    - key: "priority"
      op: equals
      value: "0"
```

DNS knows nothing about player counts or whether a server is online. Use gRPC discovery if you need that.

## Agones

Allocates a game server from [Agones](https://agones.dev/) for every login. This requires Passage to run in the cluster with the [necessary permissions](/setup/kubernetes/#agones).

```yaml
discovery:
  type: agones_discovery
  namespace: "minecraft"
  selectors:
  # Prefer a lobby that is already in use and still has room
  - gameServerState: Allocated
    matchLabels:
      type: "lobby"
    counters:
      players:
        minAvailable: 1
  # Otherwise take a fresh one
  - gameServerState: Ready
    matchLabels:
      type: "lobby"
  scheduling: "Packed"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `namespace` | string | *none* | Namespace of the game servers. Always set it |
| `selectors` | array | `[]` | [Agones selectors](https://agones.dev/site/docs/reference/gameserverallocation/), tried in order |
| `priorities` | array | `[]` | Agones priorities, which sort the matching servers |
| `scheduling` | string | *none* | `Packed` fills nodes one after another, `Distributed` spreads the load |
| `metadata` | object | *none* | Labels and annotations to put on the allocated server |
| `backoff` | object | *see below* | What to do if no server is available |

A selector with nothing but `matchLabels` only finds servers in the state `Ready`, and allocating one ends that state. Every player would get a server of their own. The first selector above avoids this, but it needs the `CountsAndLists` feature of Agones and servers that keep the `players` counter up to date through the SDK.

The allocated server is the only target in the list:

- Put your conditions into `selectors`. If an action removes the target later, the server stays allocated without a player.
- `player_fill_strategy` has no effect here. Sort with `priorities` instead.
- If a server has several ports, Passage uses the first one.
- If Agones reports the server with a hostname, Passage uses the external IP address that Agones lists next to it. Without one, it looks the hostname up. IPv4 is preferred in both cases. Up to 2.0.0-rc8, Passage cannot use [hostnames](/setup/kubernetes/#agones).
- The labels, annotations and counters of the server become its metadata, and so do its lists, separated by commas. Up to 2.0.0-rc8, labels and annotations are missing.
- The server needs a port. Passage cannot use one without, although it has been allocated by then.

### Template variables

Texts in `selectors`, `priorities` and `metadata` can contain details about the login:

| Variable | Value |
|----------|-------|
| `{{ .Client.ProtocolVersion }}` | Protocol version of the client |
| `{{ .Client.ServerAddress }}` | Hostname the client connected to |
| `{{ .Client.ServerAddressQuery }}` | Query that clients from 26.4 on may add to the hostname, otherwise empty |
| `{{ .Client.ServerPort }}` | Port the client connected to |
| `{{ .Client.Address }}` | IP address and port of the client |
| `{{ .Request.TraceId }}` | ID of the [trace](/advanced/tracing/). Only zeros while tracing is off |

```yaml
discovery:
  type: agones_discovery
  namespace: "minecraft"
  selectors:
  - matchLabels:
      game: "minecraft"
  metadata:
    annotations:
      example.net/last-client: "{{ .Client.Address }}"
      example.net/trace-id: "{{ .Request.TraceId }}"
```

A variable has to be the entire value, spaces included. `"client-{{ .Client.Address }}"` stays as it is. Addresses contain a colon, which Kubernetes does not allow in labels, so use an annotation for them.

### Backoff

If no server is available, Passage keeps the player waiting and tries again with growing pauses. By default these are 4, 8, 16 and 32 seconds, and then 60 seconds each.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `initial_secs` | integer | `2` | Base of the pause: after attempt *n*, Passage waits `initial_secs × factor`ⁿ seconds |
| `factor` | float | `2.0` | Growth from one attempt to the next |
| `max_secs` | integer | `60` | Longest pause in seconds |
| `max_attempts` | integer | `10` | Number of attempts |
| `jitter` | float | `0.1` | Up to this many seconds are added at random. Up to 2.0.0-rc8, `0` crashes Passage |

The global [`timeout`](/reference/configuration/#timeout) of 120 seconds ends the wait earlier than ten attempts would. Raise it if your servers take long to start. Passage also tries again if the Kubernetes API is overloaded or cannot reach Agones. Any other error, such as a missing permission, ends the login at once.

## gRPC

Asks your own service. This is the place for anything the other adapters do not know, such as live player counts.

```yaml
discovery:
  type: grpc_discovery
  address: "http://discovery-service:50051"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `address` | string | *required* | URL of the service, including `http://` |

The service implements [`Discovery`](/reference/grpc-protocol/#discovery-service-discoveryproto). It is asked on every login and does not learn who the player is. If the choice depends on the player, use a [gRPC action](/adapters/discovery-actions/#grpc-action).
