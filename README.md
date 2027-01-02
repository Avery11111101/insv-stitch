# `insv-stitch`

**Languages**: **English** | [繁體中文](README.zh-TW.md)

An automated 360° video stitching tool built with **Rust** and Insta360 `MediaSDK`, designed to replace repetitive manual exports in Insta360 Studio.

> **Multi-language UI (`English` / `繁體中文` / `日本語`)**: Automatically detects your OS language on startup and falls back to **English** if unsupported. You can also switch languages in the GUI **Settings** tab, in `config.json` (`"language": "auto" | "en" | "zh-TW" | "ja"`), or via the `INSV_LANG` environment variable. Language packs live in `locales/`.

## UI Preview

| Stitch & Export | Timeline Merge |
| :---: | :---: |
| ![insv-stitch Stitch UI](docs/images/gui-stitch.jpg) | ![insv-stitch Timeline Merge UI](docs/images/gui-merge.jpg) |
| Auto SD card detection, total & per-file FFmpeg/SDK progress, live resource monitor | Mixed video & 360° photo ordering, GPU acceleration, YouTube timeline & CC subtitle export |

## Core Design

- **Zero-copy SD card direct read**: Reads `.insv` / `.insp` files directly from ASCII paths such as `DCIM\Camera01`.
- **ASCII staging isolation**: Writes temporary outputs into an ASCII-only temp directory (preventing Unicode path issues in MediaSDK), then atomically moves verified outputs back via `std::fs::rename` on the same drive.
- **1:1 source-matched resolution**: When `output_size` is `null`, `ffprobe` probes each source clip and computes its matching 2:1 equirectangular resolution (avoiding MediaSDK's `1920x960` fallback). `-bitrate` defaults to `0` (follow source).
- **Internationalization (i18n)**: Ships with `locales/en.json`, `locales/zh-TW.json`, and `locales/ja.json` (also bundled in every Release archive). Auto-detects OS locale with English fallback; external `locales/*.json` files can be edited to customize translations.
- **Metadata & YouTube 360° spherical tags**:
  - Video (`.mp4`): Preserves timestamps and camera tags via `ExifTool`, and injects YouTube 360° spherical metadata via `google/spatial-media` (Apache 2.0) or the built-in zero-dependency Rust `GSpherical` UUID injector.
  - Photo (`.jpg`): Copies camera model, aperture, shutter speed, ISO, capture time, and GPS from `.insp`, and writes `XMP-GPano` equirectangular tags.
- **Three-layer temp cleanup**:
  1. Immediate per-job cleanup via Rust `Drop` (RAII).
  2. Automatic orphan `job_*` folder cleanup on startup.
  3. Free disk space check before writing temp files.
- **Unicode-safe subprocess output**: Decodes stdout/stderr as UTF-8 first, falling back to Windows CP950 (Big5) when needed.
- **No proprietary SDK included**: Download Insta360 SDK from the [Insta360 SDK application page](https://www.insta360.com/sdk/apply) and extract it to an ASCII path (e.g. `C:/Tools/Insta360MediaSDK/`).
  - If the archive contains multiple zips, extract only **`MediaSDK-*.zip`**.
  - `CameraSDK-*.zip` and `InsMetaDataSDK-*.zip` are not needed for offline stitching. Do not commit SDK files to Git.

## Requirements

- Windows 10 / 11 (discrete GPU recommended) or macOS (Apple Silicon supported via `config.macos.example.json`)
- Rust toolchain (only if building from source)
- `ffprobe` / `ffmpeg` (in `PATH` or configured in `config.json`; auto-detects WinGet installs on Windows)
- `ExifTool` (recommended; auto-detects `PATH` and `%LOCALAPPDATA%\Programs\ExifTool\ExifTool.exe`)
- Python 3 + `google/spatial-media` (optional; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) — falls back to the built-in pure-Rust 360° injector if absent)
- Insta360 `MediaSDK` (`MediaSDKTest.exe` on Windows / `MediaSDKTest` on macOS, plus `models/`, in an ASCII path)

### HDR / 10-bit / Dolby Vision
- Defaults to `enable_10bit: true` and `hdr_mode: "auto"`, automatically passing `-enable_10bit` and H.265 when supported (8-bit sources auto-downgrade in the SDK).
- `doctor` and `stitch` (including `--dry-run`) run `MediaSDKTest -help` to verify flag support before execution and warn/skip unsupported flags (such as Dolby Vision on Windows).
- macOS users can copy `config.macos.example.json` to `config.json`.

## Quick Start

### Option 1: Prebuilt Release Archives (No Rust Required)

Download the archive for your platform from GitHub Releases (each archive includes the binary, `locales/` language files, READMEs, and an example config). Both **CLI-only** and **GUI+CLI** builds are provided:
- **Windows x64 (CLI only)**: `insv-stitch-cli-windows-x64.zip`
- **Windows x64 (GUI + full CLI)**: `insv-stitch-gui-windows-x64.zip`
- **macOS Apple Silicon (CLI only)**: `insv-stitch-cli-macos-arm64.zip`
- **macOS Apple Silicon (GUI + full CLI)**: `insv-stitch-gui-macos-arm64.zip`

> Tip: For the **GUI build**, double-click or run with no arguments to open the minimal flat desktop UI. Passing any subcommand (`doctor`, `scan`, `stitch`, `merge`, `timeline`, `clean-tmp`) runs in CLI mode.

#### Windows (PowerShell)

```powershell
Copy-Item .\config.example.json .\config.json
# Edit config.json so sdk_exe_path and model_root_dir point to your ASCII MediaSDK folder

# 1. Check environment
.\insv-stitch.exe doctor

# 2. Scan SD card or specified folder
.\insv-stitch.exe scan
.\insv-stitch.exe scan --input "E:\DCIM\Camera01"

# 3. Preview stitch commands (dry run)
.\insv-stitch.exe stitch --dry-run

# 4. Run batch stitch (supports multiple --input and --from / --to filters)
.\insv-stitch.exe stitch --input "E:\DCIM\Camera01"
.\insv-stitch.exe stitch --input "C:\path\IMG_001.insp" --input "C:\path\VID_001.insv"
.\insv-stitch.exe stitch --input "E:\DCIM\Camera01" --from "2027-01-01 13:00" --to "2027-01-01 15:00"

# 5. Merge stitched clips & optional 360° photos into one YouTube 360° MP4
.\insv-stitch.exe merge --input "output" --output "output\merged_360.mp4" --dry-run
.\insv-stitch.exe merge --input "output" --output "output\merged_360.mp4" --include-photos --photo-duration 5 --force-sdr

# 6. Clean orphan temp folders
.\insv-stitch.exe clean-tmp
```

#### macOS (Terminal)

```bash
chmod +x ./insv-stitch
cp ./config.macos.example.json ./config.json

# Remove quarantine flag if macOS Gatekeeper blocks the unsigned binary
xattr -d com.apple.quarantine ./insv-stitch

./insv-stitch doctor
./insv-stitch scan --input "/Volumes/Insta360/DCIM/Camera01"
./insv-stitch stitch --dry-run
./insv-stitch stitch --input "/Volumes/Insta360/DCIM/Camera01"
./insv-stitch clean-tmp
```

### Option 2: Build from Source

> **Windows GNU linker note**: If the project path contains non-ASCII characters, set an ASCII `CARGO_TARGET_DIR`:
>
> ```powershell
> $env:CARGO_TARGET_DIR = "C:\temp\insv-stitch-target"
> cargo run -- doctor
> ```

```powershell
cargo run -- init-config
cargo run -- doctor
cargo run -- scan --input "E:\DCIM\Camera01"
cargo run -- stitch --dry-run
cargo run -- stitch --input "E:\DCIM\Camera01"
cargo run -- clean-tmp
```

## Module Overview

- `locales/`: Translation packs (`en.json`, `zh-TW.json`, `ja.json`)
- `src/i18n.rs`: Multi-language loader & OS locale auto-detection (English fallback)
- `src/main.rs`: Application entry point
- `src/cli.rs`: CLI subcommand parser (`init-config`, `doctor`, `scan`, `stitch`, `merge`, `timeline`, `clean-tmp`, `gui`)
- `src/config.rs`: Configuration schema & 13 Studio-equivalent defaults (bottom logo excluded)
- `src/scanner.rs`: Media scanner & SD card `DCIM\Camera01` auto-detection
- `src/staging.rs`: RAII `JobTempDir`, orphan cleanup, direct/`hard_link` staging, atomic `rename`, disk space checks
- `src/sdk.rs`: `MediaSDKTest` CLI builder, capability probe & safe runner
- `src/probe.rs`: `ffprobe` metadata probe (resolution, fps, codec, color space, QuickTime camera tags) & 2:1 calculation
- `src/exif_reader.rs`: Zero-dependency pure-Rust JPEG EXIF reader
- `src/metadata.rs`: `ExifTool` camera EXIF / `XMP-GPano` writer & 360° metadata injector
- `src/spatial_media.rs`: Pure-Rust MP4 `GSpherical` UUID box validator & injector
- `src/timeline.rs`: YouTube description timeline generator & cross-platform timezone conversion
- `src/subtitle.rs`: YouTube CC subtitle (`.srt`) generator
- `src/merge.rs`: Chronological timeline merge, HDR/SDR consistency check, 10-bit preservation & photo clip insertion
- `src/ffmpeg_rules.rs`: Smart FFmpeg rule engine (preflight checks, dynamic `time_base` alignment, `RemuxOnly`, silent audio fill, GPU→CPU retry chain)
- `src/media_verify.rs`: Streaming packet timeline integrity verifier (freeze frame / DTS jump / A-V drift detection)
- `src/merge_encoder.rs`: Live GPU encoder probe (`VideoToolbox` / `NVENC` / `AMF` / `QSV`) & hwaccel tuning
- `src/gui/`: Optional `--features gui` flat desktop UI (`mod.rs`, `views_ops.rs`, `views_advanced.rs`, `dialog.rs`, `datetime_picker.rs`, `monitor.rs`, `updater.rs`, `tooltips.rs`, `workflow.rs`)
- `src/state.rs`: JSON task queue & pause/resume state
- `src/pipeline.rs`: 4-stage batch stitching pipeline
- `src/progress_parser.rs`: Real-time MediaSDK & FFmpeg `-stats` progress parser
- `src/process_util.rs`: Subprocess wrapper (`CREATE_NO_WINDOW` on Windows)
- `src/encoding.rs`: UTF-8 / Windows CP950 safe decoder

## Third-Party Notices

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for open-source licenses and attributions.

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for full release history.
