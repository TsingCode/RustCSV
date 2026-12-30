<p align="center">
  <img src="assets/logo.png" width="88" alt="RustCSV">
</p>

<h1 align="center">RustCSV</h1>

<p align="center">
  A local viewer and editor for huge CSV files, built with <b>Rust + GPUI</b><br>
  <b>Only ~6 MB · Instant GB-scale file loading · Ultra-low memory usage · 100% local processing</b>
</p>

<p align="center">
  <a href="https://github.com/TsingCode/RustCSV/releases/latest"><img src="https://img.shields.io/github/v/release/TsingCode/RustCSV?color=58dfbe" alt="Release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS-lightgrey" alt="Platform">
  <img src="https://img.shields.io/badge/size-~6%20MB-58dfbe" alt="Size">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/TsingCode/RustCSV" alt="License"></a>
</p>

<p align="center">
  <a href="README.md">简体中文</a> | <b>English</b>
</p>

![RustCSV dark theme](docs/screenshot-dark-en.png)

<details>
<summary>Light theme</summary>

![RustCSV light theme](docs/screenshot-light-en.png)

</details>

## Download

Get the latest version from the [Releases](../../releases/latest) page. No runtime needs to be installed:

| System                               | File                                | How to use                                 |
| ------------------------------------ | ----------------------------------- | ------------------------------------------ |
| Windows 10 / 11                      | `RustCSV-x.y.z-windows-x64.exe`     | Single file, just double-click             |
| macOS 10.15+ (Apple Silicon & Intel) | `RustCSV-x.y.z-macos-universal.dmg` | Open it and drag RustCSV into Applications |

The app isn't code-signed with a paid certificate, so the system blocks it the first time. You only need to allow it once:

- **Windows**: when "Windows protected your PC" appears, click "More info" → "Run anyway".
- **macOS**: when it says Apple cannot check it for malicious software, click "Done", open "System Settings → Privacy & Security", scroll to the bottom and click "Open Anyway" next to RustCSV, then enter your password. Or run `xattr -dr com.apple.quarantine /Applications/RustCSV.app` in Terminal.

The interface follows your system language (Chinese or English). Switch any time with the "EN / 中文" button in the title bar.

## Compared with common tools

Measured on the same computer with the same files (not estimates). RustCSV opens a 5 GB file in about 1.6–2 seconds using under 400 MB of memory; Excel only loads the first ~1.05 million rows, and VS Code refuses to display the file or crashes when it runs out of memory.

| Test file                                                                                     | RustCSV            | Microsoft Excel                                                                                                   | VS Code                                                                                        |
| --------------------------------------------------------------------------------------------- | ------------------ | ----------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| 1M rows / 117 MB                                                                              | **1.3 s · 178 MB** | 20.5 s · 459 MB                                                                                                   | 10.2 s · 1.5 GB                                                                                |
| 8.7M rows / 1 GB                                                                              | **0.9 s · 225 MB** | 25.2 s · 478 MB; "This data set is too large for the Excel grid", only the first 1,048,576 rows (~12%) are loaded | 19.2 s · 3.1 GB; shown as plain text with highlighting and folding turned off                  |
| 43.5M rows / 5 GB                                                                             | **2.0 s · 384 MB** | 24.2 s · 491 MB; same warning, only the first 1,048,576 rows (~2.4%) are loaded                                   | Refuses to display by default; when forced, **crashes out of memory** after 37 s (peak 4.7 GB) |
| [Public sample](#download-the-sample-file): 500K rows / 5 GB, JSON cells up to 45K characters | **1.6 s · 188 MB** | **300 s · 16 GB**, window "Not Responding" for ~56 s; still reports the data was not fully loaded                 | Refuses to display by default                                                                  |

- Values are "open time · peak memory". Open time = from launching the app until the data is shown and the CPU is idle again. Peak memory = private bytes (the "Commit size" in Task Manager), summed over the whole process tree for multi-process apps.
- Excel is limited to 1,048,576 rows per sheet and 32,767 characters per cell; anything beyond is not shown. All Excel results were measured on a machine with 80 GB of RAM. On the last file Excel peaked at 16 GB — more than a typical 16 GB computer has available, which is why it often just freezes there.
- For the public sample, "1.6 s" is the file loading time shown in RustCSV's status bar ("Opened in 1612 ms"); measured from launching the app as defined above, it is about 2.0 s.
- RustCSV's numbers are the **peak during loading** (temporary memory for the multi-threaded index) and include the UI itself. Data is read from disk on demand, so memory does not grow linearly with file size. Once loading finishes, Task Manager's Processes tab shows about **50 MB** (measured with the public sample).

<details>
<summary>Test environment and how to reproduce</summary>

- Hardware: Intel Core i7-13700 (24 threads), 80 GB RAM, NVMe SSD; Windows 11 Pro
- Software: RustCSV 0.1.0, Microsoft 365 Excel 16.0.20625, VS Code 1.102.1 (fresh profile, extensions disabled)
- Before each run the file is read once into the OS cache to rule out disk differences; CPU and memory are sampled every 200 ms; Excel's dialogs are confirmed automatically by the script and timing continues
- Test data (an orders table with Chinese text, quotes and commas): `python scripts/gen_bench_csv.py` generates 1M-row, 1 GB and 5 GB files
- Measurement: `python scripts/bench_compare.py <rustcsv|excel|vscode|vscode-force> <csv path> [timeout seconds]`; results go to `target/bench/results.jsonl` and final window / dialog screenshots to `target/bench/shots/`

</details>

### Download the sample file

To compare for yourself, download the sample used in the last row above (entirely fictional data: order logs of a made-up online store):

- Download: [rustcsv_sample_5GB.zip](https://github.com/TsingCode/RustCSV/releases/download/sample-data/rustcsv_sample_5GB.zip) (650 MB, 5 GB unzipped)
- Contents: 500K rows × 7 columns — timestamps like `2026-01-01 00:00:00`, 16–20 digit IDs, short Chinese titles, long JSON text (median ~4K characters, up to ~45K; about 2% are pretty-printed multi-line cells), `true` / `false`, 32-char hex and 40–48 char trace IDs
- Or generate it locally, byte-for-byte identical: `python scripts/gen_sample_csv.py` (~2 minutes); `--rows 100000` makes a ~1 GB version
- SHA-256: zip `0aa6e1196aa6062debc8b982ce0ced441b1558926bab7d99b25a419202b36a59`; csv `9b313d69590082249523b6b5bdd49cc16c406f36dd213c207da46e5e592e1127`

## Features

**Fast, with a tiny memory footprint**

- **Huge files open instantly**: memory mapping plus a multi-threaded row index — first screen in ~0.3 s and a 5 GB file fully loaded in ~1.6 s; virtual scrolling stays smooth with tens of millions of rows.
- **Memory barely grows with file size**: cells are not loaded into memory, only a 4-byte position per row; after opening a 5 GB file, Task Manager shows only about 50 MB.
- **Search / filter / sort the whole table**: parallel scanning on all cores, results in ~0.5–1.2 s on a 5 GB file; numbers sort by value (natural sort).

**Works like a spreadsheet**

- **Multi-select with stats**: drag, Shift+click, whole rows / columns / select all; the status bar shows count, sum, average, min and max live.
- **Copy & paste that just works**: copied ranges paste straight into Excel, Google Sheets, WPS and others as a table; you can also copy with headers or as a Markdown table.
- **Context menu**: copy, paste, clear, filter by the current value, sort by column, select row / column, hide column.
- **Insert, delete and reorder rows / columns**: click a row number to select the row; drag a row number up / down or a column header left / right to reorder; right-click a row number to insert N rows above / below, delete or hide rows; the column header menu inserts N columns left / right or deletes the column. Everything is undoable and you're prompted to save.
- **About dialog**: "Help → About RustCSV" has buttons for the GitHub repository and Download Latest, opened in your default browser.
- **Friendly with long text**: multi-line cells show an "N lines" badge; the resizable preview panel shows the full content, and in Edit mode you edit right there.

**Safe editing**

- **Edit-mode switch**: read-only by default; undo / redo, with paste and clear each counting as one step.
- **Saving never mangles the file**: only edited rows are rewritten; the original encoding (UTF-8 / GB18030), line endings and blank lines are preserved. You're warned before closing a file with unsaved changes.
- **Save As / Export filtered rows**: keep the original untouched by saving your changes to a new file (`Ctrl+Shift+S`); once a search or filter is active, an "Export Filtered" button appears in the toolbar and writes the rows and columns you see to a new CSV.

**Details**

- **Chinese / English UI, dark / light themes**: the first launch follows your system language and appearance; switch from the title bar and your choice is remembered.
- **Tabs**: open many files at once; the tab bar scrolls, `Ctrl+Tab` / `Ctrl+1…9` to switch.
- **Auto-detects** encoding and delimiter (comma / tab / semicolon / pipe); zoom, compact rows.
- **Ways to open**: the Open File button, drop onto the window or the app icon, command-line arguments; `--demo` opens built-in sample data.

## Keyboard shortcuts

| Action                                                | Shortcut                                                                  |
| ----------------------------------------------------- | ------------------------------------------------------------------------- |
| Open / Save / Search                                  | `Ctrl+O` / `Ctrl+S` / `Ctrl+F`                                            |
| Save As                                               | `Ctrl+Shift+S`                                                            |
| Edit mode                                             | `Ctrl+E`                                                                  |
| Undo / Redo                                           | `Ctrl+Z` / `Ctrl+Shift+Z` (or `Ctrl+Y`)                                   |
| Multi-select                                          | Drag, `Shift`+click, `Shift`+arrows; click a row number to select the row |
| Reorder rows / columns                                | Drag a row number up / down, or a column header left / right              |
| Select all / Copy / Copy with headers / Paste / Clear | `Ctrl+A` / `Ctrl+C` / `Ctrl+Shift+C` / `Ctrl+V` / `Delete`                |
| Move selection / Edit selected cell                   | Arrow keys / `Enter`                                                      |
| Preview panel: new line / apply / revert              | `Enter` / `Ctrl+Enter` / `Esc`                                            |
| Switch tabs                                           | `Ctrl+Tab` / `Ctrl+Shift+Tab`, `Ctrl+1…9`                                 |
| Context menu                                          | Right-click a cell; right-click a row number to insert / delete / hide rows; click a column header to insert / delete columns |
| Close popup / deselect                                | `Esc`                                                                     |

On macOS, `Ctrl` becomes `⌘`.

## Building from source

Requires stable Rust (the MSVC toolchain on Windows):

```bash
cargo build --release
./target/release/RustCSV.exe [file1.csv file2.csv ...]
```

- `--demo` opens built-in sample data; `RUSTCSV_LIGHT=1` starts with the light theme; `RUSTCSV_LANG=en` / `zh` sets the UI language
- Tests: `cargo test --workspace`

**macOS**: macOS builds can only be made on a Mac (they need Apple's Metal shader compiler and linker). Pushing a `v*` tag makes GitHub Actions (`.github/workflows/release.yml`) build the Windows and macOS versions and publish them to Releases. Or on a Mac:

```bash
xcode-select --install                                           # command line tools
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust
bash scripts/bundle_macos.sh                                     # → target/macos/RustCSV.app, .dmg, .zip
```

<details>
<summary>Benchmarks and UI regression scripts</summary>

- Large-file benchmark: `RUSTCSV_BENCH=<read-only big file> RUSTCSV_BENCH_SAVE=<writable copy> cargo test --release -p rustcsv-core bench_big -- --ignored --nocapture`
- Startup time: `python scripts/bench_startup.py target/release/RustCSV.exe`; memory sampling: `python scripts/bench_memory.py <exe> <csv>`
- Comparison with other apps: `python scripts/gen_bench_csv.py` to create test data, then `python scripts/bench_compare.py <rustcsv|excel|vscode> <csv>`
- UI regression (Windows): `scripts/verify_ui.py`, `verify_select.py`, `verify_scroll.py`, `verify_close.py`, `verify_rows.py` (row / column edits, drag reorder, Save As, export; needs `pip install pywinauto`); screenshots go to `target/uishots/`

</details>

## Project structure

| Path                               | Purpose                                                                                                                                                                                           |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/main.rs`                      | Entry point (no console window in release builds)                                                                                                                                                 |
| `src/app.rs`                       | Main view: title bar with window buttons, tab bar, toolbar, virtual table, scrollbars, resizable / editable preview panel, status bar, menus and dialogs                                          |
| `src/document.rs`                  | Per-tab state: view order, row cache, filter / sort, hidden columns, column widths, undo / redo, switching to the new mapping after save                                                          |
| `src/input.rs`                     | Text input (IME, selection, clipboard); `multiline()` mode with soft wrap and scrolling                                                                                                           |
| `src/settings.rs`                  | User settings (UI language, dark / light theme), defaulting to the system; stored in `RustCSV/settings.ini` under the OS app-config directory                                                     |
| `src/theme.rs` / `src/icons.rs`    | Dark / light palettes and layout constants; embedded Lucide icons and logo                                                                                                                        |
| `core/src/lib.rs` (`rustcsv-core`) | Data layer: mmap + chunked row index, zero-copy field parsing, edit overlay, parallel search / filter / sort, byte-preserving save, encoding / delimiter detection, i18n, sample data, unit tests |
| `assets/`                          | Logo source and icons (`icon.ico` embedded via `build.rs`, `icon.icns` and `macos/Info.plist` for the app bundle)                                                                                 |
| `scripts/bundle_macos.sh`          | Build and package `.app` / `.dmg` / `.zip` on a Mac                                                                                                                                               |
| `.github/workflows/release.yml`    | Builds Windows + macOS and publishes a Release when a `v*` tag is pushed                                                                                                                          |

## Known limitations

- Don't truncate or rewrite a file with another program while RustCSV has it open (a general limitation of memory mapping). RustCSV's own save writes a temporary file and then replaces the original, so it isn't affected.
- Sorting builds a key (up to 256 characters) for each row involved, so memory and time grow with the row count when sorting hundreds of millions of rows.
- The row-number column widens automatically for huge row counts; a single record can't exceed 4 GB. On Windows, saving relies on replacing a file that is still mapped (Windows 10 and later).
- The first row insert / delete / move builds a row-order table (4 bytes per row, about 100 MB for 25 million rows); undo history stores only the operations. Saving after structural changes rewrites the whole file in the new order, so it's slower than saving cell edits on big files, and structural undo history is cleared after saving.
- Rows can't be reordered by dragging while the table is sorted by a column (the sort decides the order); clear the sort first. Dragging works with a search, filter or hidden rows active — the row is placed relative to its visible neighbours.

## License & credits

Released under the [MIT License](LICENSE).

- UI framework: [GPUI](https://github.com/zed-industries/zed) (the GPU UI framework of the Zed editor, Apache-2.0), via the `gpui-unofficial` crates
- Icons: [Lucide](https://lucide.dev) (ISC License)
- CSV parsing tests: [csv](https://github.com/BurntSushi/rust-csv) (MIT / Unlicense)