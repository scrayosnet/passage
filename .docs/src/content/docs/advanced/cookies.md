---
title: Cookies
description: What Passage stores on the client, and how your servers can use it to recognize players without asking Mojang.
sidebar:
    order: 2
head:
  - tag: title
    content: Minecraft Cookies for Transferred Players | Passage
---

Since 1.20.5, a server can store small pieces of data on the client, which keeps them during a transfer. Passage uses two of these cookies:

| Cookie | Purpose | Signed | Requires |
|--------|---------|--------|----------|
| `passage:authentication` | Proves who the player is | yes | [`auth_secret`](/reference/configuration/#auth_secret) |
| `passage:session` | Ties the servers a player visits together | no | nothing |

Passage itself uses the authentication cookie when one of your servers sends a player back to it. Your Minecraft servers can use it too, but **only with a plugin that you write yourself**. There is no ready-made one yet. If you want neither, keep `online-mode=true` on your servers and skip this page.

The client forgets its cookies when it disconnects. They only live as long as the player moves from server to server by transfer.

```mermaid
sequenceDiagram
    participant Player
    participant Passage
    participant Lobby

    Player->>Passage: Joins from the server list
    Note over Passage: Checks the player with Mojang
    Passage-->>Player: Stores the cookies, sends transfer
    Player->>Lobby: Connects by transfer
    Lobby->>Player: Asks for the cookie
    Player-->>Lobby: The authentication cookie
    Note over Lobby: Checks the signature instead of asking Mojang
```

## Authentication cookie

Without this cookie, every server in online mode has to ask Mojang again after a transfer. The cookie saves that step. It says "Passage has verified this player", signed with a secret that only Passage and your servers know.

### Turn it on

Generate a secret and store it where Passage looks for it:

```bash
openssl rand -base64 32 | tr -d '\n' > config/auth_secret
chmod 600 config/auth_secret
```

All Passage instances and all servers that check the cookie need the same secret. It is used byte for byte, so a line break at the end would be part of it. To store it elsewhere, set `AUTH_SECRET_FILE` to the path. With Docker on Linux, also run `sudo chown 65534 config/auth_secret`, because the container uses an unprivileged user. For Kubernetes, see [Store the secret](/setup/kubernetes/#store-the-secret).

:::danger[Treat the secret like a master key]
Whoever has it can log in as any player. Do not commit it, and do not use it on an instance that has a route with `disabled` or `fixed` [authentication](/adapters/authentication/). Passage would sign cookies for unverified players there, and servers that do not [check the authentication](#check-it-on-your-servers) would accept them.
:::

### When Passage uses it

Passage asks for the cookie if a player arrives by transfer, for example because a server sent them back to the lobby. If the cookie is valid, the check at Mojang is skipped. The connection is encrypted either way.

A cookie is valid if

- its signature is correct,
- it was written less than [`auth_cookie_expiry`](/reference/configuration/#auth_cookie_expiry) seconds ago, 6 hours by default,
- the player still has the same IP address,
- and it was issued under the same [authentication](/adapters/authentication/) as the one of the route. With gRPC, this means the same service, and a player who joined with the same hostname and port. Up to 2.0.0-rc8, Passage does not check this.

Otherwise the player goes through the normal check, without noticing. Players who join from the server list always do.

### Contents

The cookie consists of 32 bytes with the HMAC-SHA256 signature, followed by JSON:

```json
{
  "timestamp": 1767225600,
  "client_addr": "198.51.100.7:54321",
  "user_name": "Alice",
  "user_id": "8667ba71-b85a-4004-af54-457a9734eed7",
  "target": "lobby-1",
  "profile_properties": [
    { "name": "textures", "value": "...", "signature": "..." }
  ],
  "extra": { "authentication": "mojang" }
}
```

| Field | Description |
|-------|-------------|
| `timestamp` | When the cookie was written, in seconds since 1970 |
| `client_addr` | IP address and port of the player |
| `user_name`, `user_id` | Name and UUID |
| `target` | [Identifier](/adapters/target-discovery/#what-a-target-looks-like) of the server the player was sent to. May be missing or `null` |
| `profile_properties` | Skin and cape. The `signature` may be `null` |
| `extra` | `authentication` names how Passage verified the player: `mojang`, `disabled`, or a value that starts with `fixed` or `grpc:`. It is missing up to 2.0.0-rc8. Otherwise free for your own servers |

Passage writes a new cookie before every transfer. It keeps the name, UUID and skin and sets the rest anew. In `extra`, only `authentication` remains. If that was missing, it stays missing, and the `timestamp` stays the same.

### Check it on your servers

A server that trusts the cookie runs with `online-mode=false` and has to do all of the checks itself. The connection to such a server is not encrypted, because Minecraft only does that in online mode.

1. Request `passage:authentication` from the client during the login, on Paper with `PlayerLoginConnection.retrieveCookie`. Refuse the player if there is none.
2. Verify the signature, which is the HMAC-SHA256 of everything after the first 32 bytes.
3. Parse the rest as JSON.
4. Refuse cookies that are too old, going by `timestamp`.
5. Compare the IP address in `client_addr` with that of the connection. Ignore the port, which always differs.
6. Compare `target` with the name of this server, and `user_id` with the player who is logging in.
7. Refuse cookies if `authentication` in `extra` is not what you expect, usually `mojang`. Up to 2.0.0-rc8, it is always missing.

```java
static byte[] verify(byte[] cookie, byte[] secret) throws GeneralSecurityException {
    if (cookie.length < 32) return null;
    Mac mac = Mac.getInstance("HmacSHA256");
    mac.init(new SecretKeySpec(secret, "HmacSHA256"));
    mac.update(cookie, 32, cookie.length - 32);

    byte[] signature = Arrays.copyOf(cookie, 32);
    if (!MessageDigest.isEqual(signature, mac.doFinal())) return null;
    return Arrays.copyOfRange(cookie, 32, cookie.length); // the JSON
}
```

If you do not need this, keep `online-mode=true`. The server then asks Mojang itself and needs no cookie. See [Prepare your backend servers](/setup/backend-servers/).

### Choose the expiry

The age counts from the moment the cookie was written, not from the player's last action. After an hour on a server, the cookie is an hour old.

- **If only your servers use it** right after a transfer from Passage, 60 seconds are plenty.
- **If players return to Passage** and should skip the check at Mojang then, the expiry has to be longer than they usually stay on a server. Alternatively, let the server write a fresh cookie right before it sends them back. Copy `extra` from the old one. Passage trusts a cookie without `authentication` on every route, but does not extend it.

Shorter is safer. When the client shows the cookie, the connection is not encrypted yet. Someone who records it could use it from the same IP address until it expires.

### Change the secret

Do this when you update from 2.0.0-rc8 or older, if a route with `disabled` or `fixed` authentication has ever used the secret. Cookies from these versions do not say so.

Replace it on all instances and servers at the same time. Existing cookies become invalid at once, and players are checked with Mojang again. As long as servers have different secrets, those that run in offline mode refuse the players.

## Session cookie

`passage:session` gives a visit an ID that stays the same across all transfers, so that you can find a player's path through your network in logs and traces.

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

| Field | Description |
|-------|-------------|
| `id` | Random ID of the visit |
| `server_address`, `server_port` | What the player originally connected to |
| `extra` | Trace of the last connection to Passage, if [tracing](/advanced/tracing/#follow-players-across-servers) is on |

:::caution[Not signed]
Players can change this cookie. Use it for logs and statistics, never to decide what someone is allowed to do.
:::

## If you write cookies yourself

- A cookie can hold up to 5,120 bytes.
- `extra` maps text to text. Numbers or nested objects are not allowed.
- All fields are required, except for `target` and `extra`.
- Passage closes the connection if it cannot read a session cookie, or an authentication cookie with a valid signature. Stick to the formats above.

## The cookie does not work?

| Symptom | Check |
|---------|-------|
| The client has no authentication cookie | `auth_secret` is not set. Passage only complains about a missing file if `AUTH_SECRET_FILE` is set |
| Servers reject the signature | The secrets differ, often by a line break at the end of a file |
| Passage still asks Mojang | The player joined from the server list, or the cookie is older than `auth_cookie_expiry` |
| It fails for some players only | Their IP address differs. This happens if one side is reached over IPv4 and the other over IPv6, or if a load balancer hides the address and [PROXY protocol](/reference/configuration/#proxy-protocol) is off |

With `RUST_LOG=passage=debug`, Passage logs whether it accepted a cookie.
