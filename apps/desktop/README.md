# Plume Desktop

Tauri v2 launcher (Rust + Svelte 5 + TypeScript) for a self-hosted Plume server: browse the
library, install/verify/uninstall games, launch with Steam-Cloud-style save sync (conflict and
offline dialogs), view save history, and manage the wishlist. The Rust backend is a thin layer
over the `plume-client` crate.

## Prerequisites

- Node 20+ and npm, Rust 1.80+
- Linux: `webkit2gtk-4.1`, `gtk3`, `libsoup3`, `librsvg`, `patchelf`, build essentials
  (Debian/Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev build-essential libssl-dev libayatana-appindicator3-dev librsvg2-dev`)
- Windows: WebView2 (preinstalled on Win 11) and MSVC build tools; macOS: Xcode CLT
- To launch Windows games on Linux: [`umu-launcher`](https://github.com/Open-Wine-Components/umu-launcher) (`umu-run`)

## Develop / build

```sh
cd apps/desktop
npm install
npm run tauri dev          # hot-reloading app
npm run check              # svelte-check
npm run build              # frontend only (dist/)
npm run tauri build        # release bundle (add -- --no-bundle for just the binary)
cd src-tauri && cargo build && cargo clippy
```

`src-tauri` is excluded from the root Cargo workspace and has its own `Cargo.lock` and `target/`.
Config is shared with the `plume` CLI (`~/.config/plume/config.toml`); first run opens Settings.

## Layout

- `src/` Svelte UI: `lib/store.svelte.ts` (state + event listeners), `Library`, `GameDetail`,
  `ConflictDialog`, `OfflineDialog`, `Wishlist`, `Settings`.
- `src-tauri/src/commands.rs` Tauri commands; `sync_ui.rs` bridges `SyncUi` prompts to the
  frontend (`sync-conflict` / `sync-offline` events answered via `resolve_sync_prompt`);
  `state.rs` holds the `Plume` instance, pending prompts and cover cache.
- Events emitted: `install-progress`, `sync-conflict`, `sync-offline`, `sync-status`.

Icons are generated from `assets/plume-icon.svg` (`npx tauri icon <1024px.png>`).
