[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![release](https://img.shields.io/github/v/tag/Remade-With-Rust/freehold-vector)](https://github.com/Remade-With-Rust/freehold-vector/tags)
[![pure Rust](https://img.shields.io/badge/pure-Rust-b7410e.svg)](#release-status)
[![remade with rust](https://img.shields.io/badge/remade--with--rust-portfolio-orange.svg)](https://github.com/remade-with-rust)

### In The Wild
> [MATA Network](https://mata.network) ships Freehold Vector as part of its default creative toolkit, providing sovereign resources in a distributed cloud.

Freehold tools run locally and keep files on the user's machine: no account and no upload. Freehold Vector runs as a desktop app, and an agent can drive it over its CLI and its MCP server.

MATA builds Freehold into its tooling. **Download:** Windows and Apple silicon Mac builds, with SHA-256 checksums, are on [mata.network/freehold/#vector](https://mata.network/freehold/#vector) and on this repo's [Releases](https://github.com/Remade-With-Rust/freehold-vector/releases) page.

# Freehold Vector

## Logos, icons and illustration.

Freehold Vector is a vector illustration tool for logos, icons and artwork. It is written in pure Rust. It saves `.free-vector`, reads and writes SVG, EPS, AI and PDF, and also writes PNG, GIF, CSS and glTF/USDZ.

## On Remade With Rust crates

Round -2 moved Vector's JPEG, Group 3 TIFF and JPEG 2000 decoders to house crates, with Vector's own code at the old and new commits in one program. **Two moves keep the old decoder as a fallback; the table says why.**

| component | replaced | gated on | result | trade-off |
|---|---|---|---|---|
| `rusty_jpeg` 0.4.14 | rusty_jpeg 0.4.7 | 2,504 JPEGs, including 110 copied out of 7 real PDFs | 0 lost, 0 panics, every intact file identical; 51 gained (32 arithmetic-coded); encoder PSNR mean +0.007 dB | damaged JPEGs keep 0.4.7's three outcomes (rusty_jpeg, zune-jpeg, refuse); 12-bit and wide lossless stay refused; worst encode -0.21 dB |
| `rusty_tiff` 0.1.9 (Group 3 TIFF) | hayro-ccitt | 29 libtiff Group 3 TIFFs re-coded 60 ways (1,740), each cut and bit-flipped 3 ways | intact 1,769/1,769 identical; 251 damaged faxes gained; 0 lost | **hayro-ccitt kept as the fallback** for damaged data rusty_tiff refuses: without it, 791 damaged faxes would not open. EPS `CCITTFaxDecode` stays on hayro-ccitt (rusty_tiff doesn't report the bytes it read) |
| `rusty_jpx` 0.1.1 | hayro-jpeg2000 | 24 OpenJPEG test files and hayro's 208 test streams, each cut and bit-flipped 5 ways | 0 lost; 18 gained; 12 streams that crashed hayro now decode; 9/7 photos within 2 levels | **hayro-jpeg2000 kept as the fallback** for 28 damaged files rusty_jpx refuses. Pixel differences of 8-10 levels on sYCC 4:2:0 and 13 on layered lossy streams are not yet checked against OpenJPEG |

Left out: SVG import and SVG Filters stay on usvg/resvg 0.48 (`rusty_svgtree` 0.2.0 has no image-href hook or nested parse yet). HEIC stays on heic-rs; moving it is a separate swap.

## Release status

- **Alpha:** expect rough edges and keep copies of important files. Release builds are not code-signed yet, so Windows SmartScreen and macOS Gatekeeper warn on first launch.
- **Permissive licence:** MIT OR Apache-2.0.
- **Pure Rust:** the app, its CLI and every house crate in the table are written in Rust.
- **Signed releases:** every release is a signed `freehold-vector-*` tag. This one is `freehold-vector-v0.23.0-2`.
- **Built and tested:** `build-freehold -Test` on the tag's commit: 16,853 passed, 0 failed, 17 ignored. Rust 1.95 and wasm32 checks pass.
- **Binary scan:** `scan-binary` found no third-party brand names or links in either program.
- **Supply chain:** `cargo audit` on this release: 0 vulnerabilities (one warning: chrono RUSTSEC-2026-0543, unmaintained). `cargo deny` licences and sources: ok; **its advisory check fails on that chrono advisory**, published after round -1. The other Freehold tools ignore it (no flaw, no maintained successor); Vector's ignore is not added yet.
- **Gated before it moved:** before each crate move, the old build and the new one ran side by side on the same files. Anything the new crate lost is in the table above, with the fallback that was kept or the reason none was.

## Drive it from an agent

Every Freehold CLI has the same shape:

```sh
freehold-vector-cli commands [FILTER]            # every command, its id and its parameters
freehold-vector-cli describe <command-id>        # one command's full parameter schema
freehold-vector-cli run --in logo.free-vector --cmd '<command-id>={...}'
freehold-vector-cli script steps.jsonl --in logo.free-vector --save logo.free-vector
freehold-vector-cli mcp                          # MCP server on stdio, headless
```

Commands are the API: the menu items are thin wrappers over the same command ids. Read `commands` first rather than guessing ids. A headless session's work is lost when the process exits unless you save.

**MCP.** `freehold-vector-cli mcp` serves Vector's commands on stdio, headless by default. The server is named `freehold-vector` and its resources are `freehold-vector://`. The app's `--control` channel needs a token (earlier builds had none), written to `%USERPROFILE%\.freehold-vector\control-<port>.token`. Check `freehold-vector-cli mcp --help` for the bridge to a running app and any file-access roots.

## Build from a tag

Build from the latest `freehold-*` tag. Its `Cargo.toml` takes the craft-libs crates from folders beside it (the `[patch."https://github.com/storytold/craft-libs"]` section, and `[patch.crates-io]` for vendored crates): `../craft-libs-1b34eba` (tag `freehold-craft-libs-1b34eba-1`) and `../craft-libs-9be9a63` (tag `freehold-craft-libs-9be9a63-1`). Each is a tag of [freehold-craft-libs](https://github.com/Remade-With-Rust/freehold-craft-libs); check them out beside the tool before you build.

```sh
git clone https://github.com/Remade-With-Rust/freehold-vector
git -C freehold-vector checkout freehold-vector-v0.23.0-2
git clone https://github.com/Remade-With-Rust/freehold-craft-libs craft-libs-1b34eba
git -C craft-libs-1b34eba checkout freehold-craft-libs-1b34eba-1
git clone https://github.com/Remade-With-Rust/freehold-craft-libs craft-libs-9be9a63
git -C craft-libs-9be9a63 checkout freehold-craft-libs-9be9a63-1
cd freehold-vector
cargo build --release --locked
```

Official releases also set the optional `CRAFT_FONTS_DIR` build input to a craft-fonts checkout; NOTICE lists the fonts that embeds. LICENSE-MIT, LICENSE-APACHE and NOTICE are on the tag.

## The Remade With Rust ecosystem

<!-- ORG BOILERPLATE — keep identical across repos -->

**Remade With Rust** is an initiative by **[Mata Network](https://www.mata.network/)**
to rebuild essential C and C++ tools in Rust — for the memory safety, the
predictable performance, and the freedom of a permissive license. Each project
keeps the wire protocols and file formats people already use, in Rust code
you can depend on.

We build the core in the open, test it against real files, and open-source it
so the community can extend it. No copyleft. No surprises. Just the tools we rely on, made faster and
safer.

| Project | What it is |
|---|---|
| 🎬 **[remade_ffmpeg_rs](https://github.com/Remade-With-Rust/remade_ffmpeg_rs)** | **Our FFmpeg alternative.** Drop-in `ffmpeg` and `ffprobe` binaries — demux → decode → filter → encode → mux, rebuilt as composable Rust crates with **zero GPL/LGPL**. Apache-2.0. `rusty_h264` is its H.264 codec. |
| 🧠 **[FFAI](https://github.com/Remade-With-Rust/FFAI)** | **Our sister project: media *for* AI.** "The AI media toolkit, remade with rust." Embedded ASR + TTS (**Mercury**), OCR (**Carmenta**) and vision-language captioning (**Argus**) behind an ffmpeg-style, swap-by-name architecture — no Python, no CUDA. MIT OR Apache-2.0. |
| 🌐 **[Mata Network](https://www.mata.network/)** | **The home page.** *"Stop sacrificing your privacy for convenience."* Sovereign, self-hostable privacy infrastructure — wallet & identity, password manager, contact manager, and a browser extension that stops information leaking as you browse. Remade With Rust is its open-source arm. |

→ All projects: **[github.com/Remade-With-Rust](https://github.com/Remade-With-Rust)**

<!-- /ORG BOILERPLATE -->

## License

MIT OR Apache-2.0, at your option ([LICENSE-MIT](https://github.com/Remade-With-Rust/freehold-vector/blob/freehold-vector-v0.23.0-2/LICENSE-MIT), [LICENSE-APACHE](https://github.com/Remade-With-Rust/freehold-vector/blob/freehold-vector-v0.23.0-2/LICENSE-APACHE)).

Copyright notices for all code in this app, including code it builds on, are kept unchanged in the licence files and [NOTICE](https://github.com/Remade-With-Rust/freehold-vector/blob/freehold-vector-v0.23.0-2/NOTICE) on every release tag. Other projects' names and logos were removed from this build.

Third-party material bundled with the program is listed in [NOTICE](NOTICE), with the per-item list in ASSETS.md. The licence files are on the tag.

## About Mata Network

Freehold Vector is part of the [remade-with-rust](https://github.com/remade-with-rust)
portfolio from [Mata Network](https://www.mata.network/): the default creative
toolkit for MATA's sovereign, distributed cloud.
