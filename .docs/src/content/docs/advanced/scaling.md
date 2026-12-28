---
title: Scaling and High Availability
description: Run several instances of Passage behind a load balancer, update them without a gap and see how many logins one instance handles.
sidebar:
    order: 6
---

Passage is busy only while players log in. Once they are on a server, they no longer cost anything. How much capacity you need depends on how many people join per second, not on how many are online.

One instance is therefore enough for many networks. The better reason to run several is that nobody can join while the only one is down.

```mermaid
flowchart LR
    P[Players] --> L[TCP load balancer]
    L --> A[Passage]:::passage
    L --> B[Passage]:::passage
    P -.->|after the transfer| S[Your servers]
```

## Run several instances

Start as many as you like and put any TCP load balancer in front. The instances do not know about each other and need no shared database. A few things to get right:

- **Same configuration.** Give all of them the same file and the same [`auth_secret`](/reference/configuration/#auth_secret). Otherwise one instance does not accept the cookies of another, and players are checked with Mojang again.
- **Real player addresses.** The rate limiter and the cookie need them. Preserve the source address or use [PROXY protocol](/reference/configuration/#proxy-protocol).
- **Rate limits add up.** Every instance counts for itself. Divide the limit by the number of instances if you need an exact total.
- **No sticky sessions.** Players can reach a different instance each time.

DNS with several addresses works too, but clients keep trying an instance that is down until the record expires.

## Update without a gap

Players who are already on a server do not notice an update. Those who are logging in at that moment do: when Passage stops, it accepts no new connections and disconnects them with [`disconnect_restart`](/advanced/localization/#disconnect_restart). This message has no built-in text. Before you add one, note that [your messages replace all of the built-in ones](/advanced/localization/#write-your-own-messages).

To avoid these interruptions as well, let the load balancer stop sending players first. In Kubernetes, a short pause before the shutdown does this. The Helm chart does not have an option for it yet, so this is for your own manifests:

```yaml
# Part of a Deployment
strategy:
  rollingUpdate:
    maxUnavailable: 0
    maxSurge: 1
template:
  spec:
    containers:
    - name: passage
      lifecycle:
        preStop:
          sleep:
            seconds: 15
```

Use the `sleep` action as shown, which Kubernetes supports from 1.30 on. A command does not work, because the image has no shell.

## Survive the loss of a node

Spread the instances over several nodes, as shown in the [Kubernetes guide](/setup/kubernetes/#run-several-instances). In addition, a disruption budget keeps Kubernetes from emptying all of these nodes at once during maintenance. Use it only with at least two instances, or the node can no longer be emptied at all:

```yaml
apiVersion: policy/v1
kind: PodDisruptionBudget
metadata:
  name: passage
  namespace: passage
spec:
  minAvailable: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: passage
```

Your adapters matter just as much. If the only discovery service is down, no instance of Passage can send players anywhere.

## Scale automatically

The Helm chart can create an autoscaler:

```yaml
# values.yaml
resources:
  requests:
    cpu: 250m
    memory: 64Mi
  limits:
    cpu: "1"
    memory: 256Mi

autoscaling:
  enabled: true
  minReplicas: 2
  maxReplicas: 10
  targetCPUUtilizationPercentage: 70
```

The percentage refers to the CPU request. The chart's default of 10m is so low that a few logins would already start new instances, so raise it. Raise the limit as well, which is 100m by default. Kubernetes rejects a request above it.

Do not scale by memory, which hardly depends on the load. To react to an event before the CPU does, scale by `listener_requests` or `transfer_connections` with [KEDA](https://keda.sh/) or the Prometheus adapter.

## How much do I need?

Passage itself needs little. The [load test](https://github.com/scrayosnet/passage/blob/main/benches/logins.rs) reaches these numbers on an Apple M4:

| | Ten cores | One thread |
|---|---|---|
| Logins per second | 8,000 | 1,600 |
| 1,000 players at the same moment | up to 0.3 s | up to 2.1 s |
| Memory at the peak | 23 MB | 21 MB |

Do not plan with them directly. The players run on the same machine and are not checked at Mojang, and a rented server is usually slower. You can run the test on your own hardware with `cargo bench --bench logins`.

In practice, the cost of a login depends mostly on your adapters, and a slow one keeps connections open for longer. So measure your own setup:

1. Start with two instances and the resources above.
2. Watch CPU usage and [`adapter_duration`](/advanced/observability/#metrics) when many players join, for example after a restart of your network.
3. Add instances if the CPU is the limit. If an adapter is, more instances only put more load on it.

Leave some headroom for memory. A flood of connections needs far more than normal operation.

## Several regions

Run Passage in each region and let GeoDNS send players to the nearest one. That speeds up the login. For the game itself, only the distance to the server counts, so each region should also prefer its own servers. The [example setups](/setup/examples/#several-regions) contain a configuration for this.

## Defend against floods

- Turn on the [rate limiter](/reference/configuration/#rate-limiter). It stops single addresses, not large botnets.
- Put a DDoS protection for TCP in front of Passage. Protection for websites does not work, because Minecraft does not use HTTP.
- Protect your [backend servers](/setup/backend-servers/#keep-them-safe) as well. Their addresses are public.
