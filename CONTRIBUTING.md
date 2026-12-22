# Contributing

Thanks for helping with Plume. Issues and pull requests are welcome.

## Setup

- Rust stable (1.80 or newer), `cargo`.
- For the desktop app: Node 22 and, on Linux, `libwebkit2gtk-4.1-dev`,
  `libayatana-appindicator3-dev`, `librsvg2-dev`, `libxdo-dev`.
- Optional for manual testing: `umu-run` (Windows games on Linux).

## Workflow

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# desktop app (separate Cargo project, excluded from the workspace)
cd apps/desktop && npm ci && npm run check && npm run build
cd src-tauri && cargo build
```

CI runs the same commands plus a Docker build. The code is formatted with default `rustfmt`
settings; there is no `rustfmt.toml`.

Every merge into `main` publishes a GitHub release (`.github/workflows/release.yml`): server
binaries, desktop installers and the Android APK. Its version is the workspace version in
`Cargo.toml` with the patch number counted up from the previous release (`v0.1.0`, `v0.1.1`,
...); raise the version in `Cargo.toml` to start a new minor or major series.

## Guidelines

- Shared types and logic belong in `plume-core`; keep server and client thin.
- Interfaces between crates (routes, headers, error codes, CLI) are pinned in
  [docs/CONTRACTS.md](docs/CONTRACTS.md). Change the contract and the docs together with the code.
- Anything that touches save sync needs a test. The decision table is a pure function in
  `plume_core::sync`; data-loss bugs there are the most serious kind.
- Keep user-facing docs (`README.md`, `docs/`) in sync with behaviour changes.
- Small, focused pull requests with a clear description.
- Open pull requests against `experimental`; one opened against `main` is retargeted
  automatically. `main` only takes the promotion PR from `experimental`.

## Try it locally

```sh
cargo run -p plume-server -- --library examples/library --data-dir /tmp/plume-data --token dev
cargo run -p plume-client -- login http://127.0.0.1:7878 --token dev
cargo run -p plume-client -- play hello-plume
```

## License

By contributing you agree that your contributions are licensed under AGPL-3.0-or-later.
