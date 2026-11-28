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

## Secrets

Credentials live in `secrets/`, encrypted with [SOPS](https://getsops.io) to the [age](https://age-encryption.org) recipients listed in `.sops.yaml`.
Decrypting needs sops 3.12 or newer, which reads post-quantum age keys, and an identity of one of those recipients.

```sh
sops decrypt secrets/s3.env
sops exec-env secrets/s3.env 'cargo run'
```
