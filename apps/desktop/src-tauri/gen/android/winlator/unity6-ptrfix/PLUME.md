# Unity 6 pointer fix

`version_ptrfix.c` and `version.def` are [FurkanDGN/unity6-wine-pointer-fix](https://github.com/FurkanDGN/unity6-wine-pointer-fix)
at commit `a35847196330fb2e2ef651244047c8d961b0147d`, unchanged (MIT, see [LICENSE](LICENSE)).

Unity 6 calls `EnableMouseInPointer` and then reads the mouse only through `WM_POINTER`
messages. Wine before 11.3 stubs that call ([Wine bug 53847](https://bugs.winehq.org/show_bug.cgi?id=53847)),
and Winlator 11.3 ships Wine 10.10, so in Unity 6 games the cursor moved but no click
registered. This `version.dll` reports success for that call and mirrors the mouse messages
the game reads as pointer messages.

CI builds it with MinGW (`x86_64-w64-mingw32-gcc`, see `.github/workflows/android.yml`) into
`src/main/assets/plume/unity6-ptrfix/version.dll`, which is not checked in. For a local build:

    make -C unity6-ptrfix && mkdir -p src/main/assets/plume/unity6-ptrfix && cp unity6-ptrfix/version.dll src/main/assets/plume/unity6-ptrfix/

Without it the APK still builds; Unity 6 games then run without the fix.

Plume uses it only for Unity 6 games (`plume-client`'s `android::builtin_launch` reads the
engine version from the game's data): `XServerDisplayActivity` copies it next to the game's
executable, unless the game ships a `version.dll` of its own, and adds `version=n,b` to
`WINEDLLOVERRIDES`. It can go once the runtime's Wine is 11.3 or newer.
