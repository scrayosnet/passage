---
title: Status Adapter
description: 'Configure what players see in the Minecraft server list: the message of the day, icon and player count, fixed or fetched over HTTP or gRPC.'
sidebar:
    order: 1
head:
  - tag: title
    content: 'Status Adapter: MOTD and Server List | Passage'
---

The status adapter answers the ping of the server list: the message of the day, the player count, the version and the icon. It never decides who may join.

## Fixed (default)

A status written down in the configuration.

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: fixed
    name: "1.20.5+"
    description: '{"text":"Welcome to Example Network","color":"gold"}'
    favicon: "data:image/png;base64,..."
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `name` | string | `"Passage"` | Version label. Players see it if their version is not compatible, and it is the `{preferred}` version in the [message for outdated clients](/advanced/localization/#disconnect_unsupported) |
| `description` | string | `"\"Minecraft Server Transfer Router\""` | Message of the day, as a [JSON text component](#message-of-the-day) |
| `favicon` | string | Passage logo | 64×64 PNG as a data URI |
| `enforces_secure_chat` | boolean | `true` | Tells the client that the server requires signed chat |
| `preferred_version` | integer | `778` | [Protocol version](#protocol-versions) reported to clients outside of the range below |
| `min_version` | integer | `0` | Lowest compatible protocol version |
| `max_version` | integer | `1000` | Highest compatible protocol version |

The fixed adapter cannot show player counts. Use `http` or `grpc` for that.

### Message of the day

`description` is a string that contains JSON. Single quotes around it save you from escaping:

```yaml
# Plain text. The inner quotes are part of the JSON.
description: '"Welcome!"'
```

```yaml
# Two lines with colors
description: '{"text":"","extra":[{"text":"Example Network\n","color":"gold","bold":true},{"text":"Season 4 is live","color":"gray"}]}'
```

:::caution
If the text is not valid JSON, Passage starts anyway and shows no message at all. `description: "Welcome!"` is such a case, because the inner quotes are missing.
:::

### Icon

Turn a 64×64 PNG into a value for `favicon`:

```bash
echo "data:image/png;base64,$(base64 < server-icon.png | tr -d '\n')"
```

:::caution[Keep it below about 20 KB]
Minecraft does not accept a status of more than 32,767 characters, and the icon takes up most of it. Passage does not send a longer one, so your server appears offline. Up to 2.0.0-rc8, the status also has to fit into [`max_packet_length`](/reference/configuration/#max_packet_length), or your server appears offline. There, keep the icon below 7 KB or raise the limit.
:::

### Protocol versions

A client whose protocol version lies between `min_version` and `max_version` sees the server as compatible. Any other client is told `preferred_version` and sees `name` in red. If you change the range, set `preferred_version` to a version within it. Otherwise clients that happen to have version `778` still look compatible. Either way the player can still try to join: these fields only affect the server list.

| Minecraft | Protocol |
|-----------|----------|
| 26.4 | `778` |
| 26.3 | `777` |
| 26.2 | `776` |
| 26.1 | `775` |
| 1.21.11 | `774` |
| 1.21.9 | `773` |
| 1.21.6 | `771` |
| 1.21.2 | `768` |
| 1.21 | `767` |
| 1.20.5 | `766` |

The [Minecraft Wiki](https://minecraft.wiki/w/Protocol_version) has the full list. Passage itself needs at least `766`, the first version with the transfer packet, and turns older clients away at login.

## HTTP

Fetches the status from a web service, for example to show how many players are online across all of your servers.

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: http
    address: "https://api.example.net/minecraft/status"
    cache_duration: 30
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `address` | string | `"http://localhost:8080"` | URL that answers a GET request |
| `cache_duration` | integer | `60` | Seconds between two requests. Has to be greater than 0 |

Passage polls the URL in the background and answers every ping from memory, so a slow service never slows down the server list. If a request fails, the last good status stays and a warning is logged. If there has not been a good one yet, the status is empty.

### Response

```json
{
  "version": { "name": "1.20.5+", "protocol": 778 },
  "players": { "online": 42, "max": 100, "sample": [] },
  "description": "{\"text\":\"Welcome!\",\"color\":\"gold\"}",
  "favicon": "data:image/png;base64,...",
  "enforcesSecureChat": true
}
```

`version.protocol` and `description` are required, although `description` may be `null`. If you send `players`, it needs `online` and `max`. Everything else may be left out.

:::caution[`description` is a string, not an object]
As in the configuration, the text component is JSON inside of a string. A nested object such as `"description": {"text": "..."}` makes the whole response invalid.
:::

:::caution[Only one version looks compatible]
Every client gets the same `version.protocol`. Those with a different version see your version label in red, although they can still join. If your network accepts several versions, use [gRPC](#grpc), which can answer each client with its own.
:::

## gRPC

Asks your own service on every ping. Use it if the answer depends on who is asking, for example on the client's version or address.

```yaml
routes:
- hostname: '^mc\.example\.net$'
  status:
    type: grpc
    address: "http://status-service:50051"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `address` | string | *required* | URL of the service, including `http://` |

The service implements [`Status`](/reference/grpc-protocol/#status-service-statusproto). Answers are not cached, so keep it fast. The [guide to custom adapters](/advanced/grpc-adapters/) contains a complete status service.
