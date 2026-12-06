# UHMA: Warrior Day

- A web application UHMA for event organization
- Good vibes only. Klaus and Kimi having fun.

## Development

The server is written in Rust with axum.
The frontend is built in pure Rust as well, without Node or npm.
At compile time, `build.rs` uses [`web_modules`](https://crates.io/crates/web_modules) to vendor the npm packages pinned in `web/package.json`, compile `web/*.ts` and `web/*.scss`, and render `web/index.html.tera`.
The result is embedded in the binary, with `web/favicon.ico` and the logos, the artwork and the icons in `web/images/`, which are served as they are.

Data lives in SQLite, in the file that `UHMA_DATABASE` or `--database` names, `uhma.db` in the working directory by default.
The app reaches it through [sea-orm](https://www.sea-ql.org/SeaORM/): the entities in `src/entity/` mirror the tables, and the migrations in `src/migration/` are embedded in the binary and applied whenever the database is opened.
The schema itself is SQL, since it relies on what SQLite alone offers: STRICT tables, partial unique indexes and composite keys.

```sh
cargo run                         # serves http://127.0.0.1:8080, UHMA_LISTEN overrides the address
cargo run -- export test-day      # writes the event test-day as JSON to standard output
cargo run -- import event.json    # creates an event from a JSON document, `-` reads standard input
cargo test
```

CI runs `cargo fmt`, `cargo clippy` and `cargo test` on every push to `main` and on every pull request.

The access layer, zutritt, lives in the private repository `gronke/zutritt`, pinned by revision in `Cargo.toml`.
cargo fetches it through the git CLI, so a build needs git credentials that may read it; CI uses the token of a GitHub App installed on that repository alone (the variable `ZUTRITT_APP_CLIENT_ID` and the secret `ZUTRITT_APP_PRIVATE_KEY`).

## Logins

Only the landing page, its assets, `/healthz` and the login surface below `/auth` are public; zutritt's posture names a guard for every other route, and a test pins that list.
Members log in with a username and a password, which the browser hashes before it is sent.
An organizer invites a member on `/admin`: the invite creates the member and answers a temporary password once, which the organizer hands over.
The temporary password logs in exactly once into a locked account, which reaches nothing but the page that sets a password of its own; members then read the events, and organizers also invite.
The members table on `/admin` marks who is still `invited` and who is `active`; inviting an invited member again replaces their temporary password, for one that got lost.
The first organizer of a host comes from the command line:

```sh
cd /opt/uhma
docker compose exec -T app uhma invite alice --name "Alice Example" --organizer
```

Starting over on a host means stopping the app and removing `/var/lib/uhma/data/uhma.db*`.

## Events as JSON

An event moves in and out of the app as one JSON document, which names its format and version:

```json
{
  "format": "uhma-event",
  "version": 1,
  "event": {"slug": "test-day", "name": "Test Day", "starts_on": "2030-06-15"},
  "participants": ["alice", "bob"],
  "challenges": [
    {
      "name": "Sprint",
      "play": "individual",
      "measurements": [{"key": "time", "name": "Time", "kind": "time"}],
      "scoring": [{"rule": "placement", "measurement": "time", "better": "lower", "max": 3}],
      "results": [{"member": "alice", "values": {"time": "0:01:12.5"}}]
    }
  ]
}
```

- Participants and team members are usernames of existing members; an import makes them confirmed participants, and an export lists the confirmed ones.
- A challenge is played `individual`, in the event's `teams` (`event_teams`), or in teams of its own (`challenge_teams`), and its results name a `member` or a `team` accordingly.
- Measurements are a `number`, a `time` written `h:mm:ss` or `m:ss` with up to three decimals, or `yes_no` written `true` or `false`.
- Scoring parts are `points` (the value times a `factor`), `placement` (`max` for the best value, one point less for each following distinct value, optionally only within a `limit`) and `limit` (`points` for every value within the `limit`); `better` is `higher` or `lower`.
- An import checks the whole document first and lists every problem with its place in the document, and it creates the complete event or nothing.

Documents hold personal data, so they stay out of this repository; `tests/exchange.rs` has a complete example with invented names.

## Container image

The image workflow builds a static binary for `x86_64-unknown-linux-musl` on [distroless](https://github.com/GoogleContainerTools/distroless), under 10 MB without a shell or package manager.
The web-modules CLI, at the version `Cargo.lock` pins for the crate, builds the frontend in the one networked step, cached on `web/`.
The binary compiles sealed with [gronke/ci](https://github.com/gronke/ci), without network and with read-only sources, and `build.rs` embeds that prebuilt frontend through `UHMA_FRONTEND_DIST`.
Every push to `main` publishes `ghcr.io/gronke/uhma-warrior-day:main` and `:sha-<commit>`, signed keyless with cosign.

```sh
cosign verify ghcr.io/gronke/uhma-warrior-day:main \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-identity https://github.com/gronke/uhma-warrior-day/.github/workflows/image.yml@refs/heads/main
```

## Provisioning

Hosts run Debian 13 on Hetzner Cloud.
`deploy/cloud-init.yaml` only bootstraps a new host: it upgrades it, installs Ansible and git, clones this repository to `/opt/uhma`, and applies `deploy/ansible/site.yml` once.
From then on, `uhma-provision.timer` runs `git pull --ff-only` and the playbook on the host every hour, so merged changes to the roles in `deploy/ansible/roles/` reach it without SSH access from anywhere.

- `base` installs what provisioning and deploying need, removes `at`, hardens kernel and network settings, and caps the journal.
- `ssh` allows key logins only, root included, and no password or keyboard-interactive logins, forwarding or X11; key exchange is post-quantum only (hybrid ML-KEM and Streamlined NTRU Prime), so clients need OpenSSH 8.5 or newer.
- `firewall` drops every incoming connection except SSH, HTTP, HTTPS, ICMP and DHCP replies, in an nftables table of its own that leaves Docker's rules alone.
- `unattended_upgrades` refreshes the package lists and upgrades every three hours, stable updates included, and reboots right away when an upgrade requires it, such as a new kernel; needrestart restarts services that still use replaced libraries.
- `docker` installs Docker and Compose from Debian, keeps containers running while the daemon restarts, denies them new privileges, and rotates their logs.
- `uhma` installs the deploy and provision timers and creates `/opt/uhma/.env` once.

Pass the bootstrap as user data when creating a server, for example with `hcloud server create --label role=uhma --user-data-from-file deploy/cloud-init.yaml`.
The same playbook also runs over SSH, for an existing host or to try a change before merging it:

```sh
cd deploy/ansible && ansible-playbook --inventory HOST, --user root site.yml
```

In front of the host firewall, the Hetzner Cloud Firewall `uhma` accepts only SSH, HTTP, HTTPS and ICMP, so it also covers container ports that Docker would publish past the host's input chain.
`deploy/hetzner/firewall.json` holds its complete rules, and `deploy/hetzner/setup.sh` applies them, attaches the firewall to every server labelled `role=uhma`, and labels the servers given as arguments.
The script runs from a workstation with the hcloud CLI, jq and a Hetzner Cloud API token in `HCLOUD_TOKEN`, never in CI or on a server:

```sh
deploy/hetzner/setup.sh uhma-wd
```

## Deployment

Hosts pull new versions instead of receiving pushes.
Every ten minutes, `uhma-deploy.timer` runs `git pull --ff-only` in `/opt/uhma` and then `deploy/deploy.sh`, which pulls the images of `compose.yaml`, verifies the cosign signature of the app image, and recreates what changed.
A shared lock keeps deploying and provisioning from running at the same time.
An image without a valid signature from the image workflow on `main` never starts, and the running version stays.

A private package on GHCR needs credentials to pull: a classic token that holds `read:packages` and nothing else, set as `GHCR_USER` and `GHCR_TOKEN` in `/opt/uhma/.env`, never in the repository.
`deploy.sh` logs in with them on every run, into a Docker configuration of its own in `/var/lib/uhma/docker`, and the signature check reads the same credentials; without them, the host pulls anonymously, which works only while the package is public.
zutritt keys the CSRF tokens of the forms with `CSRF_SECRET`, which `deploy.sh` generates into `/opt/uhma/.env` on its first run and compose passes on.
Without it, the app draws a secret of its own at every start and logs a warning, and pages opened before a restart lose their tokens.

The domains are configuration of each host and stay out of the repository: `DOMAINS` in `/opt/uhma/.env`, comma-separated, such as `DOMAINS=warrior-day.example,www.warrior-day.example`.
Without it, the host serves its reverse DNS name, such as `static.231.194.31.2.clients.your-server.de`.
On every run, `deploy.sh` asks DNS, not `/etc/hosts`, and serves a domain only when all of its A and AAAA records name addresses of the host; any other domain is skipped with a warning in the journal and gets served on the first run after its DNS is right.
When DNS does not answer at all, the routes stay as they are.
Traefik gets one router, and so one Let's Encrypt certificate, per domain in `/var/lib/uhma/traefik/routers.yaml`, and redirects HTTP to HTTPS.
Traefik follows its `v3` tag, so each run also picks up its minor and patch releases; moving to a new major version is a change to `compose.yaml`.

The app keeps its SQLite database in `/var/lib/uhma/data` on the host, which `deploy.sh` creates for the image's nonroot user.
Events move in and out through the running container:

```sh
cd /opt/uhma
docker compose exec -T app uhma export test-day > test-day.json
docker compose exec -T app uhma import - < test-day.json
```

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
