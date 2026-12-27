# Third-party software

flashpoint-xenon is licensed under the GNU General Public License, version 2 or (at your option) any later version
([LICENSE](LICENSE)). It's built from, and its release includes, the software below, each under its own licence. A release's
`licenses/` folder has the full texts.

Some of the Rust crates below are under the Apache License 2.0 only, which is compatible with GPL version 3 but not
version 2. A `default.xex` that includes them is therefore distributed under the GPL version 3, as the "or any later
version" terms allow. The project's own source stays available under GPL version 2 or later.

## Built into `default.xex`

| Component | What it does here | Licence | Used under |
|---|---|---|---|
| [Ruffle](https://github.com/ruffle-rs/ruffle) | The Flash Player emulator; patched by this project (`patches/ruffle.patch`) | MIT or Apache-2.0 | MIT |
| [gc-arena](https://github.com/kyren/gc-arena) | Ruffle's garbage collector; patched (`patches/gc-arena.patch`) | MIT | MIT |
| Rust crates (about 200, listed in the release's `licenses/rust-crates.txt`) | Ruffle's and the launcher's libraries | Mostly MIT and/or Apache-2.0; some BSD, ISC, Zlib, Unicode-3.0, MPL-2.0 (Symphonia, MP3 decoding) and Apache-2.0 only (ab_glyph, ab_glyph_rasterizer, owned_ttf_parser, codespan-reporting) | Their own terms |
| [NihAV](https://nihav.org) (VP6 parts) | Flash video decoding | MIT (relicensed for Ruffle) | MIT |
| [w2c2](https://github.com/turbolent/w2c2) runtime | Runs the WebAssembly turned into C | MIT | MIT |
| [miniz](https://github.com/richgel999/miniz) 3.0.2 (`host/miniz`) | Unpacking games' zips | MIT | MIT |
| [curl](https://curl.se) ([curl-xenon](https://github.com/xenosworks/curl-xenon)) | Downloads | curl licence (MIT-style) | curl licence |
| [Mbed TLS](https://github.com/Mbed-TLS/mbedtls) ([mbedtls-xenon](https://github.com/xenosworks/mbedtls-xenon)) | HTTPS | Apache-2.0 or GPL-2.0-or-later | GPL-2.0-or-later |
| xsdk (`libxsdk.a`), as [xsdk-edge](https://github.com/miguelzinn0132/xsdk-edge), this project's fork | The console's system library and title packaging, and the swap file | MIT; includes code from libxenon and Xenia under the 3-clause BSD licence | Their own terms |
| vulkan4xenon | Vulkan graphics on the console's GPU | MIT | MIT |
| newlib | The C library | Its own permissive licences (`COPYING.NEWLIB`) | Their own terms |
| libgcc | Compiler runtime | GPL-3.0-or-later with the GCC Runtime Library Exception | The exception |
| [Carlito](https://github.com/googlefonts/carlito) | The launcher's font | SIL Open Font License 1.1 | OFL |
| [Noto Sans](https://github.com/notofonts/latin-greek-cyrillic), subset | Ruffle's default font for games | SIL Open Font License 1.1 | OFL |

## Shipped beside it

| File | What it is | Licence |
|---|---|---|
| `fonts/fallback.ttf` | Droid Sans Fallback, for titles in scripts Carlito lacks, such as Japanese | Apache-2.0 |
| `cacert.pem` | Mozilla's list of trusted certificate authorities, as published by curl | MPL-2.0 |

## Used only to build

Rust, w2c2 and wabt, GCC and binutils (GPL-3.0-or-later), Python, and Vulkan's headers (Apache-2.0 or MIT). Nothing of
these is in a release, apart from the runtime parts listed above.

## Not included

flashpoint-xenon doesn't include any games. It downloads them from [Flashpoint Archive](https://flashpointarchive.org)
when a player picks one; each game belongs to its own authors. This project isn't affiliated with Flashpoint Archive,
Ruffle or Microsoft.
