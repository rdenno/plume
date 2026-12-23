# Plume on Android

The Android app is the desktop launcher built for Android (Tauri 2): the same library, Discover,
wishlist and settings screens, plus an Android layer for running games on the device.

**Status: early.** An early build has been opened on a physical phone, but connecting to a
server, installing and launching games have not been tried on one, or with any of the
third-party apps; the way each app is started was read from its source code. The phone layout
was checked in a desktop browser with sample data. Expect rough edges, and expect many Windows
games not to run well at all.

## Install

1. Download `plume-android-v<version>-arm64.apk` from the latest GitHub release. (Builds of
   pull requests are the `plume-android-arm64` artifact of the **Android** workflow run.)
2. Open the APK on the device and allow your browser or file manager to install apps.
3. Start Plume and enter your server URL and token. For a server on your LAN use its IP
   address (`http://192.168.1.10:7878`); `.local` host names often do not resolve on Android.

Requirements: Android 7 or newer on a 64-bit ARM device.

## Permissions

| Permission | Why | When |
| --- | --- | --- |
| All files access (storage on Android 10 and older) | Games are kept in `Download/Plume/` so that other apps can run them, and Plume reads the saves those apps write there | Asked at the first install |
| Install unknown apps | Installing native Android games | Asked at the first APK install; Android also confirms each install |

Managing your library needs neither.

## Updating and reinstalling

Install a newer APK over the old one and everything stays. Uninstalling Plume first makes Android
delete its settings, but not the games in `Download/Plume/`. After a reinstall:

1. Enter the server URL and token again. The device keeps its place in the Devices list: its id
   comes from Android and is the same after a reinstall (not after a factory reset).
2. Allow file access, on the Devices screen or under Settings → This Android device. Plume then
   looks for games already in `Download/Plume/` and checks every file against the server. A
   complete game counts as installed again. One with changed files shows an update, which repairs
   it. One with missing files stays "not installed"; installing it downloads only what is missing.

Versions up to 0.1.2 used a random id, so a phone reinstalled with one of those left an old entry
behind. Remove it once with **Forget…**.

Releases up to 0.1.3 were each signed with a different key, so none of them could update the one
before. Later releases are all signed with one release key: uninstall Plume once to move to the
first of them, and update in place from then on. The id from Android also depends on the signing
key, so that move adds one more device entry to forget.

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

Plume contains **no Windows emulator**. It downloads the game to `Download/Plume/<game>/` and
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

## Why other apps instead of a built-in emulator

Running x86 Windows games on Android takes Wine, an x86 emulator (FEXCore or Box64), DXVK,
GPU drivers, an X server, audio and input handling. FEX-Emu itself targets Linux, not Android;
GameNative, the Winlator forks and GameHub are the projects that do that integration, and they
move quickly. A built-in runtime would be a new runner next to the two above
(`crates/plume-client/src/android.rs`); it does not exist yet. Termux-based setups such as
Mobox offer no way for another app to start a game, so they are not supported.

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
