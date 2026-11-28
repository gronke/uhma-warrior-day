# UHMA: Warrior Day

- A web application UHMA for event organization
- Good vibes only. Klaus and Kimi having fun.

## Development

The server is written in Rust with axum.
The frontend is built in pure Rust as well, without Node or npm.
At compile time, `build.rs` uses [`web_modules`](https://crates.io/crates/web_modules) to vendor the npm packages pinned in `web/package.json`, compile `web/*.ts` and `web/*.scss`, and render `web/index.html.tera`.
The result is embedded in the binary.

```sh
cargo run    # serves http://127.0.0.1:8080, UHMA_LISTEN overrides the address
cargo test
```

CI runs `cargo fmt`, `cargo clippy` and `cargo test` on every push to `main` and on every pull request.

## Container image

The image workflow builds a static binary for `x86_64-unknown-linux-musl` on [distroless](https://github.com/GoogleContainerTools/distroless), about 5 MB without a shell or package manager.
The web-modules CLI, at the version `Cargo.lock` pins for the crate, builds the frontend in the one networked step, cached on `web/`.
The binary compiles sealed with [gronke/ci](https://github.com/gronke/ci), without network and with read-only sources, and `build.rs` embeds that prebuilt frontend through `UHMA_FRONTEND_DIST`.
Every push to `main` publishes `ghcr.io/gronke/uhma-warrior-day:main` and `:sha-<commit>`, signed keyless with cosign.

```sh
cosign verify ghcr.io/gronke/uhma-warrior-day:main \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-identity https://github.com/gronke/uhma-warrior-day/.github/workflows/image.yml@refs/heads/main
```

## Provisioning

`infra/cloud-init.yaml` provisions a host running Debian 13 on Hetzner Cloud.
Unattended upgrades refresh the package lists and upgrade every three hours, stable updates included, and the host reboots right away when an upgrade requires it, such as a new kernel.
needrestart restarts services that still use replaced libraries.

Pass the file as user data when creating a server, for example with `hcloud server create --user-data-from-file infra/cloud-init.yaml`.
An existing host gets the same configuration through `cloud-init single`:

```sh
scp infra/cloud-init.yaml root@HOST:/root/uhma-cloud-init.yaml
ssh root@HOST 'for module in write_files package_update_upgrade_install; do
    cloud-init single --name "$module" --frequency always --file /root/uhma-cloud-init.yaml || exit
  done && systemctl daemon-reload && systemctl restart apt-daily.timer apt-daily-upgrade.timer'
```

## Deployment

Hosts pull new versions instead of receiving pushes.
Every ten minutes, `uhma-deploy.timer` runs `git pull --ff-only` in `/opt/uhma` and then `infra/deploy.sh`, which pulls the images of `compose.yaml`, verifies the cosign signature of the app image, and recreates what changed.
An image without a valid signature from the image workflow on `main` never starts, and the running version stays.

The domains are configuration of each host and stay out of the repository: `DOMAINS` in `/opt/uhma/.env`, comma-separated, such as `DOMAINS=warrior-day.example,www.warrior-day.example`.
Without it, the host serves its reverse DNS name, such as `static.231.194.31.2.clients.your-server.de`.
On every run, `deploy.sh` asks DNS, not `/etc/hosts`, and serves a domain only when all of its A and AAAA records name addresses of the host; any other domain is skipped with a warning in the journal and gets served on the first run after its DNS is right.
When DNS does not answer at all, the routes stay as they are.
Traefik gets one router, and so one Let's Encrypt certificate, per domain in `/var/lib/uhma/traefik/routers.yaml`, and redirects HTTP to HTTPS.
Traefik follows its `v3` tag, so each run also picks up its minor and patch releases; moving to a new major version is a change to `compose.yaml`.

## Repository settings

`.github/rulesets/` holds the rulesets of this repository.
`main` takes changes only through pull requests with passing CI, keeps a linear history, and refuses force pushes and deletion.
`.github/setup.sh` applies every ruleset, creating or updating it by name, and limits merges to squash and rebase.
It needs the gh CLI, jq and a `GITHUB_TOKEN` with administration rights on the repository; the rulesets can also be imported by hand under Settings → Rules → Rulesets.

## Secrets

Credentials live in `secrets/`, encrypted with [SOPS](https://getsops.io) to the [age](https://age-encryption.org) recipients listed in `.sops.yaml`.
Decrypting needs sops 3.12 or newer, which reads post-quantum age keys, and an identity of one of those recipients.

```sh
sops decrypt secrets/s3.env
sops exec-env secrets/s3.env 'cargo run'
```
