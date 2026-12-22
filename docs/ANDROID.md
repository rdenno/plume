# Plume on Android

The Android app is the desktop launcher built for Android (Tauri 2): the same library, Discover,
wishlist and settings screens, plus an Android layer for running games on the device.

**Status: early.** An early build has been opened on a physical phone, but connecting to a
server, installing and launching games have not been tried on one, or with any of the
third-party apps; the way each app is started was read from its source code. The phone layout
was checked in a desktop browser with sample data. The built-in
[Windows support](#windows-support-built-in-experimental) has not run on a phone at all. Expect
rough edges, and expect many Windows games not to run well at all.

## Install

1. Open the latest run of the **Android** workflow on GitHub and download the
   `plume-android-arm64` artifact (a zip holding `plume-arm64.apk`).
2. Open the APK on the device and allow your browser or file manager to install apps. Plume is
   built for API 28 ([why](#why-the-app-targets-api-28)), so Play Protect may warn that it is
   made for an older version of Android.
3. Start Plume and enter your server URL and token. For a server on your LAN use its IP
   address (`http://192.168.1.10:7878`); `.local` host names often do not resolve on Android.

Requirements: Android 7 or newer on a 64-bit ARM device.

## Permissions

| Permission | Why | When |
| --- | --- | --- |
| All files access (storage on Android 10 and older) | Games are kept in `Download/Plume/` so that other apps can run them, and Plume reads the saves those apps write there | Asked at the first install |
| Install unknown apps | Installing native Android games | Asked at the first APK install; Android also confirms each install |

Managing your library needs neither.

## Using it on a phone or tablet

The app asks at first run what it is mainly for on this device, and you can change the answer
under Settings → On this device:

| Choice | Start screen | Main button on a game page |
| --- | --- | --- |
| Play on this device | Library | Install on this device |
| Manage my other devices | Devices | Install on your other device |

The other action is always there: every game page offers both this device and another one. With
more than one other device, pick it from the list next to the button; Plume remembers the choice.
A device is listed only when remote management is on there.

**Back** closes whatever is on top (screenshot viewer, dialog, menu, game page, store page),
then returns to the start screen, and leaves the app from there. Big Picture mode and Steam
shortcuts are desktop features and are hidden on Android. Both themes have a phone layout;
Graphite, the default, is the one it was designed for.

### Letting other devices install onto this one

Settings → Remote management, off by default. Requests run **only while Plume is open**: there is
no background service, so a request stays queued until you open the app, and Android may
interrupt a download when you switch away. The interrupted request is picked up again the next
time; if it shows as failed, send it again. Also:

- Grant file access here first; a request cannot ask for it and fails without it.
- A native Android game is downloaded, but press **Play** here to install the app. Android needs
  someone to confirm it.
- A remote uninstall removes the downloaded files, not an installed Android app.
- An update or uninstall is refused while saves that Plume syncs cannot be uploaded.

## What runs

### Native Android games (`.apk`)

Put the APK in the game's library folder on the server (split APKs next to it, named
`split_*.apk` or `config.*.apk`). A game with `.apk` files and no Windows launch target is
treated as an Android game: installing it in Plume downloads it and opens Android's install
dialog, **Play** starts it, **Uninstall** removes the files and then asks Android to remove the
app.

- Android keeps each app's saves private: **no cloud saves** for these games.
- `.obb` expansion files, `.xapk`, `.apks` and `.apkm` bundles are not supported.

### Windows games, through a compatibility app

Plume cannot launch Windows games itself. It downloads the game to `Download/Plume/<game>/` and
hands it to an app you install yourself, which brings Wine and Box64 / FEXCore. **Play** uses
the app chosen under Settings → This Android device, otherwise the first installed one from
this table.

| App | What Play does | One-time setup |
| --- | --- | --- |
| Winlator Cmod and Bionic/Ludashi forks | Starts the game, using a shortcut file Plume writes to `Download/Plume/.shortcuts/` | Open the app once and create a container. If it is not container 1, set its number in Plume. Drive `D:` must stay mapped to `Download` (the default) |
| [GameNative](https://github.com/utkarshdalal/GameNative) | Asks it to start the game | In GameNative, grant all files access and add `Download/Plume/<game>` as a custom game (once per game) |
| Winlator (official) | Opens the app | Run the `.exe` yourself from `D:\Plume\<game>` |
| GameHub, GameHub Lite | Opens the app | Import the `.exe` from `Download/Plume/<game>` as a local game |

A direct start is only attempted when the installed app actually exports the activity; if not,
Plume opens the app and tells you what to run. Plume cannot see whether a game started, so
playtime is not tracked on Android.

GameNative notes that games in shared storage can be unstable on some devices (it prefers its
private storage). If it moves or imports a copy of a game, Plume no longer sees that copy's
saves.

Good candidates are light, older or 2D games without DRM or anti-cheat. Compatibility depends
on the compatibility app, its settings and your GPU (Adreno fares best); Plume changes none of
that.

## Windows support (built in, experimental)

Plume is learning to run Windows games itself. What exists today installs the runtime and tests
it; **it does not launch games**: there is no display, Direct3D, audio or input yet, and
**Play** keeps using the compatibility app above.

The APK contains no Wine, FEX, graphics drivers or root filesystem. **Settings → Windows
support → Install Windows support** (also offered on a Windows game's page) downloads them into
the app's private storage, shows the size and progress, resumes an interrupted download, and
checks every file against a SHA-256 checksum built into Plume. A new component version arrives
with a Plume update, which then offers **Update**. **Remove** deletes all of it.

### Testing it on a phone

1. Have about 2.5 GB free. The install is a 118 MB download that takes about 0.9 GB; the test
   needs another 1.1 GB for a temporary Windows folder.
2. Settings → Windows support → **Install Windows support**.
3. **Run self test** and leave Plume on screen. The first run takes a few minutes.
4. **Share log** (or Copy log).

| Stage | What it shows |
| --- | --- |
| Check this device, Check the downloaded files | 64-bit ARM, and the pinned versions are intact |
| Run a downloaded program | Android lets Plume start what it downloaded (`wine --version`) |
| Create a test Windows folder, Start the Wine server, Set up Windows | A Wine prefix can be built and Wine can set it up |
| Run a Windows command | `wine cmd /c ver`. This is ARM code: no x86 emulation involved |
| Run 64-bit / 32-bit x86 code through FEXCore | Two small programs (`crates/plume-client/probe`) do arithmetic with a known result, and FEXCore's library has to be loaded |

A yellow **!** on an x86 stage means it only worked with FEXCore's memory-ordering emulation
turned off (`FEX_TSOENABLED=0`). The log records the device, each command, its output and, after
a failure, matching lines of the app's own Android log. If a stage says it was killed (signal
9), Android's limit on background processes is a likely cause; **Developer options → Disable
child process restrictions** lifts it (not tried).

**Verified so far:** unpacking and checksumming the real component files and then the whole self
test, on an x86 PC running the ARM64 binaries under `qemu-user` with the C library of an Android 9
system image. (The files were fetched separately there: Plume's own downloader has only run
against a test server.)
There, every stage passes, but the two x86 stages only with `FEX_TSOENABLED=0`; the fault looks
like a `qemu` bug (the address is exactly 512 bytes off, a negative store offset read as
unsigned), so a phone should not show it. **Not verified:** anything on a real device,
including whether Android 16 or 17 lets every stage through.

### What gets downloaded

Plume does not ship or mirror these; the phone fetches them from their publisher
(`downloads.gamenative.app`, the [GameNative](https://github.com/utkarshdalal/GameNative)
project). The publisher lists no checksums, so the pins are of the files as downloaded on
2026-12-22.

| Component | Download | Licence | Source |
| --- | --- | --- | --- |
| Proton 11.0-3 ARM64EC, build 8 | 116 MB | LGPL-2.1-or-later (Wine) with Proton's additions | [GameNative/proton-wine `aa20b30`](https://github.com/GameNative/proton-wine/tree/aa20b309133f1797808d081397f54956fd45fca7) |
| FEXCore 2611, GameNative build 13 | 2 MB | MIT | [GameNative/FEX](https://github.com/GameNative/FEX) (the build does not record its patch commit) |

Inside the Proton download, two things are less clear-cut:

- `lsteamclient`, Proton's bridge to the Steam client, is built with Valve's Steamworks SDK
  headers, which have their own proprietary terms. Plume does not use it.
- `prefixPack.txz`, the Windows folder template, comes from
  [GameNative/bionic-prefix-files](https://github.com/GameNative/bionic-prefix-files), which has
  no licence file. It holds Wine's placeholder DLLs and registry, and
  [AkelPad](https://akelpad.sourceforge.net/) (BSD) in place of Notepad.

GameNative also has closed-source libraries (`libredirect.so`, `libsteambootstrap.so`,
`libkgslshim.so`) and a Linux root filesystem without a per-package licence list. Plume
downloads none of them. GameNative's build for API 28 does not preload `libredirect` by
default, and nothing tested here needed it.

Which component sits where, and the environment Wine gets, follow GameNative (GPL-3.0) as its
source shows them; the code is Plume's own.

### Why the app targets API 28

From API 29 on, Android does not let an app run programs from its own writable storage (W^X).
A runtime downloaded after install needs exactly that. Plume therefore sets `targetSdk` to 28,
whose SELinux domain keeps the permission (Android 17's policy still exempts it). Termux's
F-Droid build and GameNative's "legacy" build do the same.

| | Target API 28 (chosen) | Target a current API and start programs through `/system/bin/linker64` |
| --- | --- | --- |
| Running downloaded programs | Allowed as they are | Every start has to be rewritten: a preload library for `exec`, patches to Wine, fixes where it reads `/proc/self/exe` |
| Installing | Android 14+ only refuses targets below 23/24, so it installs. Play Protect may warn that the app is built for an older Android | No warning |
| Google Play | Not possible | Possible in principle |
| Newer restrictions and hardening | Not applied to Plume. Its storage access is unchanged (All files access); Android 17's local network permission is not needed | Applied; Android 17 would require the local network permission to reach a server on your LAN |

Updating over a build that targeted API 37 should work (Android only refuses going below 23),
but has not been tried on a device; if it fails, uninstall first (games stay in
`Download/Plume`).

### Next: display, graphics, sound and input

Not built. Plume will own one Wine prefix per game, so that cloud saves, play time and Goldberg
achievements can work as on Linux, and keep the hand-off as a fallback; a save set that is empty
or unreadable must never replace the cloud copy.

For the Pixel 10 (Tensor G5, Imagination PowerVR DXT-48): the usual Turnip drivers are for
Adreno only, so Direct3D has to go through DXVK or VKD3D-Proton onto the phone's own Vulkan
driver. GameNative [reported Pixel 10 support from
0.9.0](https://github.com/utkarshdalal/GameNative/discussions/817) and works around PowerVR
driver gaps with a [Vulkan wrapper driver in its Mesa fork](https://github.com/GameNative/mesa/pull/32).
Plume has tried none of this.

## Play time and achievements

Neither is recorded for games run on this device. They run in other apps, which Plume cannot
watch: it notes when you last started a game, not for how long, and the
[GOG Galaxy stand-in](CONTRACTS.md) and Goldberg capture are desktop-only. A game's page still
shows the play time and achievements earned on your other devices.

## Cloud saves

Saves are synced only when Plume can see **all** of them: every save location of the game must
be inside its own folder (`<base>/…` in `plume.toml` or the server's save paths). Saves a game
writes under `AppData`, `Documents` and the like live inside the compatibility app's private
prefix, which no other app can read. For such games sync is switched off on Android entirely,
so a partial or empty save set is never uploaded over your real one. Save location detection
does not run on Android either.

When sync applies:

- **Play** syncs before starting the game.
- Plume is not told when the game exits, so new saves upload the next time you press **Play**
  or **Sync saves**. Do that before playing on another device.
- **Verify**, **update** and **Uninstall** first upload unsynced saves, and stop if they cannot.
  Saves Plume does not sync (see above) but that sit inside the game folder are deleted with it
  on **Uninstall**, as are the saves of a game that was removed from the server.

## Build

Needs Node 22, Rust with the `aarch64-linux-android` target, Java 17 or newer, and the Android
SDK with `platforms;android-37.0`, `build-tools;36.0.0` and an NDK (CI uses 28.2.13676358).

```sh
rustup target add aarch64-linux-android
export ANDROID_HOME=~/Android/Sdk NDK_HOME=$ANDROID_HOME/ndk/28.2.13676358
cd apps/desktop && npm ci
npm run tauri android build -- --apk --target aarch64
# apps/desktop/src-tauri/gen/android/app/build/outputs/apk/universal/release/
```

`npm run tauri android dev` runs it on a connected device with hot reload. The Android project
in `apps/desktop/src-tauri/gen/android` is checked in; the plugin is `PlumePlugin.kt` there.

### Signing

An update installs over the old app only when both are signed with the same key. CI uses the
key from the repository secrets `ANDROID_KEYSTORE_BASE64` (the keystore, base64 encoded),
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`. Without them it
signs with a debug key kept in the Actions cache, which GitHub may evict; you then have to
uninstall Plume before installing the newer build (downloaded games stay in `Download/Plume`,
and installing them again only verifies the files). Set the secrets if you use the app for real.

## Sources

How the other apps are started was checked against their source (December 2026):
GameNative's `AndroidManifest.xml`, `IntentLaunchManager.kt` and `CustomGameScanner.kt`;
`XServerDisplayActivity.java` and `Shortcut.java` in
[coffincolors/winlator](https://github.com/coffincolors/winlator) and
[StevenMXZ/Winlator-Ludashi](https://github.com/StevenMXZ/Winlator-Ludashi); and the manifest
patch in [gamehub-oss](https://github.com/gamehublite/gamehub-oss). The official
[Winlator](https://github.com/brunodev85/winlator) repository publishes no app source to check,
so Plume only opens it.
