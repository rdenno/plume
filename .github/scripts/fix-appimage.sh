#!/usr/bin/env bash
# Remove bundled Wayland libraries from a built Tauri AppImage and repack it.
#
# Tauri builds the Linux AppImage on ubuntu-22.04. linuxdeploy bundles older
# libwayland-{cursor,egl,server}.so* copies while leaving libwayland-client.so.0
# to load from the host OS. On newer Wayland desktops (e.g. Fedora 45 / GNOME),
# mixing host and bundled libwayland libraries causes improper window maximize
# and blank/white frames when moving the window.
#
# Usage: bash .github/scripts/fix-appimage.sh <path/to/Plume_*.AppImage>
set -euo pipefail

appimage="${1:-}"
if [ -z "$appimage" ] || [ ! -f "$appimage" ]; then
  echo "usage: fix-appimage.sh <AppImage>" >&2
  exit 1
fi

appimage="$(realpath "$appimage")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cd "$work"
chmod +x "$appimage"
APPIMAGE_EXTRACT_AND_RUN=1 "$appimage" --appimage-extract >/dev/null
chmod -R a+rX squashfs-root

# Drop bundled libwayland-* so all four libraries resolve coherently from the host.
removed=0
for lib in libwayland-client.so libwayland-cursor.so libwayland-egl.so libwayland-server.so; do
  while IFS= read -r -d '' f; do
    echo "removing bundled $(basename "$f")"
    rm -f "$f"
    removed=$((removed + 1))
  done < <(find squashfs-root/usr/lib -maxdepth 2 -name "${lib}*" -print0)
done

if [ "$removed" -eq 0 ]; then
  echo "no bundled libwayland libraries found; leaving AppImage unchanged"
  exit 0
fi

tool="$(command -v appimagetool || true)"
if [ -z "$tool" ]; then
  tool="$work/appimagetool-x86_64.AppImage"
  curl -fsSL -o "$tool" \
    https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
  chmod +x "$tool"
fi

repacked="$work/repacked.AppImage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream squashfs-root "$repacked"
mv "$repacked" "$appimage"
echo "repacked $appimage without $removed bundled libwayland file(s)"
