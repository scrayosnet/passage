---
title: Move From a Proxy
description: Replace your BungeeCord or Velocity proxy with Passage step by step. What changes, what takes the place of your plugins, and how to go back.
sidebar:
    order: 6
head:
  - tag: title
    content: Move from BungeeCord or Velocity to Passage
---

This guide takes a network from BungeeCord, Velocity or Gate to Passage. If you are not sure yet whether you should, read [when to use Passage](/overview/comparison/#when-to-use-passage) first.

:::tip[There is a smaller first step]
You can keep your proxy and put Passage [in front of it](/setup/examples/#in-front-of-a-proxy). All plugins keep working and your servers stay private.
:::

## 1. Find out what you will lose

Go through the plugins of your proxy and look for a replacement for each:

| Your proxy handles | With Passage |
|--------------------|--------------|
| Permissions, bans, whitelist | Plugins on every server, with a shared database |
| Global chat, parties, tab list | Plugins on your servers that exchange messages, for example over Redis |
| `/server`, `/hub` | A plugin that [transfers the player](/setup/backend-servers/#send-players-to-another-server) |
| Choice of a lobby | [Discovery](/adapters/target-discovery/) and [actions](/adapters/discovery-actions/) |
| Fallback after a crash | No replacement. Players see the server list |
| Older or newer clients through ViaVersion | ViaVersion on every server. Clients before 1.20.5 cannot join |
| Bedrock players through Geyser and Floodgate | They have no Java account, so Passage turns them away. Let them join a server with Geyser directly |

**Player data** stays as it is if your proxy used forwarding, because your servers already know the real UUIDs. Without forwarding, they used different ones, and you have to convert the data.

## 2. Try it with a separate server

A server cannot serve players from a proxy with forwarding and from Passage at the same time. Start with one that is not part of your network yet.

1. [Prepare the server](/setup/backend-servers/).
2. [Install Passage](/setup/installation/). If your proxy runs on the same machine, give Passage another port, for example `ports: ["25577:25565"]` in Docker.
3. Configure a route for a test hostname such as `new.example.net` that leads to this server.
4. Join `new.example.net:25577`, and let a few others try it from their networks.

Then check the plugins that you replaced.

## 3. Prepare the switch

- Lower the TTL of your DNS record to a few minutes, at least a day ahead.
- Open the ports of all servers in your firewall, and take care of [DDoS protection](/setup/backend-servers/#keep-them-safe).
- Write the routes for your real hostname and add all servers.
- If your hostname uses an `SRV` record, note that clients send [the hostname it points to](/reference/configuration/#match-hostnames) when they join. Your route has to match both.

## 4. Switch over

Your servers cannot be reached for a moment, so announce a short maintenance.

1. Stop the proxy.
2. Turn off forwarding on all servers, turn on `accepts-transfers` and `online-mode`, and restart them.
3. Start Passage on port 25565 and point your domain to it, if the address changes.
4. Join, and watch the log of Passage for a while.

To go back, undo the settings on your servers and start the proxy again. Keep its configuration for a few weeks.
