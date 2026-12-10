# Building a local add-on

[한국어](addons.md) · **English**

A local add-on is a Docker app you add to the App Center yourself. It exists only on the NAS where you register it and is never sent to shnas.cloud or to any other NAS.

## 1. Write a manifest

Name the file `<id>.shnas.json`. Example: [examples/addons/hello-whoami.shnas.json](examples/addons/hello-whoami.shnas.json)

| Field | Required | Rules |
| --- | --- | --- |
| `v` | yes | Always `1` |
| `id` | yes | Starts with a lowercase letter, `a-z0-9-`, 2–32 characters. Must not clash with an official app id |
| `name` | yes | Display name, up to 80 characters |
| `version` | yes | `1.2.3` format. Must increase each time you register again |
| `summary` | yes | One-line description, up to 400 characters |
| `category` | yes | One of `media`, `productivity`, `knowledge`, `sharing`, `developer` |
| `image` | yes | A `docker.io/`, `ghcr.io/` or `docker.gitea.com/` image, without a tag |
| `digests` | yes | A `sha256:...` digest for at least one of `arm64`, `amd64` |
| `port` | yes | The HTTP port the app listens on inside the container (80–65535) |
| `user` | yes | `uid:gid`, both at least 1 (root is not allowed) |
| `memory_mb` | yes | 64–4096 |
| `cpu` | yes | 0.1–2 |
| `volumes` | no | Name → container path, at most 4. Only paths under `/data`, `/config`, `/app/data`, `/home/app/`, `/var/lib/`, `/var/opt/`, `/opt/data/` |
| `env` | no | Environment variables, at most 32, no line breaks |
| `homepage`, `docs` | no | `https://` URLs |
| `release_notes` | no | Up to 4000 characters |

Any field not in this table, such as `privileged`, `command`, host path mounts or published ports, is rejected.

Find the per-architecture digests in the `manifests[].digest` output of:

```sh
docker manifest inspect docker.io/traefik/whoami:v1.10.3
```

## 2. Check it

```sh
python3 scripts/app_center.py --check-manifest my-app.shnas.json
```

## 3. Register it

As an administrator, open **App Center → Import add-on**, then pick the file or paste the JSON. Review the changes in the preview, then register. Registering does not install the app: press Install on its card.

## 4. Update it

Raise `version`, change the image digest, import the manifest again, then press Update on the app card. To keep data safe, `volumes` and `user` cannot change. If they must, register the app under a new `id`.

**Export manifest** in the App Center downloads the manifest that is currently registered.

## Runtime

Add-ons run the same way as official apps: read-only root filesystem, every capability dropped, memory and CPU limits, and no internet access by default. Only users signed in to shNAS can open the app's pages.

A NAS can hold at most 20 add-ons.

## Permissions

The import preview and the install and update plans list the permissions the app receives. The same list is in the `permissions` field of the API response. It is part of the plan hash, so if the permissions change after you have reviewed them, the plan is refused.

| Item | Value |
| --- | --- |
| `network` | `none` (default) or `internet`. Local network (LAN) addresses are always blocked. |
| `exposure` | No host port is opened. The app is reached only through the authenticating gateway or an internal server address. |
| `volumes` | The app's own data paths and their access mode (rw). No other app's or user's folders are attached. |
| `library` | Only when allowed, the app's own media folder, attached read-only. |
| `rootfs`, `capabilities`, `user` | Read-only root, zero kernel capabilities, and the uid:gid the app runs as. |
| `env_count`, `generated_secret` | Number of environment variables and whether an initial password is generated. Values are never shown. |

The dots in the list mean caution (orange: internet allowed, writable root), safe (green) and information (hollow circle).
