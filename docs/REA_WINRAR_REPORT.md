# REA Reverse-Engineering Analysis: WinRAR 7.13.0 → Cinch Architecture Specification

## 1. Target Scope & Shipped-Artifact Provenance

All observations below originate from static inspection of the installed **WinRAR 7.13.0 (x86_64)** suite at `C:\Program Files\WinRAR\` using REA (`rea-agents@6.7.0`, MCP server). Target content was treated strictly as untrusted data.

| Artifact | Format / Arch | Size (Bytes) | SHA-256 | REA Evidence ID | Coverage |
|---|---|---|---|---|---|
| `WinRAR.exe` | PE32+ / x86_64 | 3,412,176 | `9ce73bf30a1b85bb85dc02b0177ec362b39587e48b968b411a9ae5cc0557a7c6` | `ev_2f78442210889a082b6d6e0e3b2643b2d51c9b416a8e2907be96cdca5d0cb9d8` | Complete PE resource tree (729 entries, 359 resources) |
| `Rar.exe` | PE32+ / x86_64 | 835,792 | observed in bundle | `ev_27216c26e63eb09d06ef423290db66756fa0b175658b58a112274b779f70c4e8` | Complete PE resource tree (111 entries, 54 resources, 410 CLI strings) |
| `RarExt.dll` | PE32+ / x86_64 | 667,856 | observed in bundle | `ev_09f8997d305dc534040a0be12b432eed226b3ecff861887f170a56d283f795d3` | Complete PE resource tree (36 shell context-menu strings) |
| `7zxa.dll` | PE32+ / x86_64 | 228,048 | `3c7ea2144b1738b30e3c2e1ba952684eb43c704a5ae82a4dd492d607a42c517c` | `ev_26da13a52f056d89f00ba054219499338d36fd7305cce9dfe44f86bb38c75e1e` | Complete PE resource tree (6 resources) |
| `RarExtPackage.msix` | MSIX (ZIP) | 24,444 | `897cba67a9dff1f3ae692ce07fe578c0f2a73e61c76d969f1d19e76ecac7b102` | `ev_4c84b169d021c384160cad1d75102977d3897af9ef7156b623ec9f27a7b30376` (`agm_2e1d6990c500eb9c52e0b44cda4e557dd1733c9701ca71ba1c71e37e9386adb2`) | Complete artifact graph (10 nodes, 10 occurrences, 9 edges, 0 integrity contradictions) |
| `UnRAR.exe`, `Default.SFX`, `Zip.SFX` | PE32+ / x86_64 | 561,872 / 482,304 / 494,080 | observed in bundle | REA PE resource inspection | Complete PE resource trees |

### Limitations & Residual Unknowns
- **Deep native decompilation unavailable on host**: `ghidra`, `ida`, and `kuna` providers are not configured (`GHIDRA_INSTALL_DIR`, `REA_IDA_MCP_CONFIG`, `REA_KUNA_COMMAND` unset) and `hopper` is unsupported on `win32`. Consequently, `.text` machine code internals (proprietary RAR5 compression tables, internal Win32 `WndProc` handlers, and runtime IPC) were **not** decompiled or executed.
- **No target execution**: All analysis was strictly static; runtime behavior, registry writes, and shell registration side-effects remain unobserved.

---

## 2. Observed Architecture of WinRAR 7.13.0

### 2.1 Multi-Binary Decomposition (Observed)
1. **`WinRAR.exe`** — Native Win32 GUI application (`.text` ~2.04 MB, `.rsrc` ~841 KB; imports `USER32`, `GDI32`, `COMCTL32`, `COMDLG32`, `SHELL32`, `SHLWAPI`, `UxTheme`, `gdiplus`, `dwmapi`, `POWRPROF`). Handles dual-mode browsing (disk filesystem + virtual archive interior), 83 modal/tabbed dialogs, built-in text viewer, theming, and power management actions after completion.
2. **`Rar.exe` & `UnRAR.exe`** — Dedicated console CLI binaries (`<command> -<switch> <archive> <files...>`), supporting commands `a`, `d`, `e`, `f`, `k`, `l[t[a],b]`, `m[f]`, `p`, `r`, `s[name|-]`, `t`, `u`, `x` and switches (`-df`, `-dr`, `-sfx`, `-t`, `-u`, `-f`, `-k`, `-cl`, `-cu`).
3. **`7zxa.dll`** — Separate lightweight native DLL for 7z decompression.
4. **`Default.SFX` / `Zip.SFX` / `WinCon.SFX` (and 32-bit siblings)** — Standalone PE stubs prepended to archive payloads to create Windows self-extracting executables (up to the 4 GB Win32 PE limit, per string ID 1470).
5. **`RarExt.dll` + `RarExtPackage.msix`** — Classic COM Explorer shell extension paired with a signed Windows 11 sparse-package MSIX (`AppxManifest.xml`, `AppxSignature.p7x`, unplated targetsize 32/48/64 PNG logos) supplying context menu actions (`Extract files...`, `Extract Here`, `Extract to <folder\>`, `Extract each archive to separate folder`, `Add to archive...`, `Add to <archive>`, `Open with WinRAR`, `Test archive`, `Convert archive...`).

### 2.2 Observed UI Surface (`MAIN_MENU`, `VIEW_MENU`, 6 Accelerator Tables, 83 Dialogs)
- **Top Menubar (`MAIN_MENU`)**:
  - **File**: Open archive (`Ctrl+O`), Save archive copy as, Change drive (`Ctrl+D`), Set default password (`Ctrl+P`), Copy/Paste files (`Ctrl+C`/`Ctrl+V`), Copy full names, Select all (`Ctrl+A`), Select/Deselect/Invert group (`Numpad +`/`-`/`*`), Exit.
  - **Commands**: Add (`Alt+A`), Extract to folder (`Alt+E`), Test (`Alt+T`), View (`Alt+V`), Delete (`Del`), Rename (`F2`), Print (`Ctrl+I`), Extract without confirmation (`Alt+W`), Add comment (`Alt+M`), Protect from damage (`Alt+P`), Lock archive (`Alt+L`).
  - **Tools**: Wizard, Scan for viruses (`Alt+D`), Convert archives (`Alt+Q`), Repair archive (`Alt+R`), Convert to SFX (`Alt+X`), Find files (`F3`), Show information (`Alt+I`), Generate report (`Alt+G`), Benchmark (`Alt+B`).
  - **Favorites**: Add to favorites (`Ctrl+F`), Organize favorites.
  - **Options**: Settings (`Ctrl+S`), Import/Export settings, Clear history, Flat folders view (`Ctrl+H`), List/Details view, Folder tree (`Ctrl+T`), Themes, Name encoding (`Ctrl+E`), View/Clear log (`Ctrl+L`).
  - **Help**: Help topics, About.
- **Customizable Dual-Context Toolbar (`TOOLBARBUTTONS`, String IDs 200–222)**:
  - `Add`, `Extract To`, `Test`, `View`, `Delete`, `Find`, `Wizard`, `Info`, `Repair`, `Comment`, `Protect`, `Lock`, `SFX`, `Convert`, `Benchmark`, `Report`, `Extract`, `Print`, `Exit`.
- **File List Columns (`FILELISTCOLUMNS`, String IDs 110–122)**:
  - `Name`, `Size`, `Packed`, `Type`, `Modified`, `Created`, `Accessed`, `Attributes`, `Checksum` (`CRC32` / `BLAKE2`), `Path` (flat view).
- **Compression & Extraction Parameters (`GETARC*`, `GETEXTRPATH*`)**:
  - 6 Compression Levels: `Store`, `Fastest`, `Fast`, `Normal`, `Good`, `Best`.
  - Update Modes: `Add and replace`, `Add and update`, `Freshen existing only`, `Ask before overwrite`, `Skip existing`, `Synchronize archive contents`.
  - Archiving Options: Delete/Recycle/Wipe after archiving, Create SFX, Solid archive, Recovery record (%), Test after archiving, Lock archive, Split to volumes, Password + Encrypt file names, Archive comment, BLAKE2 checksums, Compression profiles.
  - Extraction Options: Destination path, Update/Overwrite mode (Ask / Overwrite / Skip / Rename automatically), Keep broken files, Display files in Explorer, Path modes (Relative / Full / Flat).
- **Supported Archive Formats (`CONFIGINTEGRATION`)**:
  - Read/Extract: `RAR`, `ZIP`, `7Z`, `TAR`, `GZ`, `BZ2`, `XZ`, `ZST`, `CAB`, `ISO`, `JAR`, `ZIPX`, `001`, plus legacy formats (`ARJ`, `LZ`, `LZH`, `UUE`, `Z`).
  - Write (WinRAR observed string 509): `RAR`, `ZIP` (Cinch expands native write support cleanly to `ZIP`, `7Z`, `TAR.ZST`, `TAR.GZ`, `TAR.BZ2`, `TAR.XZ`, `TAR`, and `SFX`).
- **Built-in Viewer (`VIEW_MENU`)**:
  - Encoding switcher (`Windows text`, `DOS text`, `UTF-16LE`, `UTF-8`), Word Wrap (`Ctrl+S`), Find / Find Next (`Ctrl+F` / `F3`), Copy / Select All, Exit (`Esc`).

---

## 3. Clean-Room Design Choices for **Cinch**

**Cinch** (*"to tie tightly; something effortless to do"*) is an original, clean-room Rust desktop & CLI archive suite inspired by WinRAR's proven ergonomic architecture while modernizing format support, cryptographic safety, and UI precision:

1. **Multi-Binary Rust Workspace** (mirroring WinRAR's clean architectural split):
   - `cinch-core` — Pure-Rust archive engine supporting **ZIP** (Store, Deflate, BZip2, LZMA, Zstd, AES-256 encryption, ZipCrypto), **7Z** (LZMA2 + solid + AES-256 via `sevenz-rust2`), **TAR / TAR.GZ / TAR.BZ2 / TAR.XZ / TAR.ZST**, single-stream **GZ / BZ2 / XZ / ZST**, **CAB** & **ISO** inspection/extraction, native **RAR4 / RAR5** header/metadata parser (with optional system `UnRAR.exe` stream fallback if installed), **Multi-volume split/join** (`.001`/`.part1.zip`), **Reed-Solomon Recovery Record** (`.cinch.rev` / trailing recovery block for real damage protection & byte-level repair!), **ZIP Central-Directory Structural Repair**, **Archive Lock**, **BLAKE2b + CRC32 checksums**, **Multi-threaded Benchmark**, **Deep Archive Search (name + text + hex)**, **HTML/TXT/CSV Report Generator**, and **Windows SFX builder**.
   - `cinch` — Native Windows desktop GUI (`tao` + `wry` WebView2 + `rfd` native file dialogs + Windows DWM titlebar integration) implementing the full WinRAR-ergonomic workspace (Menubar, Customizable Toolbar, Address/Breadcrumb + Drive Switcher, Resizable Disk/Archive Folder Tree, High-Density Sortable File Table, Flat Folders View, Archive Comment Drawer, Built-in Multi-Encoding + Hex + Image Viewer, All Core Dialogs, Wizard, Profiles, Favorites, Password Vault, Settings, Activity Log, Light/Dark/Classic themes, Full Keyboard Shortcuts) PLUS direct CLI dispatch when invoked with subcommands!
   - `cinch-sfx` — Lightweight standalone native Windows PE SFX stub embedded directly inside `cinch`. Appending any ZIP archive + Cinch SFX config block produces a genuine standalone double-clickable Windows `.exe` self-extracting archive!
2. **Design Distinctions (Not Observed in WinRAR; Original to Cinch)**:
   - Native creation of `.7z`, `.tar.zst`, `.tar.gz`, `.tar.xz`, `.tar.bz2`, and `.zip` (with Zstd/LZMA/AES-256) in addition to standard ZIP.
   - Real Reed-Solomon erasure-coding recovery blocks appended cleanly in a ZIP-safe trailer (so protected ZIPs remain 100% standard ZIP-compatible while being mathematically repairable against sector corruption!).
   - Modern tactile "Cinch Strap" visual identity with instant theme switching (Crisp Daylight, Obsidian Forge, and Classic Heritage) and zero nagware.
