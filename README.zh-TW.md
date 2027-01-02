# `insv-stitch`

**Languages**: [English](README.md) | **繁體中文**

以 **Rust** 搭配 Insta360 `MediaSDK` 的自動化全景影片拼接工具，目標取代 Insta360 Studio 的重複匯出流程。

> 支援多國語言介面（**English** / **繁體中文** / **日本語**）：預設自動偵測作業系統語言，不支援的語系自動回退為英文；亦可於 GUI「設定」頁、`config.json`（`"language": "auto" | "en" | "zh-TW" | "ja"`）或環境變數 `INSV_LANG` 手動切換。語言檔位於 `locales/` 資料夾。

## 介面預覽

| 拼接轉檔 | 時間軸合併 |
| :---: | :---: |
| ![insv-stitch 拼接轉檔介面](docs/images/gui-stitch.jpg) | ![insv-stitch 時間軸合併介面](docs/images/gui-merge.jpg) |
| 自動偵測記憶卡、即時總進度與 FFmpeg 細項進度、硬體資源監控 | 影片與 360° 照片混合排序、GPU 加速、YT 時間軸與 CC 字幕輸出 |

## 核心設計

- **SD 卡直讀免複製**：`DCIM\Camera01` 為純 ASCII 路徑，直接讓 `MediaSDKTest.exe` 唯讀原始 `.insv` / `.insp`。
- **純 ASCII 暫存隔離**：輸出寫入純英文暫存目錄（避免中文路徑問題），完成且確認檔案大小 > 0 後，以同磁碟機 `std::fs::rename` 瞬間搬回中文專案目錄。
- **依原畫質自動對齊輸出（一對一）**：`output_size` 設為 `null` 時，自動以 `ffprobe` 探測每支素材的原始解析度並換算對應的 2:1 全景尺寸（避免 `MediaSDKTest.exe` 預設降為 `1920x960`）；`-bitrate` 預設 `0` 跟隨原片碼率。
- **多國語言（i18n）支援**：內建並隨 Release 打包 `locales/en.json`、`locales/zh-TW.json`、`locales/ja.json`。啟動時自動偵測電腦系統語言（不支援時回退英文），也支援直接編輯外部 `locales/*.json` 自訂翻譯。
- **中繼資料與 YouTube 360° 標籤**：
  - 影片（`.mp4`）：透過 `ExifTool` 保留建立時間與可用相機資訊，並優先以 Apache 2.0 授權的 `google/spatial-media`（或內建純 Rust 注入器）寫入 YouTube 360° 球面標籤。
  - 照片（`.jpg`）：透過 `ExifTool` 複製原始 `.insp` 的相機型號、光圈、快門、ISO、建立時間與 GPS，並寫入 `XMP-GPano` 等距柱狀全景標籤。
- **三層暫存清理**：
  1. 單檔結束或失敗時透過 Rust `Drop`（RAII）立即刪除該筆 `job_*` 暫存目錄。
  2. 每次啟動時自動清除上次異常中斷遺留的孤兒 `job_*` 資料夾。
  3. 寫入暫存前檢查目標磁碟剩餘空間，避免 8K 大檔塞滿 SSD。
- **中文字元容錯**：子程序輸出（stdout / stderr）採 UTF-8 優先、失敗自動回退 Windows CP950（Big5）解碼。
- **不包含專有 SDK**：請自行至 [Insta360 SDK 申請頁](https://www.insta360.com/sdk/apply) 下載並解壓至純英文路徑（如 `C:/Tools/Insta360MediaSDK/`）。
  - 若下載的壓縮包內含多個 zip，只需解壓 **`MediaSDK-*.zip`**（如 `MediaSDK-3.2.0-...-win64_*.zip`）。
  - `CameraSDK-*.zip` 與 `InsMetaDataSDK-*.zip` 離線轉檔不需要，可略過；請勿將任何 SDK 檔案提交至 Git。

## 環境需求

- Windows 10 / 11（建議搭配獨立顯示卡）或 macOS（Apple Silicon M 系列可搭配 `config.macos.example.json`）
- Rust 工具鏈（Windows：`stable-x86_64-pc-windows-gnu`；macOS：`stable-aarch64-apple-darwin`）
- `ffprobe` / `ffmpeg`（已加入系統 `PATH` 或於 `config.json` 指定；Windows 支援自動探測 WinGet 安裝目錄）
- `ExifTool`（建議安裝；支援自動探測 `PATH` 與 `%LOCALAPPDATA%\Programs\ExifTool\ExifTool.exe`）
- Python 3 + `google/spatial-media`（選填，詳見 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)；若未安裝將自動使用內建純 Rust 360° 注入器）
- Insta360 `MediaSDK`（Windows：`MediaSDKTest.exe`；macOS：`MediaSDKTest`，含 `models/`，須置於純英文路徑）

### HDR / 10-bit / Dolby Vision 說明
- 預設開啟 `enable_10bit: true` 與 `hdr_mode: "auto"`，執行時會自動傳入 `-enable_10bit` 並改用 H.265（僅在來源為 10-bit 時生效；8-bit 來源由 SDK 自動降級）。
- 執行 `doctor` 與 `stitch`（含 `--dry-run`）時，工具會先執行 `MediaSDKTest -help` **自動驗證該指令旗標是否真的可執行**；若本機平台或 SDK 不支援（例如在 Windows 要求 `hdr_mode: "dolby_vision"`），會明確提醒無法執行並自動略過不支援的旗標。
- macOS 使用者可參考 `config.macos.example.json` 複製為 `config.json`。

## 快速開始

### 方式一：直接執行編譯完成版（Release 下載，免裝 Rust）

從 GitHub Releases 下載對應平台的壓縮檔並解壓縮（內含執行檔、`locales/` 語言檔、說明文件與範例設定檔），**每個平台同時提供純 CLI 版與 GUI+CLI 完整版**：
- **Windows x64（純 CLI）**：`insv-stitch-cli-windows-x64.zip`
- **Windows x64（GUI 桌面版，內含完整 CLI）**：`insv-stitch-gui-windows-x64.zip`
- **macOS Apple Silicon（純 CLI）**：`insv-stitch-cli-macos-arm64.zip`
- **macOS Apple Silicon（GUI 桌面版，內含完整 CLI）**：`insv-stitch-gui-macos-arm64.zip`

> 提示：下載 **GUI 版** 後，直接雙擊或不帶參數執行即會開啟極簡平面視窗介面（無陰影、無圓角、支援自由縮放）；若在終端機加上子指令（例如 `doctor`、`scan`、`stitch`、`merge`、`clean-tmp`），則可直接以 CLI 模式運作。

#### Windows（PowerShell）

```powershell
# 進入解壓後的資料夾，先複製範例設定檔（或執行 init-config 自動產生）
Copy-Item .\config.example.json .\config.json
# 用編輯器打開 config.json，將 sdk_exe 與 models_dir 改成你本機 MediaSDK 的純英文路徑

# 1. 環境健檢
.\insv-stitch.exe doctor

# 2. 掃描記憶卡或指定資料夾
.\insv-stitch.exe scan
.\insv-stitch.exe scan --input "E:\DCIM\Camera01"

# 3. 預覽轉檔命令（不實際執行 MediaSDK）
.\insv-stitch.exe stitch --dry-run

# 4. 正式執行轉檔（支援多檔 --input 與時間段篩選 --from / --to）
.\insv-stitch.exe stitch --input "E:\DCIM\Camera01"
.\insv-stitch.exe stitch --input "C:\path\IMG_001.insp" --input "C:\path\VID_001.insv"
.\insv-stitch.exe stitch --input "E:\DCIM\Camera01" --from "2027-01-01 13:00" --to "2027-01-01 15:00"

# 5. 多檔時間軸合成單一 YouTube 360° MP4（支援照片插播、HDR/SDR 統一轉 SDR、GPU 優先 / CPU 回退）
.\insv-stitch.exe merge --input "output" --output "output\merged_360.mp4" --dry-run
.\insv-stitch.exe merge --input "output" --output "output\merged_360.mp4" --include-photos --photo-duration 5 --force-sdr

# 6. 手動清理孤兒暫存資料夾
.\insv-stitch.exe clean-tmp
```

#### macOS（Terminal）

```bash
chmod +x ./insv-stitch
cp ./config.macos.example.json ./config.json

# 若 macOS Gatekeeper 阻擋未簽章執行檔，可先移除隔離屬性
xattr -d com.apple.quarantine ./insv-stitch

./insv-stitch doctor
./insv-stitch scan --input "/Volumes/Insta360/DCIM/Camera01"
./insv-stitch stitch --dry-run
./insv-stitch stitch --input "/Volumes/Insta360/DCIM/Camera01"
./insv-stitch clean-tmp
```

### 方式二：從原始碼執行（開發者）

> **Windows GNU 連結器提醒**：若專案所在路徑包含中文字元，預設 GNU `ld` 無法寫入 `target/` 輸出檔。建置前請指定純英文 `CARGO_TARGET_DIR`，例如：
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

## 模組結構

- `locales/`：多國語言檔（`en.json`、`zh-TW.json`、`ja.json`）
- `src/i18n.rs`：多國語言載入器與系統語言自動偵測（不支援時回退英文）
- `src/main.rs`：程式進入點
- `src/cli.rs`：子指令解析（`init-config`、`doctor`、`scan`、`stitch`、`merge`、`timeline`、`clean-tmp`、`gui`）
- `src/config.rs`：設定檔與 13 項保留 Studio 功能預設（已排除底部 Logo）
- `src/scanner.rs`：素材掃描與 SD 卡 `DCIM\Camera01` 自動偵測
- `src/staging.rs`：RAII `JobTempDir`、孤兒清掃、直讀/`hard_link`、同碟 `rename` 與空間檢查
- `src/sdk.rs`：`MediaSDKTest.exe` CLI 參數組裝與安全執行
- `src/probe.rs`：`ffprobe` 來源解析度、幀率、編碼、色彩空間、QuickTime 相機標籤探測與 2:1 換算
- `src/exif_reader.rs`：零外部依賴純 Rust JPEG EXIF 解析器
- `src/metadata.rs`：`ExifTool` 相機 EXIF / `XMP-GPano` 補寫與 YouTube 360° 球面標籤注入
- `src/spatial_media.rs`：純 Rust 零依賴 MP4 `GSpherical` UUID box 嚴格檢測與注入器
- `src/timeline.rs`：YouTube 說明欄時間軸生成與跨平台時區換算
- `src/subtitle.rs`：YouTube CC 字幕（`.srt`）生成模組
- `src/merge.rs`：多檔時間軸排序合併、HDR/SDR 一致性檢查、10-bit 智慧保留、照片插播與時間軸輸出
- `src/ffmpeg_rules.rs`：FFmpeg 智慧規則引擎（預檢、動態 `time_base` 對齊、`RemuxOnly`、音軌補靜音、多層降級重試）
- `src/media_verify.rs`：轉換與合併後之封包時間軸健康度驗證器
- `src/merge_encoder.rs`：FFmpeg GPU 編碼器實際可用性探測與硬體解碼調校參數
- `src/gui/`：可選 `--features gui` 的極簡平面桌面介面（`mod.rs`、`views_ops.rs`、`views_advanced.rs`、`dialog.rs`、`datetime_picker.rs`、`monitor.rs`、`updater.rs`、`tooltips.rs`、`workflow.rs`）
- `src/state.rs`：JSON 任務佇列與斷點續傳紀錄
- `src/pipeline.rs`：四層轉檔管線編排
- `src/progress_parser.rs`：MediaSDK 與 FFmpeg `-stats` 即時細項進度解析器
- `src/process_util.rs`：統一封裝外部子行程呼叫（Windows 套用 `CREATE_NO_WINDOW`）
- `src/encoding.rs`：UTF-8 / Windows CP950（Big5）安全解碼

## 第三方授權聲明

本專案整合之開源元件與授權條款請見 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 更新日誌

完整版本更新紀錄請見 [CHANGELOG.md](CHANGELOG.md)。
