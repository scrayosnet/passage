---
title: Tracing
description: Follow a single login step by step with OpenTelemetry, and across all Minecraft servers that a player visits.
sidebar:
    order: 5
---

Metrics tell you that logins have become slow. A trace shows why: it records one connection with every step and how long it took.

To turn it on, set the endpoint of an OpenTelemetry collector or a service that understands OTLP. [Observability](/advanced/observability/#opentelemetry) has the details.

```yaml
otel:
  environment: "production"
  traces:
    address: "http://otel-collector:4318/v1/traces"
```

## Read a trace

A login looks like this. The steps carry the names of the packets that trigger them:

```txt
connection                                       412 ms
├─ on_handshake_intention_packet                   0 ms
├─ on_login_login_start                            0 ms
├─ on_login_encryption_response                  322 ms
│  └─ authorize
│     └─ authenticate                            321 ms   ← Mojang
└─ on_login_login_acknowledged                    41 ms
   └─ target
      ├─ discover                                 31 ms   ← your servers
      └─ apply                                     0 ms   ← each action
```

In this example, most of the time goes to the check at Mojang. If `discover` is long instead, look at your discovery service.

| Span | Useful attributes |
|------|-------------------|
| `connection` | `user.name`, `user.id`, `user.hash`, `session.id`, `error.type` |
| `on_handshake_intention_packet` | `server.address`, `route`, `packet.intent` |
| `on_login_login_start` | `authenticated`, which is `true` if a cookie replaced the check at Mojang |
| `on_login_login_acknowledged` | `target.identifier`, `target.address` |
| `allocate`, with Agones in place of `discover` | `attempts`, how often Passage asked Agones for a server |

Calls to gRPC services are named after the method, such as `scrayosnet.passage.adapter.Discovery/GetTargets`.

Every connection creates a trace, including pings of the server list and health checks.

## Find the right trace

These examples use [TraceQL](https://grafana.com/docs/tempo/latest/traceql/), the query language of Grafana Tempo:

```txt
# All connections of a player
{ name = "connection" && span.user.name = "Alice" }

# Logins that took longer than two seconds
{ name = "connection" && span.user.id != nil && duration > 2s }

# Players who ran out of time
{ name = "connection" && span.error.type = "disconnect_timeout" }

# Logins without a check at Mojang
{ name = "on_login_login_start" && span.authenticated = true }
```

:::note[What counts as an error]
Only problems within Passage mark a trace as failed. If an adapter fails or a player gives up, the trace itself looks fine. Search for `error.type`, or for the [log messages](/advanced/observability/#logs) of failed adapters.
:::

## Follow players across servers

Passage puts the ID of the trace into the [session cookie](/advanced/cookies/#session-cookie). Your servers can read it there and add to the same trace:

```json
{
  "id": "a1b2c3d4-e5f6-4890-abcd-ef1234567890",
  "server_address": "mc.example.net",
  "server_port": 25565,
  "extra": {
    "traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
  }
}
```

`traceparent` follows the [W3C standard](https://www.w3.org/TR/trace-context/), so every OpenTelemetry library can read it. Extract the context from `extra` and use it as the parent of your own span, for example one that covers loading the player's data.

If one of your servers sends the player back to Passage, a new trace begins that contains a link to the previous one. The session ID stays the same, so `session.id` finds the entire visit. It ends when the player disconnects.

Players can change the cookie. Do not rely on it for anything but tracing.

## Identify Passage

| Attribute | Value |
|-----------|-------|
| `service.name` | `passage` |
| `service.namespace` | `scrayosnet` |
| `service.version` | The version of Passage. Up to 2.0.0-rc8, it is always `1.0.0` |
| `service.instance.id` | A random ID for every start |
| `deployment.environment.name` | The value of `otel.environment` |

Metrics and logs have these attributes too. Add your own with the environment variable `OTEL_RESOURCE_ATTRIBUTES`, for example the name of the pod.

## Keep fewer traces

A large network creates more traces than you want to store. The simplest way is to let Passage record only a part of them, here ten percent:

```bash
OTEL_TRACES_SAMPLER=parentbased_traceidratio
OTEL_TRACES_SAMPLER_ARG=0.1
```

That also drops nine out of ten interesting ones. A collector can decide after the connection has ended, and keep every slow login. This needs the `contrib` distribution of the collector, and all spans of a trace have to reach the same collector:

```yaml
# otel-collector.yaml
processors:
  tail_sampling:
    decision_wait: 130s # Longer than the timeout of Passage
    policies:
    - name: errors
      type: status_code
      status_code: { status_codes: [ERROR] }
    - name: slow
      type: latency
      latency: { threshold_ms: 2000 }
    - name: some-of-the-rest
      type: probabilistic
      probabilistic: { sampling_percentage: 10 }
```
