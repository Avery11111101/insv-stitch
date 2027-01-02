# 更新日誌（Changelog）

本專案的版本變更紀錄統一維護於此檔案，專案介紹、安裝方式與版本規劃請見 [README.md](README.md)。

## v0.4.0（開發中）
- **修復照片＋影片混拼畫面凍結（`time_base` 錯位）與轉換／合併全流程時間軸自動驗證與救援（`src/media_verify.rs`、`src/ffmpeg_rules.rs`、`src/merge.rs`、`src/pipeline.rs`、`src/probe.rs`）**：
  - 根因修正：`src/ffmpeg_rules.rs` 先前將照片插播與轉碼段寫死為 `-video_track_timescale 90000`（`1/90000`），而 Insta360 MediaSDK 輸出的 `VID_*.mp4` 為 `1/30000` 且走 `StreamCopy`，導致 `concat -c copy` 混拼時時間戳於每張照片插播處 ×3 倍暴衝（畫面凍結數十秒至近 20 分鐘並伴隨影音不同步）。
  - 動態對齊規則：擴充 `src/probe.rs` 探測來源影片的 `time_base` 分母、`r_frame_rate` 原始分數與 `has_b_frames`；`TargetVideoSpec` 改為優先沿用來源影片之 `video_timescale`（如 `30000`）與精確分數幀率（如 `30000/1001`），來源無 B-frame 時同步對照片與轉碼段加上 `-bf 0`。
  - 禁止異 `timescale` 裸進 `StreamCopy`：`SegmentAction` 新增 `RemuxOnly`，`time_base` 不符時自動執行 `-c copy -video_track_timescale <目標>` 無損重封裝對齊；每個產出的中間分段亦於寫入後即時自檢，不符時自動無損修正。
  - 新增 `src/media_verify.rs`：於單檔拼接（`src/pipeline.rs`）與多檔合併（`src/merge.rs`）完成後，以串流 O(1) 記憶體掃描所有視訊封包的 PTS/DTS/Duration 與影音時長一致性；單檔異常自動嘗試 `+genpts` 無損重封裝修復（失敗則拒絕標記完成），合併檔異常自動觸發 GPU→CPU 重編合併救援並二次驗證，絕不靜默交出卡頓壞檔。
- **YouTube CC 即時時間／相機資訊字幕（`src/subtitle.rs`）與說明欄標頭強化（`src/timeline.rs`、`src/exif_reader.rs`）**：
  - 確認 Insta360 檔名與 `creation_time` 皆代表「開始錄影時間」且無暫停錄影選項，新增 `src/subtitle.rs` 依各段開始拍攝時間逐秒推算當下真實時間，自動輸出可直接上傳 YouTube Studio 的標準 `.srt` CC 字幕（`<輸出檔名>_cc.srt`）。
  - 影片片段每秒跳動顯示當下時間與相機／解析度／幀率／HDR 資訊（若有快門／光圈／ISO 亦自動帶出）；照片插播片段於停留期間顯示 `[照片]` 拍攝時間與完整曝光參數（如 `Insta360 X5 | f/2.0 | 1/100s | ISO 118 | 1.7mm`）。
  - 新增零外部依賴純 Rust JPEG EXIF 解析器（`src/exif_reader.rs`），並擴充 `src/probe.rs` 自動擷取 QuickTime 相機廠牌、型號、韌體與照片光圈／快門／ISO／焦距。
  - 升級 YouTube 說明欄時間軸：上方自動標明「拍攝相機（全數同台相機時統一顯示於標頭含廠牌與韌體；多台混拍時列出全部相機並於章節尾端標註）」、「拍攝時間範圍（最早開始～最晚結束）」與「標註時區」。
  - 整合至合併流程、CLI（`merge --no-cc`、`timeline --cc-output <file.srt>`）與 GUI（新增「輸出 YT CC 字幕」選項與「YT 時間軸／CC 字幕 (.srt)」雙分頁即時預覽、複製與存檔）。
- **進度預覽細項解析（Insta360 MediaSDK & FFmpeg 即時串流，`src/progress_parser.rs`）**：
  - 修正原先 `sdk.rs` 與 `merge.rs` 僅以 `\n` 切分輸出，導致 MediaSDK（`\rprocess = XX%`）與 FFmpeg `-stats`（`\rframe=... time=... speed=...`）進度卡在緩衝區直到轉檔結束才一次輸出的問題，改為以 `\r`/`\n` 即時串流切分並針對 MediaSDK 無尾端換行格式即時 flush。
  - 即時解析 MediaSDK 百分比／階段提示與 FFmpeg `frame`、`fps`、`time`、`size`、`bitrate`、`speed`，依來源或時間軸總時長自動換算單檔細項百分比，並將細項進度平滑併入整體總進度與連續 ETA 估算（純進度列不再洗版文字紀錄區）。
  - GUI 進度預覽區新增第二層細項進度條（顯示如 `Insta360 SDK 64%` 或 `FFmpeg 42%｜00:12 / 00:30｜48.5 fps｜1.62x｜25.0 MB`）。
- **合併後 360° 球面標籤自動補打與純 Rust 內建注入器（`src/spatial_media.rs`）**：
  - 修正 FFmpeg 合併後 `ffprobe` 寬鬆字串比對容易誤判而漏打 360° 標籤的問題，改由 `has_gspherical_uuid_box` 直接檢查 MP4 視訊軌是否真的具備 YouTube 認可的 `GSpherical` UUID box（`ffcc8263-f855-4a93-8814-587a02521fdd`）。
  - 修正 `src/metadata.rs` 呼叫外部 `google/spatial-media` 時相對路徑失效的問題，並內建零 Python 依賴的純 Rust Spatial Media V1 注入器（支援 `faststart` `stco`/`co64` 偏移修正與 >4 GiB 大檔串流寫入）作為自動備援，完成後二次驗證確保 360° 標籤一定存在。
- **YouTube 說明欄時間軸生成與時區轉換（`src/timeline.rs`）**：
  - 合併時可勾選自動輸出 YouTube 說明欄章節時間軸（`<輸出檔名>_timeline.txt`，每段為拍攝時間，短於 1 小時輸出 `MM:SS`、超過 1 小時輸出 `HH:MM:SS`）。
  - 支援在排序清單階段不需等待合併，直接根據原始 MP4（與選用照片）預先生成 YouTube 跳轉時間軸，GUI 提供即時預覽、一鍵複製與存檔 `.txt`，CLI 新增 `insv-stitch timeline` 子指令與 `merge --timezone / --no-timeline`。
  - 時區預設為「自動（偵測電腦目前時區）」，亦可手動選擇常用 UTC 偏移時區精準換算 `creation_time`。
- **批次輸出完整性修復（防漏檔／57 變 56）**：
  - `src/pipeline.rs` 修正 `state.json` 續傳判斷，必須同時驗證目標輸出檔存在且大小 > 0 才略過（避免切換照片格式 `.jpg`↔`.png` 或刪除輸出檔後被誤判略過）；新增不同資料夾同名去重命名（`_2`、`_3`）、SDK 暫存目錄實際產出自動偵測、照片 PNG 失敗自動降級 JPG 重試，以及批次完成後完整統計摘要（總計／新完成／沿用／失敗明細）。
- **FFmpeg 智慧規則引擎（`src/ffmpeg_rules.rs`）**：
  - 合併前自動預檢輸入檔：照片缺檔時自動搜尋同目錄既有替代格式（`.png`↔`.jpg`↔`.jpeg`），真正缺檔或空檔則彙整警告並安全略過，不再因單一缺檔中斷整批合併。
  - 擴充 `src/probe.rs` 探測音軌（有無音軌、編碼、取樣率、聲道）、VFR、SAR、廣色域與色彩範圍；視訊一致但音軌缺失或異規格時改走「視訊無損 `-c:v copy`＋僅音軌統一／補 48kHz 立體聲靜音」，兼顧速度與相容性。
  - 純 10-bit 影片自動保留 `yuv420p10le`（NVENC/QSV/AMF/VideoToolbox 自動對應 `p010le`），不再無謂降轉 8-bit；偵測 HDR 影片與 SDR 照片混剪時自動觸發 BT.709 一致化處理。
  - 強制偶數寬高與編碼器解析度安全上限（如超高解析純照片自動縮放至安全 8K `7680x3840`）、補齊 `setsar=1`、BT.709/TV Range 標記、統一 `-video_track_timescale 90000` 與 `-hide_banner -loglevel warning -stats`。
  - 建立多層容錯重試鏈（GPU 硬解＋硬編 → CPU 解碼＋GPU 編碼 → 精簡相容 GPU 參數／關閉 `zscale` → CPU 軟體編碼保底）與 Concat 救援（`-c copy` → `+genpts` → GPU 重編 → CPU 重編），並依錯誤類型即時分類（不可重試 I/O 錯誤立刻中止）與輸出精簡中文診斷。
- **即時日誌串流**：`src/sdk.rs` 新增 `run_sdk_stitch_streaming`、`src/merge.rs` 新增 `run_ffmpeg_streaming`，轉檔時逐行即時串流 MediaSDK 與 FFmpeg 輸出至 CLI / GUI 處理紀錄。
- **除錯與日誌診斷**：支援 `--debug`、`--log_level`（`verbose | info | warning | error | fatal`）與 `--log_file`，可確認 CUDA / NVENC / NVDEC 是否正常啟用；`doctor` 同步回報各項進階旗標支援狀態。
- **畫質增強與配件補償**：支援 `-enable_colorplus`（ColorPlus 色彩增強）、`-enable_coolingshell`（散熱殼偵測矯正）與 `-camera_accessory_type`（保護鏡／潛水殼代碼）。
- **硬體加速手動切換（容錯用）**：開放 `-disable_cuda`、`-enable_soft_encode`、`-enable_soft_decode` 與 `-image_processing_accel auto|cpu`。
- **輸出格式與影格序列**：`OutputFormat` 新增 `Png`（`-image_type png` 無損照片輸出）；支援 `-image_sequence_dir` 與 `-export_frame_index` 匯出圖片序列。
- **進階調色參數（11 項）**：`src/config.rs` 新增 `ColorGradingParams`（光影 6 項、色彩 4 項、細節 1 項），僅傳遞非 0 值並自動 clamp 至合法範圍。
- **HDR→SDR 精準色彩映射**：`src/merge_encoder.rs` 新增 `detect_tonemap_support` 偵測 FFmpeg `zscale` + `tonemap` 濾鏡，支援時啟用 Hable tonemap，不支援時自動回退 BT.709 轉換。
- **時間軸微調編輯器**：新增 `src/gui/views_advanced.rs`，GUI 時間軸合併支援載入清單、上移／下移調整順序、剔除特定片段與單張照片個別停留秒數覆寫；設定頁同步加入所有進階選項與 11 項調色滑桿。
- `Cargo.toml` 與 CLI 說明版號遞增為 `0.4.0`。
- 新增 7 項單元測試（共 29 passed, 0 failed, 0 warnings）。

## v0.3.0（開發中）
- 修正 Windows 與 macOS 跨平台編譯的 8 則 Rust 警告（`float_literal_f32_fallback`、`dead_code` 與非 Windows 平台 `unused_mut`），保持建置輸出乾淨。
- 新增任務中途「⏸ 暫停／續傳」功能：`src/pipeline.rs` 新增 `run_batch_with_control` / `BatchOutcome`、`src/merge.rs` 新增 `run_timeline_merge_with_control` / `MergeOutcome`、`src/state.rs` 新增 `mark_pending`。暫停時保留已完成檔案並將剩餘未處理項目寫入 `state.json`，下次執行自動跳過已完成項目繼續轉檔。
- 新增 `src/gui/updater.rs`：GUI 啟動時自動於背景檢查 GitHub Releases 最新正式版與預發佈測試版（零外部依賴）；若發現新正式版即顯示通知列與下載連結，並於頂部「🔄 更新」選單支援手動檢視／跳轉至預發佈測試版。
- 新增 `src/process_util.rs` 統一封裝 `command_no_window`，將 `MediaSDKTest.exe`、`ffmpeg`、`ffprobe`、`where.exe`、`exiftool`、`python` 等所有外部子行程在 Windows 下全面補上 `CREATE_NO_WINDOW`，徹底消除使用過程中偶發閃出終端機黑框的問題。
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

## v0.2.0（開發中）
- 新增跨平台 macOS 支援（`config.macos.example.json` 與 macOS 預設路徑）與 `hdr_mode` / `enable_10bit` 設定。
- 新增 `MediaSDKTest -help` 執行前指令能力驗證：於 `doctor`、`stitch --dry-run` 與正式轉檔時自動檢查 `-enable_10bit`、HDR 與 Dolby Vision 旗標是否可執行，不支援時明確提示並安全略過。
- `ffprobe` 探測與驗證新增色彩空間與位元深度摘要（例如 `8-bit SDR (bt709)`、`10-bit HDR (bt2020nc / arib-std-b67)`）。
- 新增 `THIRD_PARTY_NOTICES.md` 記錄 `google/spatial-media` Apache 2.0 授權聲明。
- 修正 `src/sdk.rs`：關閉 FlowState 時明確傳入 `-disable_flowstate`（對齊 MediaSDK 3.2.0）。
- 支援 `output_size: null` 自動依原素材解析度換算 2:1 全景輸出尺寸，並自動依副檔名輸出 `.jpg` / `.mp4`。
- 支援重複指定多個 `--input` 與依檔名時間戳之 `--from` / `--to` 時間段篩選。
- 新增 `src/metadata.rs`：整合 `ExifTool` 保留相機資訊與照片 `XMP-GPano`，以及 `google/spatial-media` 注入 YouTube 360° 球面標籤。

## v0.1.0（雛形）
- 建立模組化 Rust 專案骨架與 `config.example.json`。
- 實作 SD 卡偵測、純 ASCII 暫存隔離、三層清理與同磁碟機 `rename` 回寫機制。
- 實作 `MediaSDKTest.exe` CLI 參數組裝（含 `--dry-run` 預覽）與 `ffprobe` 球面中繼資料檢查。
- 實作 `state.json` 斷點續傳紀錄與 CP950 安全解碼。
