# Plume Desktop

Tauri v2 launcher (Rust + Svelte 5 + TypeScript) for a self-hosted Plume server: browse the
library, install/verify/uninstall games, launch with Steam-Cloud-style save sync (conflict and
offline dialogs), view save history, and manage the wishlist. Games get cover/hero/logo art and
IGDB/Steam metadata from the server, save locations are found automatically (Ludusavi database on
the server, learned on first play), and there is a controller-first **Big Picture** mode for TVs and
the Steam Deck. The Rust backend is a thin layer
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

## Big Picture (controller / SteamOS) mode

A separate fullscreen layout: horizontal shelves (Recently played / Installed / All games /
Wishlist), large tiles with focus ring and scale animation, the focused game's hero art as
backdrop, and an Xbox-style button hint bar.

| Input | Action |
| --- | --- |
| D-pad / left stick (arrows) | move focus (nearest tile in that direction) |
| A (Enter) | open / activate |
| B (Esc, Backspace) | back / cancel |
| X (`x`) | game options (play, sync, verify, Add to Steam, refresh/fix metadata, uninstall) |
| Y (`y` or `/`) | search (Steam's on-screen keyboard appears on the Deck) |
| LB / RB (`q` / `e`) | switch tabs (Library, Wishlist, Menu) |
| Start (`F1`) | Menu tab (desktop mode, rescan, Steam shortcuts, quit) |
| Select, F11 | toggle Big Picture / desktop mode |

Dialogs (save conflict, offline, metadata match) trap focus and work entirely with the D-pad and A/B.

**How it is chosen:** `plume-desktop --big-picture` forces it; it is also enabled automatically when
`SteamDeck=1`, `SteamOS=1` or `XDG_CURRENT_DESKTOP` contains `gamescope`. Toggling (Settings, the
sidebar button, F11 or Select) is remembered in `localStorage` (`plume.bigpicture`) and overrides
auto-detection, except for an explicit `--big-picture`.

## Steam shortcuts and `--play`

Settings -> Steam (and the Big Picture menu) show whether Steam was found, its users, and warn when
Steam is running. **Add all installed games to Steam** (or *Options -> Add to Steam* per game) writes
non-Steam shortcuts plus grid art (cover, hero, logo, header) for every Steam user. Restart Steam to see
them. Each shortcut starts `plume-desktop --play <game-id>`.

`--play <id>` opens a compact launch screen (hero art, logo, live status from the sync events,
spinner), syncs saves (conflict/offline dialogs are controller-operable), runs the game, syncs again,
shows a short result ("Saves uploaded" / "Saved locally - will upload next time") and exits. On
errors it stays open until A/B is pressed. This makes cloud saves work from SteamOS Gaming Mode.

## Frontend preview (no Tauri)

`dev/mock.ts` fakes the Tauri IPC with fixture games and generated art. With `npm run dev`, open
`http://localhost:1420/?mock` (add `&bp`, `&play=nebula-drifter`, `&conflict`, `&offline`, `&fail`,
`&detail=<id>`). `node dev/screenshots.mjs` (needs Playwright) regenerates `docs/screenshots/*.png`.
The mock is imported only when `import.meta.env.DEV`, so production builds never include it.

## Layout

- `src/` Svelte UI: `lib/store.svelte.ts` (state + event listeners), `Library`, `GameDetail`,
  `ConflictDialog`, `OfflineDialog`, `MetadataMatch`, `Wishlist`, `Settings`; Big Picture:
  `BigPicture`, `BPTile`, `BPDetail`, `BPOptions`, `BPSearch`, `BPMenu`; `PlayScreen` (`--play`);
  `nav.ts` (spatial focus manager + Gamepad API polling, reusable by every screen).
- `src-tauri/src/commands.rs` Tauri commands; `sync_ui.rs` bridges `SyncUi` prompts to the
  frontend (`sync-conflict` / `sync-offline` events answered via `resolve_sync_prompt`);
  `state.rs` holds the `Plume` instance, pending prompts and a bounded LRU art cache.
- Commands added for art/metadata/Steam: `art`, `metadata_search/match/refresh`, `save_paths`,
  `steam_status`, `steam_add_shortcuts`, `steam_remove_shortcuts`, `get_launch_args`, `exit_app`.
- Events emitted: `install-progress`, `sync-conflict`, `sync-offline`, `sync-status`.

Icons are generated from `assets/plume-icon.svg` (`npx tauri icon <1024px.png>`).
