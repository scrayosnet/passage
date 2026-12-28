---
title: Localization
description: Write the messages that players read when Passage turns them away, in as many languages as you like.
sidebar:
    order: 1
---

When Passage cannot send a player on, it says why. The localization adapter turns the reason, for example `disconnect_no_target`, into a text. Every [route](/reference/configuration/#routes) can have its own texts.

Passage has built-in texts in English, German, Spanish, French, Russian and Simplified Chinese for all but two of its [messages](#messages).

## Write your own messages

```yaml
routes:
- hostname: '^mc\.example\.net$'
  localization:
    type: fixed
    default_locale: "en_us"
    messages:
      en:
        disconnect_no_target: '{"text":"All lobbies are full. Please try again in a minute.","color":"yellow"}'
        disconnect_timeout: "That took too long. Please join again."
        disconnect_restart: "We are restarting. Please join again."
        disconnect_unauthenticated: "We could not verify your account. Please restart your game."
        disconnect_invalid_session: "Your login could not be verified. Please join again."
        disconnect_unsupported: '{"text":"Please join with Minecraft {preferred}.","color":"red"}'
      de:
        disconnect_no_target: '{"text":"Alle Lobbys sind voll. Bitte versuche es gleich noch einmal.","color":"yellow"}'
        disconnect_timeout: "Das hat zu lange gedauert. Bitte verbinde dich erneut."
        disconnect_restart: "Wir starten gerade neu. Bitte verbinde dich erneut."
```

:::caution[Your messages replace all of the built-in ones]
As soon as you set `messages`, none of the built-in texts are left. Define every message at least for your `default_locale`. A missing one shows up as its name, for example `disconnect_timeout`. Without `disconnect_unsupported`, old clients report a protocol error.
:::

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `default_locale` | string | `"en_US"` | Language for everyone whose own language is not defined |
| `messages` | map | *built-in texts* | Texts by language, then by message |
| `warn_unknown_keys` | boolean | `true` | Logs a warning if a message is missing |

## Messages

Players report their language only after they have logged in. Until then, Passage uses the `default_locale`.

| Message | When | Language | Built in |
|---------|------|----------|----------|
| [`disconnect_no_target`](#disconnect_no_target) | There is no server for the player | the player's | yes |
| [`disconnect_timeout`](#disconnect_timeout) | The connection took too long | depends on when it happens | yes |
| [`disconnect_restart`](#disconnect_restart) | Passage shuts down | depends on when it happens | no |
| [`disconnect_unauthenticated`](#disconnect_unauthenticated) | The player could not be verified | default | yes |
| [`disconnect_invalid_session`](#disconnect_invalid_session) | The encryption could not be set up | default | no |
| [`disconnect_unsupported`](#disconnect_unsupported) | The client is older than 1.20.5, or a snapshot | default | yes |

### `disconnect_no_target`

Discovery returned no server, the actions filtered out all of them, or one of these adapters failed.

### `disconnect_timeout`

The login exceeded the [`timeout`](/reference/configuration/#timeout), or the client did not answer a keep-alive within 16 seconds while Passage was looking for a server.

### `disconnect_restart`

Passage is shutting down while the player is still logging in. Without a text of your own, they read the word `disconnect_restart`. Players who are already on a server do not notice anything.

### `disconnect_unauthenticated`

Mojang or your own authentication service did not confirm the player, or could not be reached.

### `disconnect_invalid_session`

The client's part of the key exchange was wrong. This hints at a broken or modified client.

### `disconnect_unsupported`

The client is too old for transfers, or a snapshot or pre-release, which Passage does not support. `{preferred}` is replaced with the `name` from the [status adapter](/adapters/status/) of the route. That name is `Passage` by default, so set it to the versions you support, such as `1.20.5+`.

## Text format

A message is either plain text or a JSON text component, which allows for colors and line breaks:

```yaml
localization:
  type: fixed
  default_locale: "en_us"
  messages:
    en:
      disconnect_no_target: '{"text":"","extra":[{"text":"No server available\n","color":"yellow"},{"text":"Please try again later","color":"gray"}]}'
      # ...followed by all of the other messages
```

The [text component generator](https://minecraft.wiki/w/Text_component_format) of the Minecraft Wiki explains all options.

:::caution[Use plain text for messages during login up to 2.0.0-rc8]
In these versions, `disconnect_unauthenticated` and `disconnect_invalid_session` are not parsed as JSON, and neither are `disconnect_timeout` and `disconnect_restart` if they happen before the login is complete. The same goes for messages from a gRPC authentication service. Players would see the raw `{"text":...}`. This also affects the built-in text of `disconnect_unauthenticated`. `disconnect_unsupported`, on the other hand, has to be JSON.
:::

:::caution[Limits of the JSON format]
- The message has to be an object, so it starts with `{`. Lists and invalid JSON are shown as they are.
- Up to 2.0.0-rc8, only use text values. `true`, `false`, a number or invalid JSON closes the connection without a message.
:::

## How the language is chosen

Minecraft reports languages as `de_at` or `pt_br`. Passage looks for the first language that has the message, from the most to the least specific:

1. the player's exact language, such as `de_at`
2. the language without the region, `de`
3. the `default_locale`, in the same two steps

- `zh_cn`, `zh-CN` and `zh_CN` all mean the same. Up to 2.0.0-rc8, only the lowercase form with an underscore is found.
- A regional language only needs the messages that differ. Up to 2.0.0-rc8, the search stops at the first language that is defined, even if it lacks the message.

To test your texts, change the language in Minecraft and connect while no target is available.

## Custom messages

[Authentication](/adapters/authentication/#grpc) and [action](/adapters/discovery-actions/#grpc-action) services can turn players away for reasons of their own. They return the name of a message, which you define like any other:

```yaml
localization:
  type: fixed
  default_locale: "en_us"
  messages:
    en:
      disconnect_queue_full: '{"text":"The queue is full.","color":"yellow"}'
      # ...followed by all of the other messages
```

A service can also return a finished text instead of a name. Passage shows it as it is. Set `warn_unknown_keys: false` in that case, otherwise every use logs a warning.

## gRPC adapter

If your texts live in a translation system, let a service look them up:

```yaml
localization:
  type: grpc
  address: "http://localization-service:50051"
```

The service implements [`Localization`](/reference/grpc-protocol/#localization-service-localizationproto). If it fails, the player sees the name of the message.
