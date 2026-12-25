# Winlator in Plume

This module is [Winlator](https://github.com/brunodev85/winlator) 11.3 by BrunoSX, built into
Plume's Android app as a library so that Plume can run Windows games itself. It is licensed
under the GNU LGPL 2.1 (see [LICENSE](LICENSE)); Plume's changes to it are under the same
licence and are listed below.

Source: `brunodev85/winlator-app` at commit `d8a1a25084afa1530e76cf2739b8aa730624b7f3`
("app: Bump version code to 34"), the commit the `v11.3.0` release of `brunodev85/winlator`
pins. `src/main/{java,cpp,res,jniLibs}` and the small assets are copied unchanged except
where noted here.

## Where the large archives come from

Winlator's `.tzst` assets (Wine and its system files, Box64, graphics drivers, DXVK/VKD3D,
Windows components: about 150 MB) are not in this repository or in Plume's APK. The first
time they are needed, `com.winlator.plume.RuntimePack` downloads the official
`Winlator_11.3.apk` from the `v11.3.0` release on GitHub, checks it against the pinned
SHA-256 (`5593adf0…30dc`), and copies its `assets/**.tzst` into `files/winlator-pack/`. Those
files are byte for byte the ones in the source tree above (checked when this was set up).
Everything else in `assets/` is in the APK.

## Changes from upstream

- **Package and paths.** Winlator's system files are compiled for
  `/data/data/com.winlator/files/rootfs`: the ELF interpreter, library paths, fontconfig and
  more name it (454 places, all with that exact prefix). Plume keeps them at
  `/data/data/dev.plume.launcher/rootfs`, which has the same length, and
  `plume/PathPatcher` rewrites the prefix byte for byte while archives are unpacked (file
  contents and symbolic link targets). `RootFS.find`, `AppUtils.INTERNAL_STORAGE` and the
  three paths in `cpp/*/include/{gladio,vortek,winlator}.h` point at Plume's package. This
  only works in an app with the id `dev.plume.launcher`; `PlumeRuntime` refuses otherwise.
- **Archives** are read through `RuntimePack.open` (`TarCompressorUtils`, `FileUtils`), which
  prefers the downloaded pack and falls back to the APK's assets.
- **Manifest.** A library manifest: no launcher entry, every component in a separate `:game`
  process and task, the `FileProvider` renamed to `core/WinlatorFileProvider` with authority
  `<applicationId>.winlator.FileProvider` (so it cannot clash with Plume's provider or an
  installed Winlator), `res/xml/file_paths.xml` renamed to `winlator_file_paths.xml`.
- **Headless setup.** `RootFSInstaller.installSync` (the system files without the progress
  dialog) and a public `ContainerManager.createContainer`, used by `plume/PlumeRuntime`.
- **Starting a game from Plume** (`XServerDisplayActivity`, intent extra `plume_game_id`): the
  arguments come from `plume_exec_args` and the file name is never split at a space, and
  when the game ends the activity closes and its process exits instead of restarting into
  Winlator's file manager, which returns the user to Plume.
- **Save sync.** `PlumeRuntime.windowsPrefix` returns the container's Wine prefix and
  `WINDOWS_USER` its Windows user, so Plume (same app, same storage) can sync saves that games
  keep in their Windows profile, not only those inside the game folder.
- **OpenGL through Zink.** `PlumeRuntime` creates its container with Mesa's Zink as the OpenGL
  driver instead of Gladio, and moves an existing container that is still on Gladio over once
  (`applyOpenGLDefault`; a driver chosen in Winlator's settings is kept). On the Pixel 10 Pro
  (PowerVR, Vortek) Gladio left Godot 3 games grey or black and LÖVE games without text, while
  with Zink Cruelty Squad and Dome Keeper run; DXVK games (Unity, GameMaker, KEX) are unaffected.
- **Touch.** "Move cursor to touchpoint" is on by default (`XServerDisplayActivity`,
  `SettingsFragment`) and works like a touchscreen (`TouchpadView.handleDirectTouch`): the left
  button goes down where a finger touches and comes up where it lifts, so dragging works; a
  second finger tapping makes a right click. Upstream clicked only on a quick tap, at the
  cursor's old position.
- **Raw mouse motion.** `XServer.injectPointerMove` (absolute moves: direct touch, a mouse)
  also sends XInput2 raw motion, as `injectPointerMoveDelta` already did. Wine builds Windows
  raw input from it; without it, games that read raw input (Unity 6) never saw the cursor
  move, and their clicks landed where it used to be.
- **Library build.** A library's resource ids are not compile-time constants, so the nine
  `switch` statements on `R.id.*` (menus and buttons) are written as `if`/`else if` chains
  with the same branches. The native code is built with NDK 24.0.8215888, as upstream does.
- **Android 17.** `cpp/libadrenotools/lib/linkernsbypass/android_linker_ns.cpp` found the
  linker's `__loader_dlopen` by scanning `dlopen`'s machine code for its first `BL`. On
  Android 17 that lands elsewhere and loading `libvortekrenderer.so` crashes the game process
  (SIGILL). It now reads the address from the linker's symbol table and gives up cleanly if it
  is not there. Its `mprotect` of a stack page (meant for the function) is removed: Android
  refuses executable stacks. `src/hook/hook_impl.cpp` checks that the bypass loaded before
  using it: GameNative's patch `0002-hook-impl-check-linkernsbypass-before-use.patch`
  ([utkarshdalal/GameNative](https://github.com/utkarshdalal/GameNative), GPL-3.0), which
  fixed the same Android 17 crash its own way.
- **Unity 6 clicks.** Unity 6 reads the mouse only as `WM_POINTER` messages, which Wine
  10.10 never sends (`EnableMouseInPointer` is a stub until Wine 11.3), so its clicks never
  registered. For Unity 6 games `XServerDisplayActivity.installUnity6PointerFix` puts the
  MIT-licensed pointer fix from `unity6-ptrfix/` (see its PLUME.md) next to the executable.
- **No AVX by default.** The built-in Box64 presets set `BOX64_AVX=0`
  (`box64/Box64PresetManager`), as GameNative's do. With AVX, Box64 0.4.4 corrupted the shadow
  geometry of Towers of Babble (identically under DXVK, VKD3D and WineD3D) and made Megabonk
  fail to create its render textures; without it both run correctly. Custom presets and
  container environment variables can still turn it on.
- **DXVK 2 on capable drivers.** `cpp/winlator/src/gpu_helper.c` decides between DXVK 2.4.1
  and 1.10.3 for Vortek. Upstream required one exact Vulkan feature set, so a driver with
  more features, or without ones DXVK 2 can do without, got 1.10.3: the Pixel 10 Pro's PowerVR
  (Vulkan 1.4) did, and Megabonk's sky, horizon, water and depth of field rendered wrong. Now
  only a missing feature DXVK 2 needs counts (BC textures are decoded by Vortek; depth bounds,
  pipeline statistics, sparse, variable multisample rate and inherited queries are optional),
  and the cached result moved to `.vk-api-version-2` so the check runs again after updating.
- **Added** `plume/` (`PlumeRuntime`, `RuntimePack`, `PathPatcher`), `consumer-rules.pro`
  (keep rules for Plume's minified release build) and `res/raw/winlator_keep.xml`.

## Why Plume targets API 28

Winlator runs Box64 and Wine from the files it unpacks into app storage. Android forbids
executing app-private files for apps that target API 29 or later, so Winlator targets 28, and
so does Plume's app (`app/build.gradle.kts`). Plume's own code does not depend on newer
target behaviour; shared storage access uses the storage permission accordingly.

## Updating to a newer Winlator

1. Copy the new `app/src/main` over `src/main` (leave out `assets/**.tzst`) and re-apply the
   changes above (search for `Plume` in the sources).
2. Check that every compiled-in path still has the form `/data/data/com.winlator/files/rootfs`
   (unpack the `.tzst` files and grep for `com.winlator`).
3. Update `RuntimePack.VERSION`, `URL`, `SHA256` and `SIZE`. A new `VERSION` downloads the new
   pack, and `RootFSInstaller.LATEST_VERSION` decides whether the system files are reinstalled.
