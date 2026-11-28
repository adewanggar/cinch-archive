<p align="center">
  <img src="docs/screenshots/banner.jpg" alt="Cinch Archive Manager Banner" width="100%" />
</p>

<h1 align="center">Cinch</h1>

<p align="center">
  <strong>Tie it tight. Make it a cinch.</strong><br/>
  A fast, clean-room Windows archive manager, CLI suite, SFX builder, and Windows 11 Explorer shell extension written in Rust.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Language-Rust%202024-DEA584?style=flat-square&logo=rust" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D6?style=flat-square&logo=windows" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/License-MIT-2EA44F?style=flat-square" alt="MIT License" />
</p>

---

## Overview

**Cinch** (*to tie tightly; and slang for something effortless to do*) is a native Windows desktop and command-line archive manager built from scratch in Rust. Its architecture and WinRAR-ergonomic workflow were informed by a static [REA](https://github.com/morluto/rea) structural analysis of WinRAR 7.13.0 ([`docs/REA_WINRAR_REPORT.md`](docs/REA_WINRAR_REPORT.md)), re-imagined with modern Rust safety, `GF(2^8)` Reed-Solomon self-healing archives, real-time streaming progress dialogs, and native Windows 11 Explorer shell integration.

## Screenshots

### Daylight Precision — File & Archive Browser
Clean high-contrast light interface with custom `.cinch` shield icons, folder tree sidebar, filter bar, compression profiles, and keyboard-first WinRAR ergonomics.

![Cinch Daylight Precision Interface](docs/screenshots/main-daylight.png)

### Obsidian Forge (Dark) — Inspecting a Self-Healing `.cinch` Vault
Full dark mode synchronized with the Windows DWM titlebar, displaying inline compression ratios, CRC32 checksums, `RS RECOVERY` badges, and the archive comment pane.

![Cinch Obsidian Forge Dark Theme](docs/screenshots/main-obsidian.png)

### Live Extraction & Compression Progress Window
Triggering quick extract or pack actions from File Explorer or the GUI launches a compact, real-time progress dialog reporting active file, file counts, throughput (MB/s), elapsed time, ETA, and **Pause / Resume / Cancel** controls.

<p align="center">
  <img src="docs/screenshots/progress-extract.png" alt="Cinch Live Extraction Progress Window" width="580" />
</p>

---

## Key Features

- **Multi-Format Archive Engine**
  - **Create & Extract**: `.zip` (Store / Deflate / BZip2 / LZMA / XZ + AES-256), `.cinch` (ZIP + inline Reed-Solomon recovery shards), `.7z` (solid LZMA2 + AES-256 + optional header encryption), `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst`, `.exe` (Windows SFX).
  - **Extract & Inspect**: `.gz`, `.bz2`, `.xz`, `.zst`, `.cab`, `.iso`, plus native `RAR4` / `RAR5` header inspection (with optional host `UnRAR.exe` streaming extraction).
- **Self-Healing `.cinch` Recovery & ZIP Repair**
  - Embed 3–50% `GF(2^8)` **Reed-Solomon** parity shards inside `.cinch` archives (`-rr10`) to perform bit-exact reconstruction after disk corruption or partial truncation.
  - Built-in **Structural ZIP Header Carver & Central Directory Rebuilder** to recover damaged `.zip` files even without a recovery record.
  - Archive locking (`-k`) to guard release archives against accidental edits.
- **Standalone Windows Self-Extracting Archives (SFX)**
  - Wrap any ZIP archive with `cinch-sfx.exe` and a `CNCHSFX1` configuration trailer to produce a zero-dependency double-clickable Windows `.exe` extractor, or strip an SFX back into a standard `.zip`.
- **Real-Time Progress & Controls**
  - 64 KiB streaming progress reporting across GUI modals and a standalone Explorer task window (`cinch.exe --extract-to-folder`, `--extract-here`, `--quick-zip`, `--quick-cinch`) with Pause, Resume, Cancel, MB/s speed, and ETA.
- **Native Windows 10 & 11 Explorer Right-Click Integration**
  - **Cascaded HKCU menu** (`Cinch >`) installed with zero Administrator elevation via Win32 Registry APIs (`winreg`), plus `.cinch` file-type icon association.
  - **Windows 11 Modern Context Menu** powered by a native x64 COM shell extension DLL (`cinch_ext.dll`) implementing `IExplorerCommand` + `IEnumExplorerCommand` packaged with a Sparse MSIX manifest (`shell-pkg/AppxManifest.xml`).
- **Power-User Toolbox**
  - Built-in multi-encoding viewer (UTF-8, UTF-16LE, Windows-1252, DOS/OEM, Hex Dump, and Image preview).
  - Deep file search across folders and nested archives by glob, plain text, or raw hex bytes.
  - Batch archive format converter, multi-volume split & reassembly, HTML / TXT / CSV inventory reports, and multi-threaded compression benchmark.
  - Three built-in themes: **Daylight Precision**, **Obsidian Forge (Dark)**, and **Classic Heritage**.

---

## Workspace Architecture

| Crate / Binary | Responsibility |
|---|---|
| [`crates/cinch-core`](crates/cinch-core) | Pure-Rust archive engine, 64 KiB streaming progress & cancellation (`progress.rs`), `GF(2^8)` Reed-Solomon recovery & ZIP carver (`recovery.rs`), SFX builder/stripper (`sfx.rs`), viewer/search/convert/report/benchmark (`tools.rs`), JSON settings/profiles (`settings.rs`), and HKCU Explorer registry integration (`explorer_shell.rs`). |
| [`crates/cinch-app`](crates/cinch-app) (`cinch.exe`) | Native Windows GUI (`tao` + `wry` WebView2 + `rfd` native dialogs + Windows DWM dark titlebar sync) with 14 dialogs, 3 themes, and standalone Explorer progress window. |
| [`crates/cinch-app`](crates/cinch-app) (`cinch-cli.exe`) | Dedicated Windows console-subsystem CLI for synchronous terminal workflows and scripts (mirrors the `WinRAR.exe` / `Rar.exe` subsystem split). |
| [`crates/cinch-sfx`](crates/cinch-sfx) (`cinch-sfx.exe`) | Standalone Windows PE self-extracting archive stub appended ahead of a ZIP payload + `CNCHSFX1` trailer. |
| [`crates/cinch-shell-ext`](crates/cinch-shell-ext) (`cinch_ext.dll`) | Native x64 Windows 11 COM shell extension (`IExplorerCommand` + `IEnumExplorerCommand` + `IClassFactory`) providing the top-level `Cinch >` cascading menu. |

---

## Building from Source

### Prerequisites
- Windows 10 or Windows 11 (x64) with Microsoft Edge WebView2 Runtime (preinstalled on Windows 11)
- [Rust toolchain](https://rustup.rs/) (Edition 2024 / MSVC target)

### Compile & Test

```powershell
# Clone the repository
git clone https://github.com/adewanggar/cinch-archive.git
cd cinch-archive

# Build all release binaries (cinch.exe, cinch-cli.exe, cinch-sfx.exe, cinch_ext.dll)
cargo build --release --workspace

# Run the full integration test suite (AES-256 ZIP, Reed-Solomon repair, ZIP carver, 7Z/TAR, multi-volume)
cargo test --workspace
```

---

## Usage

### Desktop GUI

```powershell
# Launch Cinch file & archive manager
.\target\release\cinch.exe

# Open a specific archive or folder directly
.\target\release\cinch.exe .\release-v1.0.cinch
```

### Command-Line Interface (`cinch-cli.exe`)

```powershell
# Display all commands and switches
.\target\release\cinch-cli.exe --help

# Create a self-healing .cinch archive with 10% Reed-Solomon recovery and verify it
.\target\release\cinch-cli.exe a backup.cinch .\docs -m5 -rr10 -t

# Create an AES-256 encrypted ZIP archive
.\target\release\cinch-cli.exe a secrets.zip .\vault -m5 -pMyStrongPass -t

# Create a solid 7Z archive with encrypted file headers
.\target\release\cinch-cli.exe a bundle.7z .\src -fmt=7z -m5 -pMyStrongPass -he

# Split an archive into 10 MB multi-volume parts
.\target\release\cinch-cli.exe a release.zip .\dist -v10m

# Extract preserving folder hierarchy (use `e` for flat extraction)
.\target\release\cinch-cli.exe x backup.cinch .\extracted

# Inspect archive metadata, SHA-256, and BLAKE2b digests
.\target\release\cinch-cli.exe i backup.cinch

# Repair a corrupted .cinch (Reed-Solomon) or damaged .zip (structural carver)
.\target\release\cinch-cli.exe r damaged.cinch .\repaired

# Convert a ZIP archive into a standalone Windows SFX .exe (use `s-` to strip SFX back to ZIP)
.\target\release\cinch-cli.exe s release.zip installer.exe

# Convert between archive formats
.\target\release\cinch-cli.exe cv legacy.zip -fmt=7z .\converted

# Deep search inside folders and nested archives by glob, text, or hex bytes
.\target\release\cinch-cli.exe find .\archives *.rs -text=reed_solomon

# Generate an HTML, TXT, or CSV archive inventory report
.\target\release\cinch-cli.exe report backup.cinch -fmt=html -oinventory.html

# Run the multi-threaded compression benchmark
.\target\release\cinch-cli.exe bench
```

---

## Windows Explorer Context Menu Integration

Cinch includes one-command scripts to wire the cascading **`Cinch >`** menu (Extract files…, Extract Here, Extract to `<folder>\`, Add to archive…, Quick ZIP, Quick Cinch, Test archive, Open with Cinch) into File Explorer:

```powershell
# Register HKCU classic menu (no admin needed) + Windows 11 Modern Context Menu (Sparse MSIX)
powershell -ExecutionPolicy Bypass -File .\scripts\register-win11-menu.ps1

# Remove all context menu entries cleanly
powershell -ExecutionPolicy Bypass -File .\scripts\unregister-win11-menu.ps1
```

> **Windows 11 Top-Level Menu Note:** The classic cascaded `Cinch >` menu (under *Show more options*) and `.cinch` file icon work immediately without elevation. To display `Cinch >` directly on the **top-level Windows 11 right-click menu** with an unsigned local build, enable **Settings → System → For developers → Developer Mode** and re-run `scripts\register-win11-menu.ps1`.

### Customizing Icons & Assets

If you want to replace the application icons or splash banner with your own transparent PNG artwork:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\apply-logo.ps1 `
  -AppPng .\my-app-icon.png `
  -DocPng .\my-archive-icon.png `
  -BannerPng .\my-banner.png
```

---

## Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+O` | Open archive |
| `Alt+A` | Add files to archive |
| `Alt+E` | Extract to specified folder |
| `Alt+W` | Extract without confirmation |
| `Alt+T` | Test archived files |
| `Alt+V` | View file (Text / Hex / Image) |
| `Alt+I` | Show archive information & hashes |
| `Alt+R` | Repair damaged archive |
| `Alt+P` | Add Reed-Solomon recovery record |
| `Alt+L` | Lock archive |
| `Alt+Q` | Convert archives |
| `Alt+X` | Convert archive to SFX `.exe` |
| `Alt+G` | Generate inventory report |
| `Alt+B` | Multi-threaded benchmark |
| `F3` | Find files across folders & archives |
| `Ctrl+H` | Toggle flat folder view inside archive |
| `Ctrl+T` | Toggle folder tree sidebar |
| `Ctrl+S` | Open Settings |

---

## Reverse-Engineering Notes & Clean-Room Attribution

Cinch was engineered as a clean-room implementation. No proprietary code, binaries, or proprietary compression algorithms from WinRAR are included. The architectural parity analysis and REA evidence artifact are documented in [`docs/REA_WINRAR_REPORT.md`](docs/REA_WINRAR_REPORT.md) and [`docs/rea-evidence-bundle.json`](docs/rea-evidence-bundle.json).

## License

Released under the [MIT License](LICENSE).
