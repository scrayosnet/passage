---
title: Authentication Adapter
description: 'Configure how Passage verifies who is connecting: with Mojang, with your own service over gRPC, or not at all.'
sidebar:
    order: 2
---

The authentication adapter decides whether a player really is who their client claims. It runs on every login, unless the player arrives by transfer with a valid [authentication cookie](/advanced/cookies/#authentication-cookie).

## Mojang (default)

Asks Mojang's session server, just like a server in online mode does. Use it for every public network. Since it is the default, you can leave the `authentication` section out.

```yaml
routes:
- hostname: '^mc\.example\.net$'
  authentication:
    type: mojang
```

1. Passage and the client agree on an encryption key.
2. The client tells Mojang that it is joining this very connection.
3. Passage asks Mojang whether that is true and receives the player's UUID, name and skin.

If Mojang does not confirm the player or cannot be reached, the player reads [`disconnect_unauthenticated`](/advanced/localization/#disconnect_unauthenticated). The [security page](/overview/security/#how-a-login-works) explains the exchange in detail.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `server_id` | string | `""` | Part of the hash sent to Mojang, up to 20 characters. There is no need to set it |

:::caution[Keep `server_id` empty up to 2.0.0-rc8]
These versions do not announce the value to the client. With anything but an empty string, the hashes differ and clients up to 26.3 cannot log in.
:::

## Disabled

Believes whatever the client says. The connection is still encrypted, but nobody checks the name or the UUID.

```yaml
routes:
- hostname: '^test\.example\.net$'
  authentication:
    type: disabled
```

:::danger[Anyone can join as anyone]
Use this only for local development. Never combine it with an [`auth_secret`](/reference/configuration/#auth_secret) that a public route or a backend server also uses: Passage signs cookies for these unverified players too, and everything that trusts the secret accepts them.
:::

## Fixed

Turns every player into the same one. Useful for automated tests.

```yaml
routes:
- hostname: '^dev\.example\.net$'
  authentication:
    type: fixed
    profile:
      id: "069a79f4-44e9-4726-a5be-fca90e38aaf5"
      name: "Notch"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `profile` | object | *none* | The profile everyone gets. Without it, every player is rejected with the message `no_profile` |
| `profile.id` | UUID | *required* | UUID of the player |
| `profile.name` | string | *required* | Name of the player |
| `profile.properties` | array | `[]` | Skin and cape, each with `name`, `value` and an optional `signature` |
| `profile.profileActions` | array | `[]` | Mojang's moderation flags for the account |

The warning about `disabled` applies here as well.

## gRPC

Lets your own service decide, for example to check a ban list or your own account system.

```yaml
routes:
- hostname: '^mc\.example\.net$'
  authentication:
    type: grpc
    address: "http://auth-service:50051"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `address` | string | *required* | URL of the service, including `http://` |

The service implements [`Authentication`](/reference/grpc-protocol/#authentication-service-authenticationproto). It answers with a profile to let the player in, or with a [message key](/advanced/localization/#custom-messages) to turn them away.

:::caution[Your service replaces the Mojang check]
The name and UUID in the request are what the client claims. If your service does not ask the session server itself, nobody does. The [guide to custom adapters](/advanced/grpc-adapters/#authenticate-players) shows how to verify a player. To run extra checks *after* Mojang has confirmed the player, keep `mojang` and add a [gRPC action](/adapters/discovery-actions/#grpc-action) instead.
:::

## Let only some players in

A whitelist is not a matter of authentication. Keep `mojang`, so that names and UUIDs can be trusted, and add a [player allow filter](/adapters/discovery-actions/#player-allow-filter) to the route.
