---
title: Security
description: How Passage verifies players and encrypts connections, and what you have to take care of yourself, such as firewalls and the secret for cookies.
sidebar:
    order: 4
head:
  - tag: title
    content: Security of a Minecraft Network with Passage
---

Passage decides who enters your network. This page explains how it does that, what you can rely on, and what you have to do yourself.

## Checklist

- Use `mojang` [authentication](/adapters/authentication/) on every public route. It is the default.
- Let every server verify its players: with `online-mode=true`, or by [checking the cookie](/advanced/cookies/#check-it-on-your-servers). Players can always connect to your servers directly.
- Keep the [`auth_secret`](/reference/configuration/#auth_secret) out of your repository, and only share it with servers that need it.
- Turn on the [rate limiter](/reference/configuration/#rate-limiter).
- Turn on [PROXY protocol](/reference/configuration/#proxy-protocol) only if every connection comes through your load balancer.
- Keep [gRPC services](/advanced/grpc-adapters/#run-it-in-production) in a private network. The traffic is not encrypted.

## How a login works

Mojang vouches for every player, in the same way as for a normal server in online mode:

```mermaid
sequenceDiagram
    participant Player
    participant Passage
    participant Mojang

    Player->>Passage: Name
    Passage->>Player: Public key
    Note over Player: Creates a secret for this connection
    Player->>Mojang: I am joining the server with this hash
    Player->>Passage: The secret, encrypted
    Passage->>Mojang: Did this player join with this hash?
    Mojang-->>Passage: Yes, with UUID and skin
    Passage-->>Player: Login success
```

The hash is calculated from the key exchange. If someone intercepts the connection and swaps the keys, the two hashes differ and Mojang does not confirm the player. Passage never gets to see the player's password or access token.

With a different authentication adapter, your service takes the place of Mojang in the second half. From the key exchange on, the connection is [encrypted](#encryption-in-detail).

## Cookies

With an `auth_secret`, Passage signs a [cookie](/advanced/cookies/#authentication-cookie) that vouches for the player at other servers.

- Players can read it, but not change it. The signature is an HMAC-SHA256.
- It contains the player's IP address and is only valid for the same address.
- It expires, after 6 hours by default.
- Anyone with the secret can create valid cookies for any player.

:::danger[Do not mix test routes and the secret]
If one route uses `disabled` or `fixed` authentication, Passage signs cookies for people who only claim to be someone. The cookie says so, and Passage does not accept it on routes with another authentication. Your servers have to [check this themselves](/advanced/cookies/#check-it-on-your-servers). Up to 2.0.0-rc8, the cookie does not say it, and all routes and servers with the same secret accept it. The safest way is to run such routes on a separate instance without a secret.
:::

The [session cookie](/advanced/cookies/#session-cookie) is not signed. Never base a decision on it.

## Signed chat

Since 1.19, clients sign their messages, so that nobody can change them unnoticed. Modern proxies pass signed messages on, but run into trouble as soon as a plugin wants to change or suppress one. Passage never sees any messages. Whether signatures are required is up to your server, with `enforce-secure-profile`.

The option [`enforces_secure_chat`](/adapters/status/#fixed-default) of the status adapter only determines what the server list claims about that. Set it to match your servers.

## What Passage knows about players

Passage processes the name, UUID, skin and IP address of every player, as well as their language and other client settings. It does not store any of this, but it does appear in [logs and traces](/advanced/observability/#personal-data).

## Players without a Minecraft account

Passage does not support them. `disabled` authentication lets everyone in under any name, including those of your admins, and is meant for testing only. A service of your own does not help either, because the client contacts Mojang before Passage asks the service.

## Encryption in detail

Everything after the key exchange is encrypted with AES-128 in CFB8 mode, as Minecraft prescribes. How both sides agree on the key depends on the version of the client:

| | Up to 26.3 | From 26.4 |
|---|---|---|
| Key exchange | The client chooses a key and encrypts it with the RSA key of Passage | Both sides derive the key with X25519 |
| Lifetime of Passage's key | Until Passage restarts. 1024 bits | One login |
| Encryption starts | Right after the key exchange | After the player has been verified |
| Later decryption of recorded traffic | Possible for someone who obtains the RSA key | Not possible, because the keys no longer exist |

Older clients expect RSA with 1024 bits, so Passage cannot use a longer key. This key is generated when it is first needed and never written to disk.

The encryption ends with the transfer. The connection to your server is a new one, which that server encrypts if it runs in online mode.

<details>
<summary>Details of the key exchange from 26.4 on</summary>

1. Passage sends a fresh X25519 key, a random salt, and whether the client should contact Mojang. It should not if a cookie has already proven who the player is, or if the route uses `disabled` or `fixed` authentication.
2. The client answers with its own X25519 key and a signature. This is an HMAC-SHA256 over the protocol version, the salt, both keys, both names and the question of whether to contact Mojang. If any of it was changed on the way, Passage closes the connection.
3. Both sides derive the shared secret, and from it with HKDF-SHA256 one AES key for each direction and the keys for the signatures.
4. The hash for Mojang is derived from both public keys. Authentication services receive it as `server_hash`.
5. When the player has been verified, Passage asks the client to turn on encryption. The client confirms, and both directions are encrypted from then on.

</details>

## Report a vulnerability

Please do not open a public issue. Write to [security@scrayos.net](mailto:security@scrayos.net) instead, as described in our [security policy](https://github.com/scrayosnet/passage/blob/main/SECURITY.md).
