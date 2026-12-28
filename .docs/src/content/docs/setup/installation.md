---
title: Installation
description: Install Passage with Docker, as a binary, on Kubernetes or with Pelican, and keep it up to date.
sidebar:
    order: 2
head:
  - tag: title
    content: Install Passage with Docker, Cargo or Helm
---

Passage is a single program without any dependencies. It needs a [configuration file](/setup/configuration-basics/) and one open TCP port. If you are new here, start with [Getting Started](/setup/).

:::note[Which version?]
This documentation describes version 2, which is available as a release candidate. GitHub marks release candidates as pre-releases, so its "latest" release is still the older 0.3.1 with a different configuration. The Docker tag `latest` points to the newest release candidate.
:::

## Docker

```yaml
# compose.yaml
services:
  passage:
    image: ghcr.io/scrayosnet/passage:latest
    platform: linux/amd64 # There is no image for ARM yet
    ports: ["25565:25565"]
    volumes: ["./config:/config:ro"]
    restart: unless-stopped
```

```bash
docker compose up -d
```

Put your configuration into `config/config.yaml`. For production, replace `latest` with a [version](https://github.com/scrayosnet/passage/releases) such as `2.0.0-rc8`, so that updates only happen when you want them.

To update, run `docker compose pull && docker compose up -d`. Players who are already on your servers do not notice it.

The image is only available for x86_64. It contains nothing but the program. There is no shell for `docker exec`.

## Binary

The [releases](https://github.com/scrayosnet/passage/releases) contain builds for these platforms:

| Platform | File |
|----------|------|
| Linux (x86_64, glibc) | `passage-x86_64-unknown-linux-gnu.tar.gz` |
| macOS (Intel) | `passage-x86_64-apple-darwin.tar.gz` |
| Windows (x86_64) | `passage-x86_64-pc-windows-msvc.zip` |

```bash
VERSION=2.0.0-rc8
curl -LO "https://github.com/scrayosnet/passage/releases/download/v$VERSION/passage-x86_64-unknown-linux-gnu.tar.gz"
tar -xzf passage-x86_64-unknown-linux-gnu.tar.gz
sudo install passage /usr/local/bin/passage
```

There are no builds for ARM yet. [Build from source](#from-source) on such a machine. If the program complains about a missing `GLIBC` version, your distribution is too old for it, and Docker is the easiest way out.

### Run it with systemd

Create a user and a directory for the configuration:

```bash
sudo useradd --system --no-create-home passage
sudo mkdir -p /opt/passage/config
```

Put `config.yaml` into that directory and create the service:

```ini
# /etc/systemd/system/passage.service
[Unit]
Description=Passage
Wants=network-online.target
After=network-online.target

[Service]
User=passage
WorkingDirectory=/opt/passage
ExecStart=/usr/local/bin/passage
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now passage
journalctl -u passage -f
```

Passage looks for `config/config.yaml` and `config/auth_secret` in its working directory. If you use a secret, the user `passage` has to be able to read it: `sudo chown passage /opt/passage/config/auth_secret`.

## Kubernetes

There is an official Helm chart. The [Kubernetes guide](/setup/kubernetes/) explains how to configure it.

## From source

You need [Rust](https://rustup.rs/) 1.95 or newer, and `protoc` for the gRPC adapters.

```bash
git clone https://github.com/scrayosnet/passage.git
cd passage
cargo build --release --locked
```

The program is then at `target/release/passage`.

You can leave out what you do not need. This build only contains the HTTP adapters, which include the check at Mojang, and does not need `protoc`:

```bash
cargo build --release --locked --no-default-features --features adapters-http
```

| Feature | Contains |
|---------|----------|
| `adapters-http` | Mojang authentication and HTTP status. Without it, every route needs another `authentication` |
| `adapters-grpc` | All gRPC adapters |
| `adapters-dns` | DNS discovery |
| `adapters-agones` | Agones discovery |
| `sentry` | Error reports to Sentry |

## Pelican

[@Crayson09](https://github.com/Crayson09) maintains an egg for the [Pelican](https://pelican.dev/) panel. It downloads the newest release, including release candidates, and binds Passage to the port that the panel assigns.

1. Save the following as `egg-passage.json` and import it in the admin area under **Eggs**.
2. Create a server from it.
3. Replace the content of `config/config.yml` with your own configuration **before the first start**. The egg installs an example that refers to services you do not have, so Passage would exit right away.

<details>
<summary>Show the egg</summary>

```json
{
    "_comment": "DO NOT EDIT: FILE GENERATED AUTOMATICALLY BY PANEL",
    "meta": {
        "version": "PLCN_v3",
        "update_url": null
    },
    "exported_at": "2026-03-03T22:03:41+00:00",
    "name": "Passage",
    "author": "crayson-dev@hotmail.com",
    "uuid": "3a6f6cf3-f44f-450d-8b00-d1104130f1fb",
    "description": "Minecraft Server Transfer Router",
    "image": null,
    "tags": [],
    "features": [],
    "docker_images": {
        "ghcr.io/parkervcp/yolks:rust_latest": "ghcr.io/parkervcp/yolks:rust_latest"
    },
    "file_denylist": [],
    "startup_commands": {
        "Default": "./passage"
    },
    "config": {
        "files": "{\n    \"config/config.yml\": {\n        \"parser\": \"yaml\",\n        \"find\": {\n            \"address\": \"0.0.0.0:{{server.allocations.default.port}}\"\n        }\n    }\n}",
        "startup": "{}",
        "logs": "{}",
        "stop": "^C"
    },
    "scripts": {
        "installation": {
            "script": "#!/bin/bash\n\ncd /mnt/server || exit 1\n\nFILE=\"passage-x86_64-unknown-linux-gnu.tar.gz\"\n\nNEW_RELEASE=$(curl -s https://api.github.com/repos/scrayosnet/passage/releases?per_page=100 \\\n    | jq -r '.[0].tag_name') \n\nURL=\"https://github.com/scrayosnet/passage/releases/download/$NEW_RELEASE/$FILE\"\n\necho \"Downloading Passage binary...\"\nwget -O passage.tar.gz \"${URL}\" || exit 1\n\necho \"Extracting...\"\ntar -xzf passage.tar.gz || exit 1\nrm -rf passage.tar.gz || exit 1\n\nchmod +x passage || exit 1\n\necho \"Creating config folder...\"\nmkdir -p config\nwget -O config/config.yml \"https://raw.githubusercontent.com/scrayosnet/passage/main/config/example.yaml\"\n\necho \"Install complete.\"\nexit 0",
            "container": "ghcr.io/pelican-eggs/installers:debian",
            "entrypoint": "bash"
        }
    },
    "variables": []
}
```

</details>
