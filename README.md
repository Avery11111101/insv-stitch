# `insv-stitch`

以 **Rust** 搭配 Insta360 `MediaSDK` 的自動化全景影片拼接工具，目標取代 Insta360 Studio 的重複匯出流程。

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
- `src/cli.rs`：子指令解析（`init-config`、`doctor`、`scan`、`stitch`、`merge`、`clean-tmp`、`gui`）
- `src/config.rs`：設定檔與 13 項保留 Studio 功能預設（已排除底部 Logo）
- `src/scanner.rs`：素材掃描與 SD 卡 `DCIM\Camera01` 自動偵測
- `src/staging.rs`：RAII `JobTempDir`、孤兒清掃、直讀/`hard_link`、同碟 `rename` 與空間檢查
- `src/sdk.rs`：`MediaSDKTest.exe` CLI 參數組裝與安全執行（含 FlowState / `-disable_flowstate` / Direction Lock 防呆）
- `src/probe.rs`：`ffprobe` 來源解析度、幀率、編碼、色彩空間自動探測、2:1 換算與 360° 球面中繼資料檢測
- `src/metadata.rs`：`ExifTool` 相機 EXIF / `XMP-GPano` 補寫與 `google/spatial-media` YouTube 360° 球面標籤注入
- `src/merge.rs`：多檔時間軸排序合併、HDR/SDR 一致性檢查與照片插播轉段
- `src/merge_encoder.rs`：FFmpeg GPU 編碼器實際可用性探測（VideoToolbox / NVENC / AMF / QSV）、硬體解碼（`-hwaccel`）與速度／畫質調校參數
- `src/gui/`：可選 `--features gui` 的極簡平面桌面介面（`eframe` / `egui`，無圓角、無陰影、隨視窗縮放），拆分為 `mod.rs`、`views_ops.rs`、`dialog.rs`（原生資料夾／單檔／多檔瀏覽對話框）、`datetime_picker.rs`（日期與時間互動選取彈窗）、`monitor.rs`（即時 CPU / RAM / GPU 資源監控）與 `tooltips.rs`（全功能懸停說明）
- `src/state.rs`：JSON 任務佇列與斷點續傳紀錄
- `src/pipeline.rs`：四層轉檔管線編排
- `src/encoding.rs`：UTF-8 / Windows CP950（Big5）安全解碼

## 第三方授權聲明

本專案整合之開源元件與授權條款（包含 `google/spatial-media` 之 Apache License 2.0 聲明）請見 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 版本規劃與待辦清單（Roadmap）

### 已完成版本與功能
- [x] **CLI 版（Windows x64 & macOS Apple Silicon arm64）**：單檔 `.insv` → `.mp4`、`.insp` → `.jpg` 一對一拼接、中繼資料補寫、360° 球面標籤與 HDR/10-bit 旗標驗證。
- [x] **GUI 桌面版（Windows & macOS，可選 `--features gui`）**：極簡平面視窗介面（無陰影、無圓角、隨視窗自由縮放），整合環境健檢、掃描轉檔、時間軸合併與設定；Windows Release 雙擊啟動時自動隱藏終端機視窗，帶 CLI 參數呼叫時仍可附加父層終端機輸出。
- [x] **GUI 原生資料夾／檔案瀏覽與全功能懸停說明**：來源與所有路徑欄位皆提供原生「瀏覽...」按鈕，並為拼接演算法（優缺點與適用情境）、MediaSDK 取得與解壓後常見位置（如 `bin/MediaSDKTest.exe`、`bin/models`）、HDR 模式及全部功能核取方塊加上滑鼠懸停說明。
- [x] **多檔時間軸合成單一 YouTube 360° MP4**：新增 `merge` 子指令與 GUI 頁籤，依拍攝時間排序合併並確保 360° 球面標籤完整。
- [x] **HDR / SDR 混剪色彩一致性處理**：自動偵測 HDR 與 SDR 混剪並提示轉換，支援 `--force-sdr` 統一輸出為 SDR（BT.709 / `yuv420p`）。
- [x] **跨規格影片統一轉碼（GPU 優先 / CPU 回退）**：自動偵測 `videotoolbox` / `nvenc` / `amf` / `qsv`，無可用 GPU 時自動回退 `libx265` / `libx264`。
- [x] **照片依時間順序插播至影片（可選）**：支援 `--include-photos` 與 `--photo-duration`，將 360° 照片轉為含靜音立體聲軌的影片片段並依時間穿插合併。
- [x] **GitHub Actions 雙版本跨平台自動發佈**：每次發佈同步產出 4 個壓縮包（Windows / macOS 各別提供「純 CLI 版」與「GUI+CLI 版」）。

### 規劃中版本與功能
- [ ] **v0.3.x：GUI 實機體驗調校**
  - 依實測回饋微調視窗排版與即時轉檔進度顯示（含逐行即時串流 SDK 與 FFmpeg 日誌）。
- [ ] **v0.4.0：畫質與色彩進階校驗**
  - 完成 `optflow` / `aistitch` / `-enable_stitchfusion` 接縫與畫質對比實測。
  - 針對 HDR 轉 SDR 導入更精準的色彩映射（`zscale` / `tonemap` 可選濾鏡偵測與自動回退）。
  - 於 macOS M 系列實機驗證 `-enable_10bit` 與 Dolby Vision 匯出旗標。
- [ ] **v0.5.0：批次排程與時間軸微調**
  - 支援 GUI 拖曳調整時間軸順序、單張照片個別停留秒數與片段剔除。

## 更新日誌

### v0.3.0（開發中）
- `src/sdk.rs` 與 `doctor` 新增 MediaSDK 3.2.0 硬體加速能力解析（`-disable_cuda`、`-enable_soft_encode`、`-enable_soft_decode`、`-image_processing_accel`），執行拼接時明確傳入 `-image_processing_accel auto`（舊版 SDK 自動略過），並為 Windows 執行補上 `CREATE_NO_WINDOW`。
- 新增 `src/merge_encoder.rs`：將 GPU 編碼器偵測升級為「實際初始化探測」（`probe_encoder_usable`），並自動搭配硬體解碼（`-hwaccel cuda` / `videotoolbox` / `qsv` / `d3d11va`）與編碼器速度／畫質調校參數（NVENC `-preset p4`、AMF `-quality speed`、QSV `-preset veryfast`、CPU `-threads 0`）；若硬體解碼在個別素材失敗，自動回退 CPU 解碼搭配 GPU 編碼重試。
- 新增 `src/gui/monitor.rs`：背景零依賴系統資源監控，於 GUI 底部即時顯示 CPU %、RAM 使用量與 GPU 使用率／VRAM（Windows NVIDIA 顯卡透過 `nvidia-smi` 讀取）。
- `src/merge.rs` 轉碼與探測呼叫補上 Windows `CREATE_NO_WINDOW`，避免從 GUI 執行時閃出黑框，並在日誌中明確標註無損拼接（`concat -c copy`）為純磁碟複製不佔用 GPU。
- GUI 改採步驟卡片式直觀排版，移除介面上的 CLI 旗標字樣，並於底部加入即時進度條、目前步驟、已耗時與預估剩餘時間（ETA）。
- `src/pipeline.rs` 與 `src/merge.rs` 新增 `run_batch_with_progress` / `run_timeline_merge_with_progress` 即時日誌與進度回報。
- 新增 `src/gui/datetime_picker.rs`：提供起始／結束時間的日期與時間互動選取彈窗（套用後仍可手動修改）；`src/gui/dialog.rs` 支援同時選取多個素材檔案（`選多檔...`）並可於清單逐筆移除；設定頁解析度與碼率加上 `預設...` 快速選單。
- GUI Windows Release 版預設隱藏啟動時的終端機視窗（`windows_subsystem = "windows"`），並在從終端機帶參數執行 CLI 子指令時自動透過 `AttachConsole` 附加父層終端機。
- 新增 `src/gui/dialog.rs`：零外部依賴的原生資料夾／檔案瀏覽對話框（Windows PowerShell `CREATE_NO_WINDOW`、macOS `osascript`、Linux `zenity`），並於掃描、時間軸合併與設定頁所有路徑欄位加上瀏覽按鈕。
- 新增 `src/gui/tooltips.rs`：為所有欄位、按鈕、四種拼接演算法優缺點、HDR 模式、MediaSDK 申請與解壓常見位置（`bin/MediaSDKTest.exe`、`bin/models`）及全部轉檔功能加入滑鼠懸停說明。
- 新增 `src/merge.rs` 與 `merge` 子指令：支援依拍攝時間合併多段 `.mp4`、HDR/SDR 混剪偵測與 `--force-sdr` 統一轉 SDR、GPU 優先 / CPU 回退轉碼，以及可選照片插播（`--include-photos` / `--photo-duration`）。
- 新增可選 `--features gui` 之 `eframe` / `egui` 極簡平面桌面介面（無陰影、無圓角、隨視窗縮放），內含環境健檢、掃描轉檔、時間軸合併、設定四大頁籤與即時執行日誌，並完整保留 CLI 子指令。
- 更新 `.github/workflows/release.yml`：同步編譯並發佈 Windows x64 與 macOS arm64 的「純 CLI 版」與「GUI+CLI 版」共 4 個壓縮包。
- `src/probe.rs` 新增 `codec_name` 與 `fps` 解析，供時間軸合併精準判斷是否需要重新轉碼。

### v0.2.0（開發中）
- 新增跨平台 macOS 支援（`config.macos.example.json` 與 macOS 預設路徑）與 `hdr_mode` / `enable_10bit` 設定。
- 新增 `MediaSDKTest -help` 執行前指令能力驗證：於 `doctor`、`stitch --dry-run` 與正式轉檔時自動檢查 `-enable_10bit`、HDR 與 Dolby Vision 旗標是否可執行，不支援時明確提示並安全略過。
- `ffprobe` 探測與驗證新增色彩空間與位元深度摘要（例如 `8-bit SDR (bt709)`、`10-bit HDR (bt2020nc / arib-std-b67)`）。
- 新增 `THIRD_PARTY_NOTICES.md` 記錄 `google/spatial-media` Apache 2.0 授權聲明。
- 修正 `src/sdk.rs`：關閉 FlowState 時明確傳入 `-disable_flowstate`（對齊 MediaSDK 3.2.0）。
- 支援 `output_size: null` 自動依原素材解析度換算 2:1 全景輸出尺寸，並自動依副檔名輸出 `.jpg` / `.mp4`。
- 支援重複指定多個 `--input` 與依檔名時間戳之 `--from` / `--to` 時間段篩選。
- 新增 `src/metadata.rs`：整合 `ExifTool` 保留相機資訊與照片 `XMP-GPano`，以及 `google/spatial-media` 注入 YouTube 360° 球面標籤。

### v0.1.0（雛形）
- 建立模組化 Rust 專案骨架與 `config.example.json`。
- 實作 SD 卡偵測、純 ASCII 暫存隔離、三層清理與同磁碟機 `rename` 回寫機制。
- 實作 `MediaSDKTest.exe` CLI 參數組裝（含 `--dry-run` 預覽）與 `ffprobe` 球面中繼資料檢查。
- 實作 `state.json` 斷點續傳紀錄與 CP950 安全解碼。
