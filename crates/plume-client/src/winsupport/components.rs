//! The downloadable pieces of Windows support, pinned by size and SHA-256.
//!
//! Plume does not ship or mirror any of these: the launcher downloads them from their
//! publisher when the user asks for Windows support. A new version reaches users only with a
//! Plume release that changes the pin, so what runs is exactly what was checked here.
//! Licences are recorded per component; see `docs/ANDROID.md`.

/// How an archive is compressed. Both are tar files underneath.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archive {
    TarZstd,
    TarXz,
}

#[derive(Debug, Clone, Copy)]
pub struct Component {
    /// Also the directory name under `runtime/`.
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub url: &'static str,
    /// Exact size of the download.
    pub size: u64,
    /// SHA-256 of the download, in lower-case hex.
    pub sha256: &'static str,
    /// Roughly what it takes on disk once unpacked.
    pub unpacked_size: u64,
    pub archive: Archive,
    pub license: &'static str,
    /// Where the source of this build is published.
    pub source: &'static str,
    /// Files that must exist after unpacking.
    pub key_files: &'static [&'static str],
}

impl Component {
    /// The file name of the download.
    pub fn file_name(&self) -> &'static str {
        self.url.rsplit('/').next().unwrap_or(self.id)
    }
}

pub const PROTON: &str = "proton";
pub const FEXCORE: &str = "fexcore";

/// What Windows support consists of today: enough to run programs, not yet to show them.
pub const COMPONENTS: [Component; 2] = [
    Component {
        id: PROTON,
        name: "Proton (runs Windows programs)",
        version: "11.0-3-arm64ec-8",
        url: "https://downloads.gamenative.app/proton-11.0-3-arm64ec-8.wcp",
        size: 115_956_877,
        sha256: "5348cea99b038010e8bc4246b2867c198e7a93414692880913fc9dd68d201d9d",
        unpacked_size: 866_000_000,
        archive: Archive::TarZstd,
        license: "LGPL-2.1-or-later (Wine and Proton). Includes Proton's Steam bridge, which \
                  is built with Valve's Steamworks SDK headers.",
        source: "https://github.com/GameNative/proton-wine/tree/aa20b309133f1797808d081397f54956fd45fca7",
        key_files: &[
            "bin/wine",
            "bin/wineserver",
            "lib/wine/aarch64-unix/ntdll.so",
            "lib/wine/aarch64-windows/ntdll.dll",
            "lib/wine/i386-windows/ntdll.dll",
            "prefixPack.txz",
        ],
    },
    Component {
        id: FEXCORE,
        name: "FEXCore (runs x86 code on ARM)",
        version: "2611-gn-13",
        url: "https://downloads.gamenative.app/FEXCore-2611-gn-13.wcp",
        size: 1_909_892,
        sha256: "483c3050d28868fc22130e98cf9256e18425c602ed614e27cc24f89feb3d0968",
        unpacked_size: 18_400_000,
        archive: Archive::TarXz,
        license: "MIT (FEX-Emu, with GameNative's patches)",
        source: "https://github.com/GameNative/FEX",
        key_files: &["system32/libarm64ecfex.dll", "system32/libwow64fex.dll"],
    },
];
