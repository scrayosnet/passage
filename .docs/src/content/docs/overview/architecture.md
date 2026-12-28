---
title: Architecture
description: 'What happens between the moment a player joins your Minecraft network and the moment they arrive on a server: login, configuration, discovery and transfer.'
sidebar:
    order: 3
head:
  - tag: title
    content: How a Minecraft Transfer Works in Passage
---

Passage is a single program that listens on one port. It speaks just enough of the Minecraft protocol to log a player in and send them on.

## From joining to playing

```mermaid
sequenceDiagram
    participant Player
    participant Passage
    participant Adapters
    participant Server as Your server

    Player->>Passage: Handshake with hostname
    Note over Passage: Finds the route
    Player->>Passage: Name and encryption key
    Passage->>Adapters: Who is this?
    Adapters-->>Passage: Verified profile
    Passage-->>Player: Login success
    Passage->>Adapters: Which servers are there?
    Adapters-->>Passage: Targets, filtered and sorted
    Passage-->>Player: Cookies and transfer
    Note over Player,Passage: Connection closed
    Player->>Server: Connects directly
```

1. **Connection.** Passage reads the player's real address if a load balancer passes it on, and checks the [rate limit](/reference/configuration/#rate-limiter) if there is one.
2. **Route.** The client sends the hostname that it connects to. With a DNS `SRV` record, that is [the name from the record](/reference/configuration/#match-hostnames). The first [route](/reference/configuration/#routes) that matches applies from here on. If there is none, Passage closes the connection.
3. **Version.** Clients older than 1.20.5 do not know transfers. Passage tells them which version they need.
4. **Authentication.** Passage and the client agree on a key, and the [authentication adapter](/adapters/authentication/) verifies the player. If the player arrives by transfer with a valid [cookie](/advanced/cookies/), this step is skipped. The connection is encrypted in any case.
5. **Discovery.** The [discovery adapter](/adapters/target-discovery/) returns the available servers. [Actions](/adapters/discovery-actions/) filter and sort them. The first one that is left wins.
6. **Transfer.** Passage stores its cookies on the client, sends the address of the server and closes the connection.

The client then connects to the server and logs in, just as if the player had entered that address in the first place. Passage neither contacts the server nor checks whether it is running.

If something goes wrong on the way, the player sees a message that you [can customize](/advanced/localization/).

### Pings of the server list

When a player opens the server list, the client opens a separate connection. Passage finds the route in the same way, asks the [status adapter](/adapters/status/) and answers. This has no connection to a later login.

## Adapters

Passage itself does not know who may play or which servers you have. It asks an adapter:

- **[Status](/adapters/status/)**: What does the server list show?
- **[Authentication](/adapters/authentication/)**: Who is this player?
- **[Discovery](/adapters/target-discovery/)**: Which servers are there?
- **[Actions](/adapters/discovery-actions/)**: Which of them does this player get?
- **[Localization](/advanced/localization/)**: What does the player read when turned away?

For each of them, you choose between built-in adapters and a service of your own. The [adapter overview](/adapters/) lists all of them. Every route has its own set. This way, one instance can serve your main network with Mojang and Agones, and a test server with a fixed address.

## What Passage remembers

Nothing about players. Everything Passage knows about a login disappears with the connection. What is left only makes things faster or safer:

- the results of the HTTP status and DNS adapters, which are refreshed in the background,
- the number of recent connections per IP address, for the rate limiter,
- and the key for the encryption with older clients.

None of it has to survive a restart, or be shared with other instances. That is why [running several of them](/advanced/scaling/) is easy.

The two things that have to outlive a connection are stored on the client, as [cookies](/advanced/cookies/): proof of who the player is, and an ID that ties together a visit to several servers.

## Where the time goes

For most logins, the check at Mojang takes the longest. Passage cannot speed it up, only avoid it with a cookie. After that come your own adapters. DNS and HTTP status are answered from memory, whereas gRPC services and Agones are asked for every login.

After the transfer, the client has to connect to your server and log in again. If that server runs in online mode, this includes a second check at Mojang.

A [trace](/advanced/tracing/) shows you the exact times for your network.

## If something fails

| What fails | What happens |
|------------|--------------|
| Mojang or your authentication service | New players cannot join, except for those with a valid cookie |
| The status service | The server appears offline in the list. With `http`, the last result remains |
| A service hangs instead of failing | Players wait until the [`timeout`](/reference/configuration/#timeout) |
| The discovery service or an action | New players read that [no server is available](/advanced/localization/#disconnect_no_target). With `dns_discovery`, the last result remains |
| Passage | New players cannot join. Those on a server keep playing |
| The chosen server | The player sees a connection error in the client. Passage does not notice |

To avoid the last case, only return servers from your discovery that are actually ready.
