---
title: Kubernetes
description: Run Passage on Kubernetes with several instances, a stored secret and Minecraft servers that Agones starts for you.
sidebar:
    order: 7
head:
  - tag: title
    content: Run a Minecraft Network on Kubernetes with Agones | Passage
---

This guide installs Passage with its Helm chart. You need `kubectl` and Helm 3.8 or newer.

## Install the chart

Everything under `config` becomes the [configuration file](/reference/configuration/) of Passage:

```yaml
# values.yaml
image:
  tag: "2.0.0-rc8"

service:
  type: LoadBalancer

config:
  routes:
  - hostname: ".*"
    status:
      type: fixed
      name: "1.20.5+"
      description: '{"text":"Example Network","color":"gold"}'
    discovery:
      type: fixed_discovery
      targets:
      - identifier: "lobby-1"
        address: "203.0.113.10:25565"
```

```bash
helm upgrade --install passage oci://ghcr.io/scrayosnet/helm/passage \
  --version 1.0.0 \
  --namespace passage --create-namespace \
  --values values.yaml
```

```bash
kubectl get service passage --namespace passage
```

The last command shows the external address. Connect to it in Minecraft, and later point your domain to it.

:::caution[Set the image tag]
Chart 1.0.0 looks for the image `1.0.0` by default, which does not exist. Without `image.tag`, the pods stay in `ImagePullBackOff`. Pick the newest [release](https://github.com/scrayosnet/passage/releases).
:::

:::caution[Service names do not work as targets]
Passage tells the player's client where to connect, so a target needs an IP address and a port that is reachable from outside of the cluster. `lobby.minecraft:25565` is neither. Give each server its own `LoadBalancer` service or a host port, or let [Agones](#agones) take care of it.
:::

After changing only `config`, restart the pods yourself. They do not notice it:

```bash
kubectl rollout restart deployment/passage --namespace passage
```

## Store the secret

To use [authentication cookies](/advanced/cookies/), all instances and all servers that check the cookie need the same secret:

```bash
kubectl create secret generic passage-auth-secret \
  --namespace passage \
  --from-literal=auth_secret="$(openssl rand -base64 32)"
```

```yaml
# values.yaml
env:
  AUTH_SECRET_FILE: /etc/passage/auth_secret

volumes:
- name: auth-secret
  secret:
    secretName: passage-auth-secret

volumeMounts:
- name: auth-secret
  mountPath: /etc/passage
  readOnly: true
```

## Run several instances

```yaml
# values.yaml
replicaCount: 3

resources:
  requests:
    cpu: 100m
    memory: 64Mi
  limits:
    cpu: "1"
    memory: 256Mi

topologySpreadConstraints:
- maxSkew: 1
  topologyKey: kubernetes.io/hostname
  whenUnsatisfiable: ScheduleAnyway
  labelSelector:
    matchLabels:
      app.kubernetes.io/name: passage
```

This spreads three instances over different nodes. The limits of the chart are very low, with 100m CPU and 50Mi of memory, so raise both for a public network. Helm merges your values with the defaults, so a limit that you leave out stays as it is. The [scaling guide](/advanced/scaling/) covers autoscaling and updates.

## Preserve player addresses

The rate limiter and the authentication cookie need the real address of a player. By default, Kubernetes may replace it with that of a node. All players would then share a single rate limit. There are two ways to avoid this.

**Keep the source address.** This works with most load balancers that only pass on packets. The chart has no option for it, so set it afterwards:

```bash
kubectl patch service passage --namespace passage \
  --patch '{"spec":{"externalTrafficPolicy":"Local"}}'
```

**Use PROXY protocol**, if your load balancer opens its own connection to Passage. How to turn it on depends on the provider. With the [AWS Load Balancer Controller](https://kubernetes-sigs.github.io/aws-load-balancer-controller/), for example:

```yaml
# values.yaml
service:
  type: LoadBalancer
  annotations:
    service.beta.kubernetes.io/aws-load-balancer-type: "external"
    service.beta.kubernetes.io/aws-load-balancer-nlb-target-type: "ip"
    service.beta.kubernetes.io/aws-load-balancer-scheme: "internet-facing"
    service.beta.kubernetes.io/aws-load-balancer-proxy-protocol: "*"

config:
  proxy_protocol:
    allow_v2: true
```

:::caution
Never turn on `proxy_protocol` if the load balancer does not send the header. Passage closes every connection without one. That includes `kubectl port-forward`.
:::

## Agones

With [Agones](https://agones.dev/), Passage allocates a running game server for every login. Agones also makes the servers reachable from outside, so you do not need a service for each of them.

Allow Passage to allocate servers in their namespace, and use [`agones_discovery`](/adapters/target-discovery/#agones):

```yaml
# values.yaml
rbac:
  agones:
    enabled: true
    gameserverNamespace: minecraft

config:
  routes:
  - hostname: ".*"
    discovery:
      type: agones_discovery
      namespace: "minecraft"
      selectors:
      - gameServerState: Allocated
        matchLabels:
          type: "lobby"
        counters:
          players:
            minAvailable: 1
      - gameServerState: Ready
        matchLabels:
          type: "lobby"
```

The matching fleet looks like this:

```yaml
apiVersion: agones.dev/v1
kind: Fleet
metadata:
  name: lobby
  namespace: minecraft
spec:
  replicas: 3
  template:
    metadata:
      labels:
        type: lobby
    spec:
      ports:
      - name: minecraft
        containerPort: 25565
        protocol: TCP
      counters:
        players:
          count: 0
          capacity: 50
      template:
        spec:
          containers:
          - name: minecraft
            image: registry.example.net/lobby:1.0.0
```

Your server image has to work with the [Agones SDK](https://agones.dev/site/docs/guides/client-sdks/). An ordinary Minecraft image does not:

- It reports that it is ready and healthy. Otherwise Agones never offers it.
- It updates the `players` counter when someone joins or leaves. This needs the `CountsAndLists` feature, which current versions of Agones turn on by default.
- It [accepts transfers](/setup/backend-servers/#settings).

The nodes need public IP addresses, and the port range of Agones has to be open in your firewall.

:::caution[Check the address if Agones reports a name]
If a node has an external DNS name, as is common on AWS, Agones reports that name instead of the IP address. Passage then uses the external IP address of the node, which Agones lists as well. If there is none, Passage looks the name up. Inside of AWS, this leads to the internal address of the node, which players cannot reach. Up to 2.0.0-rc8, Passage cannot use names at all and turns the player away, although a server has been allocated. Check the column `ADDRESS` of `kubectl get gameservers`.
:::

## Without Helm

If you prefer plain manifests, this is the smallest setup. The image runs without a shell and as an unprivileged user.

```yaml
# passage.yaml
apiVersion: v1
kind: Namespace
metadata:
  name: passage
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: passage-config
  namespace: passage
data:
  config.yaml: |
    routes:
    - hostname: ".*"
      discovery:
        type: fixed_discovery
        targets:
        - identifier: "lobby-1"
          address: "203.0.113.10:25565"
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: passage
  namespace: passage
spec:
  replicas: 2
  selector:
    matchLabels:
      app.kubernetes.io/name: passage
  template:
    metadata:
      labels:
        app.kubernetes.io/name: passage
    spec:
      containers:
      - name: passage
        image: ghcr.io/scrayosnet/passage:2.0.0-rc8
        ports:
        - name: minecraft
          containerPort: 25565
        readinessProbe:
          tcpSocket:
            port: minecraft
        volumeMounts:
        - name: config
          mountPath: /config
          readOnly: true
      volumes:
      - name: config
        configMap:
          name: passage-config
---
apiVersion: v1
kind: Service
metadata:
  name: passage
  namespace: passage
spec:
  type: LoadBalancer
  externalTrafficPolicy: Local
  selector:
    app.kubernetes.io/name: passage
  ports:
  - name: minecraft
    port: 25565
    targetPort: minecraft
```

```bash
kubectl apply --filename passage.yaml
```

For Agones, the pod also needs a service account that may create `gameserverallocations` in the API group `allocation.agones.dev`. The chart shows the [necessary role](https://github.com/scrayosnet/passage/blob/main/helm/templates/clusterrole.yaml).

## Troubleshooting

```bash
kubectl get pods --namespace passage
kubectl logs --namespace passage --selector app.kubernetes.io/name=passage
```

| Symptom | Likely cause |
|---------|--------------|
| `ImagePullBackOff` | The [image tag](#install-the-chart) does not exist |
| `CrashLoopBackOff` | The configuration is invalid or a gRPC service cannot be reached. The log says which |
| The pod runs, but nobody can connect | `config` is empty or no route matches. Look for `routes=0` in the log |
| Many players are rejected at once | They [share an address](#preserve-player-addresses) and exceed the rate limit |
| With Agones, players wait for two minutes and then read about a timeout | No server matches the selectors. [`backoff.max_attempts`](/adapters/target-discovery/#agones) makes Passage give up sooner |
| With Agones, players read "No available server" right away | Passage may not allocate servers, or Agones [reports a hostname](#agones) |
| `exec format error` | The image only exists for x86_64. In a mixed cluster, set `nodeSelector` to `kubernetes.io/arch: amd64` |
| The pod restarts over and over, although the configuration is valid | A gRPC service takes too long to start. The chart gives Passage 5 seconds, which `startupProbe.failureThreshold` extends |

For problems with Agones, ask Kubernetes what Passage may do and which servers there are:

```bash
kubectl auth can-i create gameserverallocations.allocation.agones.dev \
  --as system:serviceaccount:passage:passage \
  --namespace minecraft
kubectl get gameservers --namespace minecraft
```
