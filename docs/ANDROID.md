# Plume on Android

The Android app is the desktop launcher built for Android (Tauri 2): the same library, Discover,
wishlist and settings screens, plus an Android layer for running games on the device.

**Status: early.** The app is in use on a phone, but the built-in Windows runtime is new and
has only been built, not yet run on a device; the way the third-party apps are started was
read from their source code. The phone layout
was checked in a desktop browser with sample data. Expect rough edges, and expect many Windows
games not to run well at all.

## Install

1. Download `plume-android-v<version>-arm64.apk` from the latest GitHub release. (Builds of
   pull requests are the `plume-android-arm64` artifact of the **Android** workflow run.)
2. Open the APK on the device and allow your browser or file manager to install apps.
3. Start Plume and enter your server URL and token. For a server on your LAN use its IP
   address (`http://192.168.1.10:7878`); `.local` host names often do not resolve on Android.

Requirements: Android 8 or newer on a 64-bit ARM device. Windows games need about 1 GB of free
storage for the built-in runtime, on top of the games themselves.

## Permissions

| Permission | Why | When |
| --- | --- | --- |
| Files and media (storage) | Games are kept in `Download/Plume/`, which the built-in runtime maps to drive `D:`, and Plume reads the saves written there | Asked at the first install |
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

### Windows games, built in

Plume runs Windows games itself, with [Winlator](https://github.com/brunodev85/winlator) 11.3
(Wine, Box64, DXVK and Mesa drivers) built into the app. Nothing else needs installing.

- **First use.** Winlator's runtime files (about 160 MB) are not in Plume's APK. They are
  downloaded from the official Winlator 11.3 release on GitHub, checked against a fixed
  SHA-256, and unpacked (about 1 GB). This happens when you first press **Play** on a Windows
  game, the game page showing the progress, or right away when this device is set up mainly
  for playing (Settings → On this device), or with **Set up now** under Settings → This
  Android device. An interrupted download resumes.
- **Play** opens the game full screen, in landscape. Plume's Windows environment (a Winlator
  "container") is created for you; the game's folder is drive `D:` (`D:\Plume\<game>`).
  Android's **Back** opens Winlator's menu (keyboard, input controls, task manager, exit).
  When the game exits, you are back in Plume.
- **Play time** is recorded, and saves kept inside the game's folder sync before and after
  playing, as on desktop. Saves a game writes elsewhere (`AppData`, `Documents`) stay inside
  the Windows environment and are not synced yet.
- **Settings** (graphics driver, DXVK, Box64 preset, screen size, on-screen controls, external
  controllers) are Winlator's own screens: Settings → This Android device → Windows runtime →
  **Settings**. Plume uses Winlator's defaults: Turnip on Adreno GPUs, Vortek (Vulkan
  passthrough) on others.
- Only one Windows game runs at a time.

Plume's app targets Android API level 28 for this, as Winlator does: newer target levels may
not run programs from app storage. Android may show that Plume "was built for an older
version of Android"; that is expected. Android 12 and later also limit how many background
processes an app may start, which can end a game that starts many of them; Winlator's notes
on the "phantom process killer" apply.

### Windows games, through another app

Under Settings → This Android device → **Run Windows games with** you can pick an installed
compatibility app instead. Plume then downloads the game to `Download/Plume/<game>/` and hands
it to that app:

| App | What Play does | One-time setup |
| --- | --- | --- |
| Winlator Cmod and Bionic/Ludashi forks | Starts the game, using a shortcut file Plume writes to `Download/Plume/.shortcuts/` | Open the app once and create a container. If it is not container 1, set its number in Plume. Drive `D:` must stay mapped to `Download` (the default) |
| [GameNative](https://github.com/utkarshdalal/GameNative) | Asks it to start the game | In GameNative, grant all files access and add `Download/Plume/<game>` as a custom game (once per game) |
| Winlator (official) | Opens the app | Run the `.exe` yourself from `D:\Plume\<game>` |
| GameHub, GameHub Lite | Opens the app | Import the `.exe` from `Download/Plume/<game>` as a local game |

A direct start is only attempted when the installed app actually exports the activity; if not,
Plume opens the app and tells you what to run. Plume cannot see whether a game started in
another app, so play time is not tracked for those.

GameNative notes that games in shared storage can be unstable on some devices (it prefers its
private storage). If it moves or imports a copy of a game, Plume no longer sees that copy's
saves.

Good candidates are light, older or 2D games without DRM or anti-cheat. Compatibility depends
on the runtime, its settings and your GPU (Adreno fares best).

## Play time and achievements

Play time is recorded for Windows games run by the built-in runtime, from the moment the game
starts until it exits. It is not recorded for native Android games or games run in other apps,
which Plume cannot watch: it notes when you last started them, not for how long. Achievements
are not captured on Android (the [GOG Galaxy stand-in](CONTRACTS.md) and Goldberg capture are
desktop-only). A game's page still shows the play time and achievements from your other
devices.

## Cloud saves

Saves are synced only when Plume can see **all** of them: every save location of the game must
be inside its own folder (`<base>/…` in `plume.toml` or the server's save paths). Saves a game
writes under `AppData`, `Documents` and the like live inside the Windows environment (the
built-in runtime's, or another app's private one, which Plume cannot read); Plume does not sync
those yet. For such games sync is switched off on Android entirely,
so a partial or empty save set is never uploaded over your real one. Save location detection
does not run on Android either.

When sync applies:

- **Play** syncs before starting the game.
- With the built-in runtime, saves upload when the game exits. With another app, Plume is not
  told when the game exits, so new saves upload the next time you press **Play** or **Sync
  saves**; do that before playing on another device.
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
Winlator is the `winlator` module next to the app. Its native code needs NDK 24.0.8215888 and
CMake 3.22.1 as well (`ndk;24.0.8215888` and `cmake;3.22.1` in the SDK manager). Its
[PLUME.md](../apps/desktop/src-tauri/gen/android/winlator/PLUME.md) lists what Plume changed and
how to update it.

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
patch in [gamehub-oss](https://github.com/gamehublite/gamehub-oss). The official Winlator app
(`com.winlator`) exports no activity to start games with, so Plume only opens it; its source
([brunodev85/winlator-app](https://github.com/brunodev85/winlator-app), LGPL 2.1) is what the
built-in runtime is made from.
