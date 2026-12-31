#!/usr/bin/env bash
# Patch a built Tauri Linux AppImage for modern desktops and repack it.
#
# Tauri builds the Linux AppImage on ubuntu-22.04:
# 1. linuxdeploy bundles older libwayland-{cursor,egl,server}.so* copies while
#    leaving libwayland-client.so.0 to load from the host OS. Mixing host and
#    bundled libwayland versions breaks window handling on newer Wayland desktops.
# 2. The bundled ubuntu-22.04 libwebkit2gtk-4.1.so.0 hits a Skia SIGABRT in
#    colrv1_configure_skpaint (std::vector::operator[] assertion __n < this->size())
#    when rendering Noto-COLRv1.ttf, crashing WebKitWebProcess and leaving a blank
#    white window. Rejecting Noto-COLRv1.ttf via an AppImage-local fontconfig file
#    avoids the crash without affecting other apps or raising the glibc baseline.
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

# Drop bundled libwayland-* so all four libraries resolve coherently from the host.
removed=0
for lib in libwayland-client.so libwayland-cursor.so libwayland-egl.so libwayland-server.so; do
  while IFS= read -r -d '' f; do
    echo "removing bundled $(basename "$f")"
    rm -f "$f"
    removed=$((removed + 1))
  done < <(find squashfs-root/usr/lib -maxdepth 2 -name "${lib}*" -print0)
done

# Ship a fontconfig wrapper that rejects Noto-COLRv1.ttf for this AppImage only.
mkdir -p squashfs-root/usr/share/plume squashfs-root/apprun-hooks
cat > squashfs-root/usr/share/plume/no-colrv1.conf <<'EOF'
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
  <include ignore_missing="yes" prefix="xdg">fontconfig/fonts.conf</include>
  <!-- Avoid WebKitGTK Skia SIGABRT in colrv1_configure_skpaint on Noto-COLRv1.ttf. -->
  <selectfont>
    <rejectfont>
      <glob>*/Noto-COLRv1.ttf</glob>
    </rejectfont>
  </selectfont>
</fontconfig>
EOF

cat > squashfs-root/apprun-hooks/plume-no-colrv1.sh <<'EOF'
#! /usr/bin/env bash
if [ -z "${FONTCONFIG_FILE:-}" ] && [ -f "${this_dir:-$APPDIR}/usr/share/plume/no-colrv1.conf" ]; then
  export FONTCONFIG_FILE="${this_dir:-$APPDIR}/usr/share/plume/no-colrv1.conf"
fi
EOF

if ! grep -q 'plume-no-colrv1.sh' squashfs-root/AppRun; then
  awk '
    /^exec / && !done {
      print "source \"$this_dir\"/apprun-hooks/\"plume-no-colrv1.sh\""
      done = 1
    }
    { print }
  ' squashfs-root/AppRun > "$work/AppRun.new"
  mv "$work/AppRun.new" squashfs-root/AppRun
  chmod +x squashfs-root/AppRun
fi
# AppRun is linuxdeploy's script ending in `exec`: anything else and the hook would be
# silently missing, so stop the release instead.
if ! grep -q 'plume-no-colrv1.sh' squashfs-root/AppRun; then
  echo "AppRun has no exec line to hook the COLRv1 workaround into" >&2
  exit 1
fi

chmod -R a+rX squashfs-root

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
echo "repacked $appimage (removed $removed bundled libwayland file(s), added COLRv1 workaround)"
