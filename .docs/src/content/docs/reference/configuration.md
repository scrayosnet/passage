---
title: Configuration Reference
description: Every option in the configuration of Passage, with its type, its default and the environment variable that sets it.
sidebar:
    order: 1
---

This page lists every option. For an introduction, see [Configuration Basics](/setup/configuration-basics/).

## At a glance

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/scrayosnet/passage/main/config/schema.json

# General
address: "0.0.0.0:25565"
timeout: 120
max_packet_length: 10000
system_observer_interval: 20
auth_cookie_expiry: 21600
auth_secret: "..."        # better kept in its own file

# Off unless the section exists. {} turns it on with the defaults
rate_limiter: { ... }
proxy_protocol: { ... }
sentry: { ... }
otel: { ... }

# One entry per hostname
routes:
- hostname: '^mc\.example\.net$'
  status: { ... }
  authentication: { ... }
  discovery: { ... }
  localization: { ... }
```

The first line gives you autocompletion and checks the values in editors that support the [YAML language server](https://github.com/redhat-developer/yaml-language-server), such as VS Code.

:::caution[Typos are ignored]
Passage does not complain about options it does not know. If a setting seems to have no effect, compare its spelling with this page.
:::

## Where settings come from

If several sources define the same option, the first one in this list wins:

1. [Environment variables](#environment-variables)
2. The secret file, which only contains [`auth_secret`](#auth_secret)
3. The configuration file
4. The defaults

These variables control where Passage looks:

| Variable | Default | Description |
|----------|---------|-------------|
| `CONFIG_FILE` | `config/config` | Path of the configuration file. The extension may be left out |
| `AUTH_SECRET_FILE` | `config/auth_secret` | Path of the secret file |
| `ENV_PREFIX` | `PASSAGE` | Prefix of the environment variables |
| `RUST_LOG` | `info` | [Log level](/advanced/observability/#logs) |

The extension determines the format: `.yaml` or `.yml`, `.toml`, or `.json`. Paths are relative to the working directory. Changes take effect after a restart.

:::caution
Without a configuration file, Passage starts without any routes and closes every connection. Look for `routes=0` in the log. If you set `CONFIG_FILE` or `AUTH_SECRET_FILE`, the file has to exist. Up to 2.0.0-rc8, Passage does not check this.
:::

### Environment variables

Put the prefix in front of the option, and an underscore between the levels:

| Option | Variable |
|--------|----------|
| `address` | `PASSAGE_ADDRESS` |
| `otel.traces.address` | `PASSAGE_OTEL_TRACES_ADDRESS` |
| `max_packet_length` | `PASSAGE_MAX_PACKET_LENGTH` |
| `rate_limiter.limit` | `PASSAGE_RATE_LIMITER_LIMIT` |

- Unknown variables are ignored without a warning.
- Two spellings of the same option, such as `PASSAGE_AUTH_SECRET` and `PASSAGE_AUTHSECRET`, are an error.
- Routes can only be configured in the file.

:::caution[Up to 2.0.0-rc8]
Leave out the underscores that belong to a name, as in `PASSAGE_MAXPACKETLENGTH` and `PASSAGE_RATELIMITER_LIMIT`. This spelling works in every version. Also, set such an option in only one place. Otherwise Passage exits with `duplicate field`.
:::

## General

### `address`

| Type | Default | Environment |
|------|---------|-------------|
| IP address and port | `"0.0.0.0:25565"` | `PASSAGE_ADDRESS` |

Where Passage accepts connections. `0.0.0.0` stands for all IPv4 interfaces, `[::]` for IPv6.

### `timeout`

| Type | Default | Environment |
|------|---------|-------------|
| seconds | `120` | `PASSAGE_TIMEOUT` |

The longest time a connection to Passage may take, from connecting to the transfer. One second before it is over, players read [`disconnect_timeout`](/advanced/localization/#disconnect_timeout). This includes waiting for a game server, so raise it if [Agones](/adapters/target-discovery/#agones) has to start one first.

### `max_packet_length`

| Type | Default | Environment |
|------|---------|-------------|
| bytes | `10000` | `PASSAGE_MAX_PACKET_LENGTH` |

The largest packet that Passage accepts from a client. If a client announces a larger one, Passage closes the connection. The default is enough for a login. Up to 2.0.0-rc8, the limit also applies to what Passage sends, so raise it there for an [icon](/adapters/status/#icon) of more than about 7 KB.

### `auth_secret`

| Type | Default | Environment |
|------|---------|-------------|
| string | *none* | `PASSAGE_AUTH_SECRET` |

The secret that signs the [authentication cookie](/advanced/cookies/#authentication-cookie). Without it, Passage does not use that cookie. All instances need the same value.

Keep it out of the configuration file. [Turn it on](/advanced/cookies/#turn-it-on) shows how to create one. Passage reads it from `config/auth_secret`, or from the path in `AUTH_SECRET_FILE`.

The whole content of the file is the secret, including spaces and line breaks. Use plain text and no raw random bytes: Passage refuses to start if the file is not valid UTF-8. Up to 2.0.0-rc8, it replaces the invalid bytes silently, and other servers with the same file do not accept its cookies.

:::danger[Never use an empty secret]
With an empty file or `auth_secret: ""`, Passage refuses to start. Up to 2.0.0-rc8, it signs cookies with the empty key, and anyone can forge them.
:::

### `auth_cookie_expiry`

| Type | Default | Environment |
|------|---------|-------------|
| seconds | `21600` | `PASSAGE_AUTH_COOKIE_EXPIRY` |

How old an authentication cookie may be. The default is 6 hours. [Choose the expiry](/advanced/cookies/#choose-the-expiry) explains what to consider.

### `system_observer_interval`

| Type | Default | Environment |
|------|---------|-------------|
| seconds, or `null` | `20` | `PASSAGE_SYSTEM_OBSERVER_INTERVAL` |

How often Passage measures the CPU and memory of the machine. The values are only exported if `otel.metrics` is set. `null` turns this off. Do not use `0`.

## Rate limiter

Limits how often an IP address can connect. Off unless the section exists.

```yaml
rate_limiter:
  duration: 60
  limit: 60
```

| Field | Type | Default | Environment | Description |
|-------|------|---------|-------------|-------------|
| `duration` | seconds | `60` | `PASSAGE_RATE_LIMITER_DURATION` | Length of the window. Has to be greater than 0 |
| `limit` | integer | `60` | `PASSAGE_RATE_LIMITER_LIMIT` | Connections per IP address within the window |

- Refreshing the server list counts as a connection too.
- The window slides, so the allowance returns gradually instead of all at once. Rejected attempts do not count.
- Connections above the limit are closed without a message.
- IPv6 addresses count individually, although players often have a whole range of them.
- Every instance counts on its own. With three instances behind a load balancer, up to three times the limit gets through.

:::caution[Behind a load balancer]
If the load balancer hides the addresses of the players, they all share a single limit. Turn on [PROXY protocol](#proxy-protocol) or preserve the source address.
:::

## PROXY protocol

Lets a load balancer pass on the real address of the player. Off unless the section exists.

```yaml
proxy_protocol:
  allow_v1: true
  allow_v2: true
```

| Field | Type | Default | Environment | Description |
|-------|------|---------|-------------|-------------|
| `allow_v1` | boolean | `true` | `PASSAGE_PROXY_PROTOCOL_ALLOW_V1` | Accept the text format |
| `allow_v2` | boolean | `true` | `PASSAGE_PROXY_PROTOCOL_ALLOW_V2` | Accept the binary format |

:::danger[All or nothing]
Once this is on, Passage closes every connection without a header, so the load balancer has to send one each time. Passage also believes every header it gets. Make sure that players can only reach it through the load balancer, or they could claim any address.
:::

## Sentry

Reports crashes to [Sentry](https://sentry.io). Off unless the section exists. See [Observability](/advanced/observability/#sentry).

```yaml
sentry:
  address: "https://examplePublicKey@o0.ingest.sentry.io/0"
  environment: "production"
```

| Field | Type | Default | Environment | Description |
|-------|------|---------|-------------|-------------|
| `address` | string | `""` | `PASSAGE_SENTRY_ADDRESS` | The DSN of your project. If it is invalid, Passage refuses to start |
| `environment` | string | `""` | `PASSAGE_SENTRY_ENVIRONMENT` | Name of the environment |
| `debug` | boolean | `false` | `PASSAGE_SENTRY_DEBUG` | Logs what the Sentry client does |

## OpenTelemetry

Exports traces, metrics and logs. Each of them is off unless its section exists. See [Observability](/advanced/observability/#opentelemetry).

```yaml
otel:
  environment: "production"
  traces:
    address: "http://otel-collector:4318/v1/traces"
  metrics:
    address: "http://otel-collector:4318/v1/metrics"
  logs:
    address: "http://otel-collector:4318/v1/logs"
```

| Field | Type | Default | Environment | Description |
|-------|------|---------|-------------|-------------|
| `environment` | string | `""` | `PASSAGE_OTEL_ENVIRONMENT` | Name of the environment |
| `traces.address` | string | `""` | `PASSAGE_OTEL_TRACES_ADDRESS` | Full URL of the OTLP/HTTP endpoint |
| `traces.token` | string | `""` | `PASSAGE_OTEL_TRACES_TOKEN` | Base64 of `user:password` for basic authentication |

`metrics` and `logs` have the same fields as `traces`.

## Routes

A list of hostnames and what happens to players who use them. Passage goes through it from top to bottom and takes the first route that matches.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `hostname` | regex | `""` | Pattern for the hostname that the client sends. Without it, the route matches everything |
| `status` | [status adapter](#status) | `fixed` | The server list entry |
| `authentication` | [authentication adapter](#authentication) | `mojang` | Who the player is |
| `discovery` | [discovery adapter](#discovery) | `fixed_discovery` | Which servers there are |
| `localization` | [localization adapter](#localization) | `fixed` | What players read when turned away |

If you write one of the adapter sections, it needs a `type`.

### Match hostnames

`hostname` is a [regular expression](https://docs.rs/regex/latest/regex/#syntax) that may match anywhere. `mc.example.net` therefore also matches `beta.mc.example.net`, and even `mcXexample.net`. Be precise with `^`, `$` and `\.`, in single quotes so that YAML leaves the backslashes alone:

| Pattern | Matches |
|---------|---------|
| `'^mc\.example\.net$'` | Only `mc.example.net` |
| `'^(mc\|play)\.example\.net$'` | `mc.example.net` and `play.example.net` |
| `'\.example\.net$'` | Every subdomain of `example.net` |
| `'.*'` | Everything. Put this one last |

- Uppercase and lowercase matter. Add `(?i)` in front to ignore them.
- If no route matches, Passage closes the connection without a message, and the server appears offline in the server list.
- With a DNS `SRV` record, the client sends the hostname that the player typed for the server list, but the one from the record when joining. Match both.

### Status

[Status adapter](/adapters/status/) explains all of them.

| Type | Field | Type | Default |
|------|-------|------|---------|
| `fixed` | `name` | string | `"Passage"` |
| | `description` | JSON text | `"\"Minecraft Server Transfer Router\""` |
| | `favicon` | data URI | Passage logo |
| | `enforces_secure_chat` | boolean | `true` |
| | `preferred_version` | integer | `778` |
| | `min_version` | integer | `0` |
| | `max_version` | integer | `1000` |
| `http` | `address` | URL | `"http://localhost:8080"` |
| | `cache_duration` | seconds, greater than 0 | `60` |
| `grpc` | `address` | URL | *required* |

### Authentication

[Authentication adapter](/adapters/authentication/) explains all of them.

| Type | Field | Type | Default |
|------|-------|------|---------|
| `mojang` | `server_id` | string, keep it empty | `""` |
| `disabled` | | | |
| `fixed` | `profile` | object | *none* |
| `grpc` | `address` | URL | *required* |

### Discovery

[Target discovery](/adapters/target-discovery/) explains all of them.

| Type | Field | Type | Default |
|------|-------|------|---------|
| `fixed_discovery` | `targets` | array | `[]` |
| | `targets[].identifier` | string | *required* |
| | `targets[].address` | IP address and port | *required* |
| | `targets[].priority` | integer | `0` |
| | `targets[].meta` | map of strings | `{}` |
| `dns_discovery` ([broken](/adapters/target-discovery/#dns)) | `domain` | string | *required* |
| | `record_type` | `srv` or `a` | *required* |
| | `port` | integer, only for `a` | `25565` |
| | `refresh_interval` | seconds, greater than 0 | `30` |
| `agones_discovery` | `namespace` | string | *none* |
| | `selectors` | array | `[]` |
| | `priorities` | array | `[]` |
| | `scheduling` | `Packed` or `Distributed` | *none* |
| | `metadata` | object | *none* |
| | `backoff.initial_secs` | seconds | `2` |
| | `backoff.max_secs` | seconds | `60` |
| | `backoff.max_attempts` | integer | `10` |
| | `backoff.factor` | float | `2.0` |
| | `backoff.jitter` | float | `0.1` |
| `grpc_discovery` | `address` | URL | *required* |

### Actions

`discovery.actions` is a list, and its entries run in order. [Discovery actions](/adapters/discovery-actions/) explains all of them.

| Type | Field | Type | Default |
|------|-------|------|---------|
| `meta_filter` | `rules[].key` | string | *required* |
| | `rules[].op` | `equals`, `not_equals`, `in`, `not_in`, `exists`, `not_exists` | *required* |
| | `rules[].value` | string, or an array for `in` and `not_in` | |
| `player_allow_filter`, `player_block_filter` | `usernames` | array of strings | *none* |
| | `username` | regex | *none* |
| | `ids` | array of UUIDs | *none* |
| `player_fill_strategy` | `field` | string | *required* |
| | `max_players` | integer | *required* |
| `grpc` | `address` | URL | *required* |

All [discovery adapters](#discovery) work as an action as well and add their targets to the list.

### Localization

[Localization](/advanced/localization/) explains both of them.

| Type | Field | Type | Default |
|------|-------|------|---------|
| `fixed` | `default_locale` | string | `"en_US"` |
| | `messages` | map | *built-in texts* |
| | `warn_unknown_keys` | boolean | `true` |
| `grpc` | `address` | URL | *required* |

## Complete example

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/scrayosnet/passage/main/config/schema.json
address: "0.0.0.0:25565"

rate_limiter:
  duration: 60
  limit: 60

otel:
  environment: "production"
  traces:
    address: "http://otel-collector:4318/v1/traces"
  metrics:
    address: "http://otel-collector:4318/v1/metrics"

routes:
# The public network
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
      - key: "type"
        op: equals
        value: "lobby"
    - type: player_fill_strategy
      field: "players"
      max_players: 50

# A beta server for a few testers
- hostname: '^beta\.example\.net$'
  status:
    type: fixed
    name: "1.20.5+"
    description: '{"text":"Closed beta","color":"light_purple"}'
  discovery:
    type: fixed_discovery
    targets:
    - identifier: "beta-1"
      address: "203.0.113.20:25565"
    actions:
    - type: player_allow_filter
      ids:
      - "069a79f4-44e9-4726-a5be-fca90e38aaf5"
  localization:
    type: fixed
    default_locale: "en_us"
    messages:
      en:
        disconnect_no_target: "You are not on the list of testers."
        disconnect_timeout: "That took too long. Please join again."
        disconnect_restart: "We are restarting. Please join again."
        disconnect_unauthenticated: "We could not verify your account."
        disconnect_invalid_session: "Your login could not be verified."
        disconnect_unsupported: '{"text":"Please join with Minecraft {preferred}."}'
```

## If Passage does not start

Passage exits with an error if

- the configuration file has invalid syntax, a wrong type or an unknown adapter `type`,
- a `hostname` or `username` is not a valid pattern, or a UUID is malformed,
- a target `address` is not an IP address with a port,
- a gRPC service cannot be reached, or its `address` is missing,
- a route uses Agones and there is neither a service account nor a `kubeconfig`,
- the `auth_secret` is empty, or its file is not valid UTF-8,
- the `address` of Sentry is not a valid DSN,
- an interval such as `duration`, `cache_duration` or `refresh_interval` is `0`,
- or the `address` is already in use.

Other problems only show up when a player joins, for example missing permissions in Kubernetes. Passage does not check for missing fields of `dns_discovery` and `player_fill_strategy` either.
