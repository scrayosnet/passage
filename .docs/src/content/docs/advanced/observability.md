---
title: Observability
description: Collect metrics, logs and errors from Passage with OpenTelemetry and Sentry, and know which of them to watch.
sidebar:
    order: 4
---

Passage tells you what it does in four ways:

| Signal | Answers | Default |
|--------|---------|---------|
| [Logs](#logs) | What happened? | On, written to the console |
| [Metrics](#metrics) | How many, how long, how often? | Off |
| [Traces](/advanced/tracing/) | Why did this one login take so long? | Off |
| [Sentry](#sentry) | Did Passage crash? | Off |

## OpenTelemetry

Metrics, traces and logs are sent to an [OpenTelemetry](https://opentelemetry.io/) endpoint. Passage sends them by itself, so Prometheus cannot scrape it directly. Put a [collector](#your-own-collector) in between.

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

Leave out what you do not need. A few things to know:

- `address` is the full URL, including the path.
- Passage uses OTLP over HTTP with Protobuf, usually on port 4318. gRPC on port 4317 does not work.
- `token` is sent as `Authorization: Basic <token>`. For services that expect a different header, put a collector in between.

### Grafana Cloud

You find the endpoint and the instance ID in the OpenTelemetry section of your stack. Create an API token there and encode both:

```bash
printf '%s' 'INSTANCE_ID:API_TOKEN' | base64 | tr -d '\n'
```

```yaml
otel:
  environment: "production"
  traces:
    address: "https://otlp-gateway-prod-eu-west-2.grafana.net/otlp/v1/traces"
    token: "<encoded token>"
  metrics:
    address: "https://otlp-gateway-prod-eu-west-2.grafana.net/otlp/v1/metrics"
    token: "<encoded token>"
```

To keep the token out of the file, leave out `token` and set `PASSAGE_OTEL_TRACES_TOKEN` and `PASSAGE_OTEL_METRICS_TOKEN` instead.

### Your own collector

This [collector](https://opentelemetry.io/docs/collector/) makes the metrics available to Prometheus and passes the rest on to Tempo and Loki. In older versions of the collector, `otlp_http` is called `otlphttp`.

```yaml
# otel-collector.yaml
receivers:
  otlp:
    protocols:
      http:
        endpoint: "0.0.0.0:4318"

processors:
  batch:

exporters:
  prometheus:
    endpoint: "0.0.0.0:8889"
  otlp_http/tempo:
    endpoint: "http://tempo:4318"
  otlp_http/loki:
    endpoint: "http://loki:3100/otlp"

service:
  pipelines:
    metrics:
      receivers: [otlp]
      processors: [batch]
      exporters: [prometheus]
    traces:
      receivers: [otlp]
      processors: [batch]
      exporters: [otlp_http/tempo]
    logs:
      receivers: [otlp]
      processors: [batch]
      exporters: [otlp_http/loki]
```

## Metrics

These are the names in Prometheus with the default settings of a collector. In OpenTelemetry, they lack the endings `_total`, `_seconds` and `_chunks`.

| Metric | Description |
|--------|-------------|
| `transfers_total` | Players who were sent to a server. The most important number |
| `transfer_connections_total` | Handshakes by `state`: `status` for pings of the server list, `login` for players who join, `transfer` for players sent here by a server |
| `listener_requests_total` | Connections by `decision`: `accepted`, or `rejected` by the rate limiter or for a missing PROXY header |
| `open_connections` | Connections that Passage is handling right now |
| `connection_duration_seconds` | Duration of all connections, including pings. Histogram |
| `adapter_duration_seconds` | Duration of adapter calls by `adapter`. Histogram |
| `disconnects_total` | Players told to leave by `reason`, only for `disconnect_timeout` and `disconnect_restart` |
| `rate_limiter_size` | Addresses that the rate limiter keeps track of |
| `client_locales_total` | Languages of the players by `locale` |
| `client_view_distances_chunks` | View distances of the players. Histogram |

The `adapter` label contains the full name, such as `mojang_authentication_adapter`, `grpc_discovery_adapter` or `player_fill_strategy_adapter`. For the HTTP status and DNS discovery, it only measures how long reading the last result takes, because the actual requests run in the background. Failed calls to Agones are missing.

Passage also reports the state of the machine it runs on, every 20 seconds by default: `cpu_usage_percent`, and `total_`, `used_`, `free_` and `available_memory_bytes`, as well as `total_`, `used_` and `free_swap_bytes`. In a container, these are the values of the whole node.

### Useful queries

```txt
# Players sent to a server per second
sum(rate(transfers_total[5m]))

# The slowest adapters on average
topk(3,
  sum by (adapter) (rate(adapter_duration_seconds_sum[5m]))
  / sum by (adapter) (rate(adapter_duration_seconds_count[5m]))
)

# 95 % of the checks at Mojang are faster than this
histogram_quantile(0.95, sum by (le) (
  rate(adapter_duration_seconds_bucket{adapter="mojang_authentication_adapter"}[5m])
))
```

Passage exports every 60 seconds, so use windows of at least a few minutes. Set the environment variable `OTEL_METRIC_EXPORT_INTERVAL` to a number of milliseconds to change that.

### Alerts worth having

```yaml
# prometheus-rules.yaml
groups:
- name: passage
  rules:
  - alert: NobodyGetsThrough
    expr: |
      sum(rate(transfer_connections_total{state=~"login|transfer"}[5m])) > 0
      unless sum(rate(transfers_total[5m])) > 0
    for: 5m
    annotations:
      summary: Players try to join, but nobody reaches a server

  - alert: SlowAdapter
    expr: |
      histogram_quantile(0.95, sum by (le, adapter) (
        rate(adapter_duration_seconds_bucket[5m])
      )) > 2
    for: 10m
    annotations:
      summary: "{{ $labels.adapter }} keeps players waiting"

  - alert: ManyRejections
    expr: |
      sum(rate(listener_requests_total{decision="rejected"}[5m])) > 1
      and sum(rate(listener_requests_total{decision="rejected"}[5m]))
        / sum(rate(listener_requests_total[5m])) > 0.1
    for: 5m
    annotations:
      summary: The rate limiter or PROXY protocol rejects many connections
```

If PROXY protocol is on, health checks without a header count as `rejected`. The lower bound in the last rule keeps them from triggering it.

## Logs

Passage writes one line per event to the console. At the default level `info`, that is one for each transferred player. The variable `RUST_LOG` changes the level:

```bash
RUST_LOG=passage=debug passage
```

| Level | Shows |
|-------|-------|
| `warn` | Failed adapters |
| `info` | Transferred players, start and stop |
| `passage=debug` | Also why a player was turned away. Best for troubleshooting |
| `passage=trace` | Every step of every connection |

:::caution[The level also applies to traces]
`RUST_LOG` limits everything that Passage exports, except for metrics. Traces need `info` or lower. With `RUST_LOG=warn`, there are none.
:::

Alert on these texts, because Sentry does not report failed adapters:

- `status adapter error`: The server list entry could not be fetched
- `profile adapter error`: Mojang or your authentication service failed
- `target selection error`: Discovery or one of its actions failed
- `Failed refresh` and `failed to query DNS`: HTTP status or DNS discovery are working with old data
- `failed to localize key`: The localization service failed

## Sentry

```yaml
sentry:
  address: "https://examplePublicKey@o0.ingest.sentry.io/0"
  environment: "production"
```

[Sentry](https://sentry.io) receives crashes and errors within Passage itself. A failed adapter or an unreachable session server is not an error in this sense, but a warning in the log. Errors during startup only appear on the console.

## Health checks

Passage accepts connections only after all of its adapters are connected. An open port therefore means that it is ready:

```bash
nc -z localhost 25565
```

The Helm chart already contains matching probes for Kubernetes. Keep in mind that each check counts as a connection in the metrics and creates a trace.

## Personal data

Logs and traces contain the name, UUID and IP address of players. Take this into account when you decide who may see them and how long to keep them. For dashboards, traces also offer `user.hash`, a hash of the UUID.
