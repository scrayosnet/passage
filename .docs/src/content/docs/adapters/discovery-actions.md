---
title: Discovery Actions
description: Filter and sort the discovered Minecraft servers until the right one comes first, by metadata, player or how full they are.
sidebar:
    order: 4
---

Actions turn the list of all servers into the right server for one player. Each of them receives the list, changes it, and hands it on to the next. The player goes to the first target that is left.

```mermaid
flowchart LR
    D[Discovery] -->|all targets| F[meta_filter]
    F -->|matching ones| S[player_fill_strategy]
    S -->|fullest first| T[First target]:::passage
```

```yaml
routes:
- hostname: '^mc\.example\.net$'
  discovery:
    type: grpc_discovery
    address: "http://discovery-service:50051"
    actions:
    - type: meta_filter
      rules:
      - key: "type"
        op: equals
        value: "lobby"
    - type: player_fill_strategy
      field: "players"
      max_players: 50
```

Actions run in the order in which they are listed, so put filters before anything that sorts. A filter only affects the targets that are in the list at that point. If the list is empty in the end, the player reads [`disconnect_no_target`](/advanced/localization/#disconnect_no_target).

## Meta filter

Keeps the targets whose metadata matches all of the rules.

```yaml
actions:
- type: meta_filter
  rules:
  - key: "type"
    op: equals
    value: "lobby"
  - key: "region"
    op: in
    value: ["eu-west", "eu-central"]
  - key: "maintenance"
    op: not_exists
```

| Operation | Value | Keeps a target if | If the key is missing |
|-----------|-------|-------------------|-----------------------|
| `equals` | text | the value is the same | dropped |
| `not_equals` | text | the value is different | kept |
| `in` | list | the value is in the list | dropped |
| `not_in` | list | the value is not in the list | kept |
| `exists` | *none* | the key is there | dropped |
| `not_exists` | *none* | the key is not there | kept |

Metadata is always text. Put numbers and booleans in quotes, for example `value: "1"`.

:::tip[Every player is rejected?]
Check that your discovery adapter provides the key you filter on. DNS targets, for example, only have `domain`, `priority` and `weight`, so a rule like `status equals online` drops all of them.
:::

## Player allow filter

Lets a player pass if at least one of the criteria matches. For everyone else, all targets are dropped.

```yaml
actions:
- type: player_allow_filter
  usernames: ["Alice", "Bob"]
  username: "^Staff_"
  ids: ["069a79f4-44e9-4726-a5be-fca90e38aaf5"]
```

| Field | Type | Description |
|-------|------|-------------|
| `usernames` | array | Exact names, case-sensitive |
| `username` | regex | Pattern for the name. It may match anywhere, so use `^` and `$` |
| `ids` | array | Player UUIDs |

Without any criterion, nobody passes. Prefer `ids` for real players, because names can change.

## Player block filter

The opposite: drops all targets if at least one of the criteria matches. The fields are the same.

```yaml
actions:
- type: player_block_filter
  ids: ["069a79f4-44e9-4726-a5be-fca90e38aaf5"]
```

:::caution[Not a replacement for bans]
Both filters only apply to players who come through Passage. Someone who knows the address of a server can connect to it directly, so keep your bans on the servers as well.
:::

## Player fill strategy

Sorts the targets so that servers fill up one after another: the fullest server that still has room comes first, and full servers come last.

```yaml
actions:
- type: player_fill_strategy
  field: "players"
  max_players: 50
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `field` | string | *required* | Metadata key with the current player count |
| `max_players` | integer | *required* | From this count on, a server counts as full |

With `max_players: 50`, the order would be:

| Target | Players | Position |
|--------|---------|----------|
| `lobby-1` | 45 | 1, the fullest with room |
| `lobby-2` | 38 | 2 |
| `lobby-3` | 50 | 3, full |

- It never removes a target. If all servers are full, the player is still sent to the first of them.
- Targets with a lower `priority` always come first. The player count only decides between equal priorities.
- A missing or invalid count is treated as 0.

:::note[The count has to be live]
This action never asks your servers. It relies on what the discovery adapter provides, and only `grpc_discovery` or a gRPC action can provide live counts. With `fixed_discovery`, the numbers never change and everyone ends up on the same server.
:::

## gRPC action

Hands the list and the player to your own service, which returns a new list or turns the player away.

```yaml
actions:
- type: grpc
  address: "http://router-service:50051"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `address` | string | *required* | URL of the service, including `http://` |

The service implements [`DiscoveryAction`](/reference/grpc-protocol/#discovery-action-service-discovery_actionproto). At this point the player has been authenticated, so the name and UUID can be trusted. That makes it the right place to route by rank or party, send players back to where they left, or [refuse them with your own message](/advanced/localization/#custom-messages).

## Combine discovery adapters

Every discovery adapter can also be used as an action. It then adds its targets to the end of the list. This route offers a static waiting room in addition to whatever the discovery service returns:

```yaml
discovery:
  type: grpc_discovery
  address: "http://discovery-service:50051"
  actions:
  - type: meta_filter
    rules:
    - key: "status"
      op: equals
      value: "online"
  - type: fixed_discovery
    targets:
    - identifier: "waiting-room"
      address: "203.0.113.99:25565"
```

If the filter leaves no server, the waiting room is the only target. Otherwise it stays at the end of the list.

:::caution[Player filters come last]
If you combine this with a [player filter](#player-allow-filter), put the filter after every discovery adapter. Otherwise, blocked players still reach the servers that are added after it.
:::
