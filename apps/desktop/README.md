# Plume Desktop

Tauri v2 launcher (Rust + Svelte 5 + TypeScript) for a self-hosted Plume server: browse the
library, install/verify/uninstall games, launch with Steam-Cloud-style save sync (conflict and
offline dialogs), view save history, browse a **Discover** store front for games you don't own and
keep a wishlist. Games get cover/hero/logo art and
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

## Themes

| Theme | Look |
| --- | --- |
| **Graphite** (default) | Slate surfaces, 0-4 px corners, a top app bar, a game list beside the library grid, a row of recently played games, hero art behind the page, and acrylic on dialogs, menus and toasts. |
| **Classic** | The rounded navy and sky-blue look with a sidebar. |

Pick one under **Settings -> Interface -> Theme**, or in the Big Picture **Menu** tab. It applies
at once and is stored per device in `localStorage` (`plume.theme`). `public/theme-boot.js` sets
`<html data-theme>` before first paint, so there is no flash of the other theme.

How it is built:

- Components use tokens only for colour and corner radius (`var(--panel)`,
  `rgb(var(--accent-rgb) / .2)`, `calc(8px * var(--rs))`, `var(--r-pill)`). Keep doing that in new
  screens and both themes pick them up.
- `src/themes/classic.css` holds the `:root` token values. `src/themes/graphite/tokens.css`
  overrides them under `:root[data-theme="graphite"]`; the other files there restyle layout for
  the desktop screens, Discover, overlays and Big Picture.
- Markup that only one theme shows is behind `theme.graphite` (`lib/theme.svelte.ts`).
- Acrylic (`backdrop-filter`) is limited to a few surfaces that do not scroll, with solid
  fallbacks, to stay cheap on WebKitGTK and the Steam Deck. `prefers-reduced-motion` turns off the
  motion.

To add a theme, add it to `ThemeId` and `THEMES` in `theme.svelte.ts`, accept its id in
`theme-boot.js`, give it a miniature in `ThemePicker`, and add its token overrides.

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
| X on a store tile | add to / remove from wishlist (Discover tab) |
| Y in the Discover tab | search the store (sort, On sale, DRM-free and genre filters on the same screen) |
| LB / RB (`q` / `e`) | switch tabs (Library, Discover, Wishlist, Menu) |
| Start (`F1`) | Menu tab (desktop mode, rescan, theme, Steam shortcuts, quit) |
| Select, F11 | toggle Big Picture / desktop mode |

Dialogs (save conflict, offline, metadata match) trap focus and work entirely with the D-pad and A/B.

**How it is chosen:** `plume-desktop --big-picture` forces it; it is also enabled automatically when
`SteamDeck=1`, `SteamOS=1` or `XDG_CURRENT_DESKTOP` contains `gamescope`. Toggling (Settings, the
Big Picture button, F11 or Select) is remembered in `localStorage` (`plume.bigpicture`) and overrides
auto-detection, except for an explicit `--big-picture`.

## Discover (store front, wishlist)

The **Discover** entry (main navigation, and a tab in Big Picture) shows games you don't own, fed by the
server's `/api/v1/discover` endpoints (GOG catalogue and Steam store; no keys needed). Nothing is
fetched from the stores directly except the artwork URLs.

- **Home:** auto-rotating spotlight (pauses on hover/focus; dots, arrows), shelves of portrait
  covers, capsule rows for deals / coming soon (green discount badge, struck-through base price),
  genre chips, "See all" to the browse grid. The home payload is cached for the session; **Refresh**
  reloads it.
- **Browse:** search box (debounced), sort (Trending, New, Upcoming, Top rated, Biggest discounts,
  Price, A-Z), *On sale* and *DRM-free only* toggles, genre/tag sidebar, infinite scroll (+ "Load more").
- **Store page:** price block, add to / remove from wishlist, "In library" jump, store links (opened
  in the system browser via the `open_url` command, http(s) only), screenshots with a lightbox,
  videos (inline when a direct URL exists, otherwise a link), developers, tags, features and
  "More like this".
- Cards show *DRM-free*, *In library* (click opens the game) and *On wishlist* markers.
- The **Wishlist** view shows covers and store links and links back to Discover.
- Skeleton loaders, error states with retry and empty states throughout. In Big Picture everything
  is D-pad navigable (shelves scroll horizontally; the focused item's art becomes the backdrop).

## Launch target and not-ready games

The server detects each game's executable (GOG play task, Ludusavi, heuristics). The game detail
shows it subtly ("Launches Celeste.exe - detected from GOG info"). **Options -> Choose executable...**
(also in Big Picture options) lists the server's `launch_candidates` grouped by platform (path,
reason, score bar, source badge, current one marked); picking one calls `pin_launch`, and
**Reset to automatic** calls `unpin_launch`.

Games the server is still unpacking from archives/installers show their `source.status` on the card
and detail (spinner for *Unpacking*, messages for *Failed* / *Unsupported*, e.g. "install
innoextract on the server"); Install stays disabled until the game is ready.

## Devices (remote management)

The **Devices** page lists every device that reports to the server, its installed games and the
commands queued for it, and lets you install, update or uninstall there. While the app is open
(except on the `--play` screen) it runs `device_sync` every 30 seconds; with *Settings -> Remote
management* on, it executes commands queued for this machine, showing the usual install progress.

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
`&detail=<id>`, `&discoverfail`, `&discoverslow`, `&setup` for first run). The Discover mock serves a trimmed real GOG snapshot
(`dev/fixtures/discover.json`, regenerate with `NODE_USE_ENV_PROXY=1 node dev/fixtures/build.mjs`) and
the store art loads from the live GOG CDN. `node dev/screenshots.mjs` (needs Playwright; honours
`HTTPS_PROXY`; `ONLY=discover,launch` limits the shots) regenerates `docs/screenshots/*.jpg`.
The mock is imported only when `import.meta.env.DEV`, so production builds never include it.

## Layout

- `src/` Svelte UI: `lib/store.svelte.ts` (state + event listeners), `Library`, `GameDetail`,
  `ConflictDialog`, `OfflineDialog`, `MetadataMatch`, `Wishlist`, `Devices`, `Settings`; Big Picture:
  `BigPicture`, `BPTile`, `BPDetail`, `BPOptions`, `BPSearch`, `BPMenu`, `BPDiscover`,
  `BPStoreTile/Detail/Browse`; Discover: `lib/discover-state.svelte.ts` (state, cache, routing),
  `Discover`, `DiscoverHome`, `DiscoverBrowse`, `StorePage`, `Spotlight`, `Shelf`, `StoreCard`,
  `StoreCapsule`, `PriceTag`, `Lightbox`; `LaunchPicker`; `PlayScreen` (`--play`);
  `nav.ts` (spatial focus manager + Gamepad API polling, reusable by every screen). Theming:
  `theme.svelte.ts`, `ThemePicker`, `src/themes/`, and for Graphite `GameList`, `Ambient` and
  `ambient-state.svelte.ts`.
- `src-tauri/src/commands.rs` Tauri commands; `sync_ui.rs` bridges `SyncUi` prompts to the
  frontend (`sync-conflict` / `sync-offline` events answered via `resolve_sync_prompt`);
  `state.rs` holds the `Plume` instance, pending prompts and a bounded LRU art cache.
- Commands added for art/metadata/Steam: `art`, `metadata_search/match/refresh`, `save_paths`,
  `steam_status`, `steam_add_shortcuts`, `steam_remove_shortcuts`, `get_launch_args`, `exit_app`.
- Commands for Discover and launch targets: `discover_home`, `discover_browse`,
  `discover_categories`, `discover_item`, `discover_wishlist`, `launch_candidates`, `pin_launch`,
  `unpin_launch`, `open_url`. The CSP allows store art from `images.gog-statics.com`, steamstatic and
  YouTube thumbnails.
- Remote management: `devices`, `send_device_command`, `cancel_device_command`, `forget_device`;
  `remote.rs` is the background sync task.
- Events emitted: `install-progress`, `sync-conflict`, `sync-offline`, `sync-status`,
  `remote-command`.

Icons are generated from `assets/plume-icon.svg` (`npx tauri icon <1024px.png>`).
