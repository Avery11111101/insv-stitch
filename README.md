# `insv-stitch`

以 **Rust** 搭配 Insta360 `MediaSDK` 的自動化全景影片拼接工具，目標取代 Insta360 Studio 的重複匯出流程。

## 介面預覽

| 拼接轉檔 | 時間軸合併 |
| :---: | :---: |
| ![insv-stitch 拼接轉檔介面](docs/images/gui-stitch.jpg) | ![insv-stitch 時間軸合併介面](docs/images/gui-merge.jpg) |
| 自動偵測記憶卡、即時總進度與 FFmpeg 細項進度、硬體資源監控 | 影片與 360° 照片混合排序、GPU 加速、YT 時間軸與 CC 字幕輸出 |

## 核心設計

- **SD 卡直讀免複製**：`DCIM\Camera01` 為純 ASCII 路徑，直接讓 `MediaSDKTest.exe` 唯讀原始 `.insv` / `.insp`。
- **純 ASCII 暫存隔離**：輸出寫入純英文暫存目錄（避免中文路徑問題），完成且確認檔案大小 > 0 後，以同磁碟機 `std::fs::rename` 瞬間搬回中文專案目錄。
- **依原畫質自動對齊輸出（一對一）**：`output_size` 設為 `null` 時，自動以 `ffprobe` 探測每支素材的原始解析度並換算對應的 2:1 全景尺寸（避免 `MediaSDKTest.exe` 預設降為 `1920x960`）；`-bitrate` 預設 `0` 跟隨原片碼率。
- **中繼資料與 YouTube 360° 標籤**：
  - 影片（`.mp4`）：透過 `ExifTool` 保留建立時間與可用相機資訊，並以 Apache 2.0 授權的 `google/spatial-media` 注入 YouTube 360° 球面標籤（僅 Spherical）。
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
- Python 3 + `google/spatial-media`（放置於 `tools/spatial-media/` 或安裝為 `spatialmedia` 套件，詳見 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)）
- Insta360 `MediaSDK`（Windows：`MediaSDKTest.exe`；macOS：`MediaSDKTest`，含 `models/`，須置於純英文路徑）

### HDR / 10-bit / Dolby Vision 說明
- 預設開啟 `enable_10bit: true` 與 `hdr_mode: "auto"`，執行時會自動傳入 `-enable_10bit` 並改用 H.265（僅在來源為 10-bit 時生效；8-bit 來源由 SDK 自動降級）。
- 執行 `doctor` 與 `stitch`（含 `--dry-run`）時，工具會先執行 `MediaSDKTest -help` **自動驗證該指令旗標是否真的可執行**；若本機平台或 SDK 不支援（例如在 Windows 要求 `hdr_mode: "dolby_vision"`），會明確提醒無法執行並自動略過不支援的旗標。
- macOS 使用者可參考 `config.macos.example.json` 複製為 `config.json`。

## 快速開始

### 方式一：直接執行編譯完成版（Release 下載，免裝 Rust）

從 GitHub Releases 下載對應平台的壓縮檔並解壓縮（內含執行檔與範例設定檔），**每個平台同時提供純 CLI 版與 GUI+CLI 完整版**：
- **Windows x64（純 CLI）**：`insv-stitch-cli-windows-x64.zip`（`insv-stitch.exe` + `config.example.json`）
- **Windows x64（GUI 桌面版，內含完整 CLI）**：`insv-stitch-gui-windows-x64.zip`（`insv-stitch.exe` + `config.example.json`）
- **macOS Apple Silicon（純 CLI）**：`insv-stitch-cli-macos-arm64.zip`（`insv-stitch` + `config.macos.example.json`）
- **macOS Apple Silicon（GUI 桌面版，內含完整 CLI）**：`insv-stitch-gui-macos-arm64.zip`（`insv-stitch` + `config.macos.example.json`）

> 提示：下載 **GUI 版** 後，直接雙擊或不帶參數執行即會開啟極簡平面視窗介面（無陰影、無圓角、支援自由縮放）；若在終端機加上子指令（例如 `doctor`、`scan`、`stitch`、`merge`、`clean-tmp`），則可直接以 CLI 模式運作。

#### Windows（PowerShell）

```powershell
# 進入解壓後的資料夾，先複製範例設定檔（或執行 init-config 自動產生）
Copy-Item .\config.example.json .\config.json
# 用編輯器打開 config.json，將 sdk_exe 與 models_dir 改成你本機 MediaSDK 的純英文路徑

# 1. 環境健檢（檢查 MediaSDKTest.exe、models、ffprobe、ExifTool、暫存路徑與指令旗標支援）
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
# 進入解壓後的資料夾，賦予執行權限並複製 macOS 範例設定檔
chmod +x ./insv-stitch
cp ./config.macos.example.json ./config.json
# 編輯 config.json，確認 sdk_exe 與 models_dir 指向本機 MediaSDK 純英文路徑

# 若 macOS Gatekeeper 阻擋未簽章執行檔，可先移除隔離屬性
xattr -d com.apple.quarantine ./insv-stitch

# 1. 環境健檢與後續操作
./insv-stitch doctor
./insv-stitch scan --input "/Volumes/Insta360/DCIM/Camera01"
./insv-stitch stitch --dry-run
./insv-stitch stitch --input "/Volumes/Insta360/DCIM/Camera01"
./insv-stitch clean-tmp
```

> 提醒：編譯完成版仍需本機備妥 Insta360 `MediaSDK`（純英文路徑）、`ffprobe`；如需完整保留相機資訊與補寫 YouTube 360° 標籤，請一併安裝 `ExifTool` 與 Python 3 + `google/spatial-media`。

### 方式二：從原始碼執行（開發者）

> **Windows GNU 連結器提醒**：若專案所在路徑包含中文字元，預設 GNU `ld` 無法寫入 `target/` 輸出檔。建置前請指定純英文 `CARGO_TARGET_DIR`，例如：
>
> ```powershell
> $env:CARGO_TARGET_DIR = "C:\temp\insv-stitch-target"
> cargo run -- doctor
> ```

```powershell
# 1. 產生預設設定檔 config.json（可參考 config.example.json）
cargo run -- init-config

# 2. 環境健檢
cargo run -- doctor

# 3. 掃描 / 預覽 / 轉檔 / 清理
cargo run -- scan --input "E:\DCIM\Camera01"
cargo run -- stitch --dry-run
cargo run -- stitch --input "E:\DCIM\Camera01"
cargo run -- clean-tmp
```

## 模組結構

- `src/main.rs`：程式進入點
- `src/cli.rs`：子指令解析（`init-config`、`doctor`、`scan`、`stitch`、`merge`、`timeline`、`clean-tmp`、`gui`）
- `src/config.rs`：設定檔與 13 項保留 Studio 功能預設（已排除底部 Logo）
- `src/scanner.rs`：素材掃描與 SD 卡 `DCIM\Camera01` 自動偵測
- `src/staging.rs`：RAII `JobTempDir`、孤兒清掃、直讀/`hard_link`、同碟 `rename` 與空間檢查
- `src/sdk.rs`：`MediaSDKTest.exe` CLI 參數組裝與安全執行（含 FlowState / `-disable_flowstate` / Direction Lock 防呆）
- `src/probe.rs`：`ffprobe` 來源解析度、幀率、編碼、色彩空間、QuickTime 相機標籤自動探測（搭配 `src/exif_reader.rs` 讀取照片 EXIF）、2:1 換算與 360° 球面中繼資料檢測
- `src/exif_reader.rs`：零外部依賴純 Rust JPEG EXIF 解析器（自動讀取照片相機型號、快門、光圈、ISO、焦距與拍攝時間）
- `src/metadata.rs`：`ExifTool` 相機 EXIF / `XMP-GPano` 補寫與 YouTube 360° 球面標籤注入（優先 `google/spatial-media`，失敗時自動退回內建純 Rust 注入器）
- `src/spatial_media.rs`：純 Rust 零依賴之 MP4 `GSpherical` UUID box 嚴格檢測與原生 360° 球面標籤注入器（支援 `faststart` `stco`/`co64` 偏移修正與大檔串流）
- `src/timeline.rs`：YouTube 說明欄時間軸（含拍攝相機標頭、拍攝時間範圍、標註時區與跳轉章節）生成與跨平台電腦時區自動偵測／手動時區轉換
- `src/subtitle.rs`：YouTube CC 字幕（`.srt`）生成模組（依各段開始拍攝時間逐秒推算當下即時時間，並顯示相機種類、快門、光圈、ISO、焦距、解析度與幀率）
- `src/merge.rs`：多檔時間軸排序合併、HDR/SDR 一致性檢查（含 HDR 影片＋SDR 照片混剪）、10-bit 智慧保留、照片插播轉段、強制 360° 標籤驗證注入與時間軸輸出
- `src/ffmpeg_rules.rs`：FFmpeg 智慧規則引擎（合併前預檢與替代副檔名自動對接、動態對齊來源 `video_track_timescale` 與無 B-frame、無損重封裝對齊 `RemuxOnly`、視訊無損＋僅音軌統一、無音軌自動補靜音、奇數／超限解析度對齊、多層 GPU→CPU 自動降級重試鏈、Concat 救援與錯誤中文診斷）
- `src/media_verify.rs`：轉換與合併後之封包時間軸健康度驗證器（串流掃描視訊封包 PTS/DTS/Duration，自動攔截異常凍結幀、時間戳跳空、DTS 倒退與影音時長落差）
- `src/merge_encoder.rs`：FFmpeg GPU 編碼器實際可用性探測（VideoToolbox / NVENC / AMF / QSV）、硬體解碼（`-hwaccel`）、安全上限與速度／相容調校參數
- `src/gui/`：可選 `--features gui` 的極簡平面桌面介面（`eframe` / `egui`，無圓角、無陰影、隨視窗縮放），拆分為 `mod.rs`、`views_ops.rs`、`views_advanced.rs`（進階 SDK 設定、11 項調色滑桿與時間軸微調編輯器）、`dialog.rs`（原生資料夾／單檔／多檔瀏覽對話框）、`datetime_picker.rs`（日期與時間互動選取彈窗）、`monitor.rs`（即時 CPU / RAM / GPU 資源監控）、`updater.rs`（GitHub 正式版／預發佈版自動檢查與手動更新入口）與 `tooltips.rs`（全功能懸停說明）
- `src/state.rs`：JSON 任務佇列與斷點續傳紀錄（含暫停待續傳標記 `mark_pending`）
- `src/pipeline.rs`：四層轉檔管線編排（支援即時進度回報、SDK 細項進度與中途暫停／續傳）
- `src/progress_parser.rs`：Insta360 MediaSDK 與 FFmpeg `-stats` 串流（`\r`/`\n`）即時進度解析器（百分比、時間軸、FPS、倍速、輸出大小與碼率）
- `src/process_util.rs`：統一封裝外部子行程呼叫（Windows 套用 `CREATE_NO_WINDOW` 消除閃爍黑框）
- `src/encoding.rs`：UTF-8 / Windows CP950（Big5）安全解碼

## 第三方授權聲明

本專案整合之開源元件與授權條款（包含 `google/spatial-media` 之 Apache License 2.0 聲明）請見 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 版本規劃與待辦清單（Roadmap）

### 已完成版本與功能
- [x] **CLI 版（Windows x64 & macOS Apple Silicon arm64）**：單檔 `.insv` → `.mp4`、`.insp` → `.jpg` 一對一拼接、中繼資料補寫、360° 球面標籤與 HDR/10-bit 旗標驗證。
- [x] **GUI 桌面版（Windows & macOS，可選 `--features gui`）**：極簡平面視窗介面（無陰影、無圓角、隨視窗自由縮放），整合環境健檢、掃描轉檔、時間軸合併與設定；Windows Release 雙擊啟動時自動隱藏終端機視窗，帶 CLI 參數呼叫時仍可附加父層終端機輸出。
- [x] **GUI 原生資料夾／檔案瀏覽與全功能懸停說明**：來源與所有路徑欄位皆提供原生「瀏覽...」按鈕（支援單檔與「選多檔...」），並為拼接演算法（優缺點與適用情境）、MediaSDK 取得與解壓後常見位置（如 `bin/MediaSDKTest.exe`、`bin/models`）、HDR 模式及全部功能核取方塊加上滑鼠懸停說明。
- [x] **GUI 步驟卡片式介面、即時進度條／ETA 與日期時間彈窗**：改採直觀步驟排版並移除 CLI 旗標字樣，底部提供即時進度條、目前步驟、已耗時與預估剩餘時間（ETA），並支援起始／結束時間的日期時間互動選取彈窗與解析度／碼率預設選單。
- [x] **任務中途「⏸ 暫停／續傳」功能**：批次轉檔與時間軸合併皆支援中途暫停，已完成的檔案會保留並紀錄於 `state.json`，下次執行自動跳過已完成項目接續處理。
- [x] **GitHub 版本自動檢查（正式版／預發佈測試版）**：GUI 啟動時自動於背景檢查 GitHub Releases，有新正式版時顯示頂部通知列，並於「更新」選單支援手動檢視／跳轉至預發佈測試版。
- [x] **硬體加速實測探測、MediaSDK 3.2.0 GPU 加速與即時資源監控列**：`src/merge_encoder.rs` 升級為編碼器實際可用性探測並自動搭配 `-hwaccel` 硬體解碼與調校參數；`src/sdk.rs` 解析 MediaSDK GPU 加速旗標並傳入 `-image_processing_accel auto`；GUI 底部內建即時 CPU / RAM / GPU 使用率與 VRAM 監控條。
- [x] **Windows 全域消除子行程閃爍黑框**：透過 `src/process_util.rs` 統一為所有外部工具呼叫（`MediaSDKTest.exe`、`ffmpeg`、`ffprobe`、`where.exe`、`exiftool`、`python`）加上 `CREATE_NO_WINDOW`。
- [x] **多檔時間軸合成單一 YouTube 360° MP4**：新增 `merge` 子指令與 GUI 頁籤，依拍攝時間排序合併並確保 360° 球面標籤完整。
- [x] **HDR / SDR 混剪色彩一致性處理**：自動偵測 HDR 與 SDR 混剪並提示轉換，支援 `--force-sdr` 統一輸出為 SDR（BT.709 / `yuv420p`）。
- [x] **跨規格影片統一轉碼（GPU 優先 / CPU 回退）**：自動偵測 `videotoolbox` / `nvenc` / `amf` / `qsv`，無可用 GPU 時自動回退 `libx265` / `libx264`。
- [x] **照片依時間順序插播至影片（可選）**：支援 `--include-photos` 與 `--photo-duration`，將 360° 照片轉為含靜音立體聲軌的影片片段並依時間穿插合併。
- [x] **GitHub Actions 雙版本跨平台自動發佈**：每次發佈同步產出 4 個壓縮包（Windows / macOS 各別提供「純 CLI 版」與「GUI+CLI 版」）。
- [x] **v0.4.0 進階整合總更新**：一次整合即時串流 MediaSDK／FFmpeg 日誌、除錯日誌（`--debug` / `--log_level` / `--log_file`）、畫質增強與配件補償（`-enable_colorplus` / `-enable_coolingshell` / `-camera_accessory_type`）、硬體加速手動切換（`-disable_cuda` / 軟編解碼 / `image_processing_accel`）、PNG 無損照片與影格序列匯出、11 項進階調色參數（含 GUI 滑桿與歸零）、HDR→SDR `zscale`/`tonemap` 偵測與自動回退，以及 GUI 時間軸排序／剔除／單張照片停留秒數微調。
- [x] **自動化拼接＋時間軸合併與設定未存檔提醒**：新增「拼接完成後自動依序合成單一 360° MP4」選項（先跳轉時間軸合併自動排序確認、0%～70% 為多檔轉檔、70%～100% 為合併與 360° 標籤補寫）；時間軸支援 `.jpg` / `.jpeg` / `.png` 360° 照片；離開設定頁時若尚未儲存會彈窗提醒。
- [x] **輸出完整性防護與 FFmpeg 智慧規則引擎**：強化斷點續傳驗證（僅在實際目標檔存在且非空時略過，避免切換 `.jpg`/`.png` 或刪檔後漏轉）、同名去重命名、照片 PNG 失敗自動降級 JPG 與批次成功／略過／失敗統計；新增 `src/ffmpeg_rules.rs` 與 `src/media_verify.rs` 因應缺檔自動對接替代檔／安全略過、動態對齊來源影片 `time_base`（`video_track_timescale`）與 B-frame 規格、音軌缺失補靜音與僅音軌統一（視訊無損）、純 10-bit 影片免降轉保留、解析度偶數化／上限防呆、單檔與合併後封包時間軸健康度自動驗證（凍結幀／DTS 跳空自動重封裝或重編救援）、多層 GPU→CPU 自動重試鏈與錯誤中文診斷。
- [x] **合併後 360° 標籤嚴格驗證／純 Rust 內建補寫 & YouTube 說明欄時間軸與 CC 字幕**：新增 `src/spatial_media.rs` 直接檢查並注入標準 `GSpherical` UUID box（無需 Python 也能自動打上 360° 標籤）；新增 `src/timeline.rs`、`src/subtitle.rs` 與 `src/exif_reader.rs` 支援合併時自動輸出與排序階段預先生成 YouTube 說明欄時間軸（自動標明拍攝相機、拍攝時間範圍與標註時區）與 YouTube CC 即時時間／相機詳情字幕（`.srt`）。
- [x] **即時細項進度預覽（Insta360 SDK & FFmpeg 輸出解析）**：新增 `src/progress_parser.rs` 以 `\r`/`\n` 即時切分並解析 MediaSDK 百分比與 FFmpeg `-stats`（百分比、時間進度、FPS、倍速、大小、碼率），GUI 顯示總進度條＋當前檔案細項進度條與連續 ETA，且避免進度行洗版處理紀錄。

### 規劃中版本與功能（需實機驗證）
- [ ] **實機畫質與體驗驗證**
  - 完成 `optflow` / `aistitch` / `-enable_stitchfusion` 接縫與畫質對比實測。
  - 於 macOS M 系列實機驗證 `-enable_10bit` 與 Dolby Vision 匯出旗標。
  - 依實測回饋持續微調 GUI 版面與拖曳互動細節。

## 更新日誌

完整版本更新紀錄已獨立維護於 [CHANGELOG.md](CHANGELOG.md)。
