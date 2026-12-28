---
title: Example Setups
description: Complete configurations of Passage for typical Minecraft networks, from a single server to several regions.
sidebar:
    order: 4
head:
  - tag: title
    content: Example Configurations for Minecraft Networks | Passage
---

Pick the setup that resembles your network and adjust it. Each of them is a complete `config/config.yaml`. The [adapter pages](/adapters/) explain the options.

An example that names a gRPC service only starts once that service is running.

## A few fixed servers

You have a handful of servers that rarely change. Write them into the file, one route for each hostname:

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: fixed
    name: "1.20.5+"
    description: '{"text":"Survival","color":"green"}'
  discovery:
    type: fixed_discovery
    targets:
    - identifier: "survival"
      address: "203.0.113.10:25565"

- hostname: '^creative\.example\.net$'
  status:
    type: fixed
    name: "1.20.5+"
    description: '{"text":"Creative","color":"aqua"}'
  discovery:
    type: fixed_discovery
    targets:
    - identifier: "creative"
      address: "203.0.113.10:25566"
```

If you add a second target to a route, everyone still goes to the first one. Passage has no random or round-robin selection. To spread players over several lobbies, use a service that knows how full they are, as in the next example, or [Agones](#game-servers-on-kubernetes).

## Several lobbies

Players should fill up one lobby after the other. A small [service of yours](/advanced/grpc-adapters/#provide-live-servers) knows how many players are on each and tells Passage:

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: http
    address: "http://network-api:8080/status"
    cache_duration: 5
  discovery:
    type: grpc_discovery
    address: "http://network-api:50051"
    actions:
    - type: player_fill_strategy
      field: "players"
      max_players: 50
```

The same service can provide the number of players for the [server list](/adapters/status/#http). Passage does not come with such a service, but the [guide for custom adapters](/advanced/grpc-adapters/) contains one that you can start from.

## In front of a proxy

You want to keep your proxy, but update it without disconnecting everyone. Run two of them and let Passage send players to the one you prefer:

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: fixed
    name: "1.20.5+"
    description: '{"text":"Example Network","color":"gold"}'
  discovery:
    type: fixed_discovery
    targets:
    - identifier: "velocity-1"
      address: "203.0.113.10:25577"
    # Swap the two before you update velocity-1.
    # - identifier: "velocity-2"
    #   address: "203.0.113.11:25577"
```

The proxies have to accept transfers. In Velocity, set `accepts-transfers = true` under `[advanced]` in `velocity.toml`. Gate calls the option `acceptTransfers`. BungeeCord accepts them unless you turn on `reject_transfers`. Your servers stay behind the proxies and need no changes.

## A closed beta

Only certain players may join. Everyone else reads why:

```yaml
routes:
- hostname: '^beta\.example\.net$'
  status:
    type: fixed
    name: "1.20.5+"
    description: '{"text":"Closed beta","color":"light_purple"}'
  discovery:
    type: fixed_discovery
    targets:
    - identifier: "beta"
      address: "203.0.113.20:25565"
    actions:
    - type: player_allow_filter
      ids:
      - "069a79f4-44e9-4726-a5be-fca90e38aaf5"
      - "853c80ef-3c37-49fd-aa49-938b674adae6"
  localization:
    type: fixed
    default_locale: "en_us"
    messages:
      en:
        disconnect_no_target: '{"text":"The beta is invite-only.","color":"light_purple"}'
        disconnect_timeout: "That took too long. Please join again."
        disconnect_restart: "We are restarting. Please join again."
        disconnect_unauthenticated: "We could not verify your account."
        disconnect_invalid_session: "Your login could not be verified."
        disconnect_unsupported: '{"text":"Please join with Minecraft {preferred}."}'
```

You find the UUIDs in the `usercache.json` of a server that the players have joined before. Set up the same whitelist on the server. Players who know its address can connect without Passage.

## Game servers on Kubernetes

Agones starts and stops servers as needed. Passage takes a lobby that has room, or a new one if there is none:

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: http
    address: "http://status.minecraft/status"
    cache_duration: 10
  discovery:
    type: agones_discovery
    namespace: "minecraft"
    selectors:
    - gameServerState: Allocated
      matchLabels:
        type: "lobby"
      counters:
        players:
          minAvailable: 1
    - gameServerState: Ready
      matchLabels:
        type: "lobby"
```

The [Kubernetes guide](/setup/kubernetes/#agones) shows the fleet and the permissions that go with it.

## Maintenance

Nobody except your team should join for now. Allow the team, and explain the situation to everyone else in the server list:

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: fixed
    name: "Maintenance"
    description: '{"text":"We will be back at 18:00 UTC","color":"yellow"}'
    # No client has this version, so everyone sees the name in red.
    min_version: 1
    max_version: 1
    preferred_version: 1
  discovery:
    type: fixed_discovery
    targets:
    - identifier: "lobby-1"
      address: "203.0.113.10:25565"
    actions:
    - type: player_allow_filter
      usernames: ["Alice", "Bob"]
```

Restart Passage to apply it. Players who are already on a server are not affected.

## Several regions

Run Passage in each region with the same service behind it. Every instance only keeps the servers of its own region:

```yaml
routes:
- hostname: '^mc\.example\.net$'
  discovery:
    type: grpc_discovery
    address: "http://discovery:50051"
    actions:
    - type: meta_filter
      rules:
      - key: "region"
        op: equals
        value: "eu-west"
    - type: player_fill_strategy
      field: "players"
      max_players: 50
```

GeoDNS sends players to the closest instance. If a region should fall back to another one when it is full, replace the filter with an [action of your own](/advanced/grpc-adapters/#route-by-player).
