# SteamOS, Steam Deck and controller mode

Plume Desktop has a controller-first **Big Picture** layout for TVs and the Steam Deck, and can add
your games to Steam so they launch from Gaming Mode with cloud saves intact.

![Big Picture shelves](../apps/desktop/docs/screenshots/bigpicture-shelves.jpg)

## Big Picture mode

Fullscreen horizontal shelves (Recently played, Installed, All games, Wishlist), large tiles with a
focus ring, the focused game's hero art as backdrop, and an on-screen button hint bar. Dialogs
(save conflict, offline, metadata match) trap focus and work with the D-pad and A/B only.

**How it is chosen**

- `plume-desktop --big-picture` forces it.
- It turns on automatically when `SteamDeck=1`, `SteamOS=1` or `XDG_CURRENT_DESKTOP` contains
  `gamescope` (Gaming Mode sets these).
- Toggle it any time: Settings, the sidebar button, **F11** or the controller's **Select**
  button. The choice is remembered and overrides auto-detection, except for an explicit
  `--big-picture`.

### Controller mapping

| Input | Action |
| --- | --- |
| D-pad / left stick (arrow keys) | Move focus to the nearest tile in that direction |
| A (Enter) | Open / activate |
| B (Esc, Backspace) | Back / cancel |
| X (`x`) | Game options: play, sync, verify, Add to Steam, refresh or fix metadata, uninstall |
| Y (`y` or `/`) | Search (Steam's on-screen keyboard appears on the Deck) |
| LB / RB (`q` / `e`) | Switch tabs (Library, Wishlist, Menu) |
| Start (`F1`) | Menu tab: desktop mode, rescan, Steam shortcuts, quit |
| Select, F11 | Toggle Big Picture / desktop mode |

Gamepads are read through the browser Gamepad API, so any controller the system exposes as a
gamepad works.

## Playing from Steam: `--play`

`plume-desktop --play <game-id>` opens a compact launch screen (hero art, logo, live status),
syncs saves (conflict and offline dialogs are controller-operable), runs the game, syncs again,
shows a short result ("Saves uploaded" / "Saved locally - will upload next time") and quits. If
something goes wrong it stays open until you press A or B. This is what Steam shortcuts run, so
pre- and post-launch cloud sync works from Gaming Mode.

![Launch screen](../apps/desktop/docs/screenshots/play-launching.jpg)

## Adding games to Steam

Plume writes **non-Steam game shortcuts** and grid art (cover, hero, logo, header, from the
server's art) for every Steam user on the device. *Add all* and `--all` cover the installed games.

GUI: Settings -> Steam -> **Add all installed games**, or *Options -> Add to Steam* for one game
(also in the Big Picture menu). The Settings page shows whether Steam was found, its users, and
warns if Steam is running.

CLI:

```sh
plume steam status                 # Steam root, user ids, whether Steam is running
plume steam add celeste hades      # add specific games
plume steam add --all              # every installed game
plume steam add --all --cli        # launch through `plume play <id> --yes` instead of the desktop app
plume steam remove celeste         # remove (and delete the grid art)
plume steam remove --all
```

Details:

- Each shortcut runs `plume-desktop --play <id>` (found next to the `plume` binary or on `PATH`).
  If `plume-desktop` is not found, or with `--cli`, it runs `plume play <id> --yes` instead
  (non-interactive: it launches when offline and aborts on a save conflict).
- Shortcuts are tagged `plume:<id>`; `remove` only touches those. Other shortcuts and unknown
  fields in `shortcuts.vdf` are preserved, and the previous file is kept as `shortcuts.vdf.bak`.
- Re-running `add` updates the existing shortcut (and refreshes art).
- Steam is searched at `~/.steam/steam`, `~/.local/share/Steam` and the Flatpak location
  (`~/.var/app/com.valvesoftware.Steam/...`). Log into Steam on the device once first so a user
  folder exists.
- **Restart Steam** after adding or removing shortcuts; Steam only reads `shortcuts.vdf` at start.
  On the Deck, switch to Desktop Mode, run the command, then return to Gaming Mode (or choose
  *Restart Steam* from the power menu). Plume warns when Steam is running.

## umu-launcher on SteamOS

Windows games run through [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher),
which downloads Proton on first use. SteamOS does not ship it; when `python3` is available and
`umu_run` is left at its default, Plume downloads the official `umu-launcher` zipapp into
`~/.local/share/plume/bin/umu-run` automatically (the first Windows launch also downloads the
Steam Linux Runtime and Proton, which can take a minute or two).

To install it manually or use another copy (a Flatpak or zipapp from the
[umu-launcher GitHub releases page](https://github.com/Open-Wine-Components/umu-launcher/releases)),
make sure `umu-run` is on `PATH`, or point Plume at it:

```sh
plume config set umu_run /home/deck/.local/bin/umu-run
```

Native Linux builds need nothing extra. Plume manages one Wine prefix per game under
`~/.local/share/plume/prefixes/`.

### Per-game fixes and ratings

Steam applies fixes for specific games inside Proton, keyed by the game's Steam app id. Plume
gets the same: when it knows a game's app id (from `plume.toml`, `steam_appid.txt` or the
game's metadata) it starts the game with `GAMEID=umu-<appid>`, so Proton's own per-game fixes and
umu's [protonfixes](https://github.com/Open-Wine-Components/umu-protonfixes) (the database of
tweaks the community keeps for specific games: DLL overrides, winetricks, launch options) are
applied. A game without one runs as `umu-default`. A game matched by mistake can be pinned in its
`plume.toml` (`[compat] umu_game_id = "umu-<appid>"`).

What Steam does not share is which Proton version it picks for each game. Plume uses
`GE-Proton` (or `default_proton`, or a game's `[compat] proton`) for all of them. To help you
choose, game pages show the [ProtonDB](https://www.protondb.com) tier and the Steam Deck review
(Verified, Playable, Unsupported, and what Valve's review flagged); the ProtonDB chip opens the
game's page there, where players say which Proton version and settings worked
([SELF_HOSTING.md](SELF_HOSTING.md#linux-compatibility-ratings)).

## Recommended Steam Deck setup

1. In Desktop Mode install Plume Desktop (a build of `apps/desktop`) and `umu-run` (above).
2. Start Plume Desktop, open Settings and enter the server URL and token (or run
   `plume login <url> --token <token>`).
3. Install the games you want on the Deck (from the game's page, or `plume install <id>`).
   Save locations need no setup; they come from the server and are detected on first play if the
   game is unknown.
4. Add them to Steam: Settings -> Steam -> *Add all installed games* (or `plume steam add --all`).
5. Restart Steam (or reboot to Gaming Mode). The games appear in the Non-Steam section of the
   library with artwork.
6. Launch from Gaming Mode. Plume syncs saves, runs the game and uploads the result when you quit.
   To browse the whole library, add `plume-desktop` itself as a non-Steam game; it opens in Big
   Picture mode automatically.

To install games on the Deck from another machine, turn on *Settings -> Remote management*.
Commands run while the desktop app is open (not on the `--play` screen). To accept them without the
app, run `plume agent` as a user service:

```ini
# ~/.config/systemd/user/plume-agent.service
[Service]
ExecStart=%h/.cargo/bin/plume agent
Restart=on-failure

[Install]
WantedBy=default.target
```

```sh
systemctl --user enable --now plume-agent
```

![Save conflict in Big Picture](../apps/desktop/docs/screenshots/bigpicture-conflict.jpg)
