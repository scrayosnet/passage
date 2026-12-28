---
title: Adapter Overview
description: The five decisions Passage makes for every player, and the adapters you can choose for each of them.
sidebar:
    order: 0
---

An adapter answers one question about a connecting player: what does the server list show, who is this, which servers are there, which of them does the player get, and what do we say if something goes wrong? Every [route](/reference/configuration/#routes) has its own set of adapters, so `play.example.net` and `beta.example.net` can behave like two different networks.

You only configure what differs from the default. A route with nothing but a `hostname` and a `discovery` section is complete.

| Section | Question | Built in |
|---------|----------|----------|
| [`status`](/adapters/status/) | What does the server list show? | `fixed` (default), `http`, `grpc` |
| [`authentication`](/adapters/authentication/) | Who is this player? | `mojang` (default), `fixed`, `disabled`, `grpc` |
| [`discovery`](/adapters/target-discovery/) | Which servers are there? | `fixed_discovery` (default), `dns_discovery` ([currently broken](/adapters/target-discovery/#dns)), `agones_discovery`, `grpc_discovery` |
| [`discovery.actions`](/adapters/discovery-actions/) | Which of them does the player get? | `meta_filter`, `player_allow_filter`, `player_block_filter`, `player_fill_strategy`, `grpc` |
| [`localization`](/advanced/localization/) | What does the player read when being turned away? | `fixed` (default), `grpc` |

## Which adapters do I need?

| You want to | Use |
|-------------|-----|
| Send everyone to one server | `fixed_discovery` with a single target |
| Show live player counts in the server list | `grpc` status, or `http` if all players use the same version |
| Keep a beta server to a few testers | `player_allow_filter` |
| Fill lobbies one after another | `grpc_discovery` that reports player counts, then `player_fill_strategy` |
| Start game servers on demand in Kubernetes | `agones_discovery` |
| Route by rank, party, region or anything else | A `grpc` action |

## A complete route

This route takes its status from a web service and its servers from a gRPC service, drops the ones in maintenance, and fills up the remaining ones one by one:

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: http
    address: "https://status.example.net/status"
    cache_duration: 30
  discovery:
    type: grpc_discovery
    address: "http://discovery-service:50051"
    actions:
    - type: meta_filter
      rules:
      - key: "status"
        op: not_equals
        value: "maintenance"
    - type: player_fill_strategy
      field: "players"
      max_players: 50
```

If none of the built-in adapters fits, [write your own as a gRPC service](/advanced/grpc-adapters/) in any language.

## When an adapter fails

| Adapter | What the player sees |
|---------|----------------------|
| Status | The server appears offline in the server list |
| Authentication | [`disconnect_unauthenticated`](/advanced/localization/#disconnect_unauthenticated) |
| Discovery and actions | [`disconnect_no_target`](/advanced/localization/#disconnect_no_target) |
| Localization | The name of the message instead of its text |

The HTTP status adapter is the exception: it keeps showing the last status it received. All gRPC services have to be reachable when Passage starts, otherwise it exits with an error.
