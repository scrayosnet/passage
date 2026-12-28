---
title: Prepare Your Backend Servers
description: The settings your Minecraft servers need, so that players can be transferred to them safely, including accepts-transfers and online mode.
sidebar:
    order: 5
head:
  - tag: title
    content: Prepare Paper and Vanilla Servers for Transfers | Passage
---

After a transfer, players are connected to your server directly. Passage is no longer involved. This changes a few things if your servers used to sit behind a proxy. [Move from a proxy](/setup/migration/) covers the whole process.

## Settings

Change these in `server.properties` and restart the server:

```properties
# Let players in who arrive by transfer. This is off by default.
accepts-transfers=true

# Verify every player with Mojang.
online-mode=true
```

Without `accepts-transfers`, the server disconnects everyone Passage sends to it.

If the server was behind a proxy before, turn off the forwarding of player data. The server would otherwise wait for a proxy that no longer exists:

- **Spigot and Paper**: `bungeecord: false` in `spigot.yml`
- **Paper with Velocity**: `velocity.enabled: false` under `proxies` in `config/paper-global.yml`

The server has to run Minecraft 1.20.5 or newer and support the version of your players. Passage does not translate between versions.

## Make them reachable

The player's client connects to exactly the `address` of the [target](/adapters/target-discovery/#what-a-target-looks-like):

| Players connect from | Address |
|----------------------|---------|
| The internet | Public IP address and port |
| Your local network | LAN address |
| The same computer, for testing | `127.0.0.1`, with a port other than Passage's `25565` |

Several servers can share one IP address on different ports. Open each of these ports in your firewall. To test one, run this on a player's computer, not on the server:

```bash
nc -vz 203.0.113.10 25565
```

On Windows, use PowerShell: `Test-NetConnection 203.0.113.10 -Port 25565`.

## Keep them safe

A proxy hides your servers. Passage does not. Everyone who has been transferred knows the address and can connect to it again without Passage.

- **Keep `online-mode=true`.** The server then verifies every player itself, no matter where they come from. This is the simplest safe setup.
- **Use `online-mode=false` only if the server [checks the authentication cookie](/advanced/cookies/#check-it-on-your-servers)** and refuses everyone without a valid one. Otherwise anyone can join under any name, including those of your admins.
- **Repeat important rules on the server.** A ban or a whitelist in Passage only applies to players who come through Passage.
- **Protect every server against attacks.** DDoS protection for Passage alone does not cover them.

## Send players to another server

There is no proxy left that could offer `/server`. Your servers move players themselves:

```txt
/transfer mc.example.net 25565 Alice
```

This built-in command (permission level 3) sends Alice back to Passage, which picks a server just like at the first login. That may well be the one she comes from. Plugins can do the same, on Paper for example with `player.transfer(host, port)`. To let players choose a game mode, give each mode a hostname and a [route](/reference/configuration/#routes) of its own and transfer them there.

If a server stops or crashes, its players are disconnected and see the server list. To avoid this for planned restarts, transfer everyone to another server first.
