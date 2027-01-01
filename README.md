# `insv-stitch`

以 **Rust** 搭配 Insta360 `MediaSDK` 的自動化全景影片拼接工具，目標取代 Insta360 Studio 的重複匯出流程。

## 核心設計

- **SD 卡直讀免複製**：`DCIM\Camera01` 為純 ASCII 路徑，直接讓 `MediaSDKTest.exe` 唯讀原始 `.insv` / `.insp`。
- **純 ASCII 暫存隔離**：輸出寫入純英文暫存目錄（避免中文路徑問題），完成且確認檔案大小 > 0 後，以同磁碟機 `std::fs::rename` 瞬間搬回中文專案目錄。
- **三層暫存清理**：
  1. 單檔結束或失敗時透過 Rust `Drop`（RAII）立即刪除該筆 `job_*` 暫存目錄。
  2. 每次啟動時自動清除上次異常中斷遺留的孤兒 `job_*` 資料夾。
  3. 寫入暫存前檢查目標磁碟剩餘空間，避免 8K 大檔塞滿 SSD。
- **中文字元容錯**：子程序輸出（stdout / stderr）採 UTF-8 優先、失敗自動回退 Windows CP950（Big5）解碼。
- **不包含專有 SDK**：請自行至 [Insta360 SDK 申請頁](https://www.insta360.com/sdk/apply) 下載並解壓至純英文路徑（如 `C:/Tools/Insta360MediaSDK/`）。
  - 若下載的壓縮包內含多個 zip，只需解壓 **`MediaSDK-*.zip`**（如 `MediaSDK-3.2.0-...-win64_*.zip`）。
  - `CameraSDK-*.zip` 與 `InsMetaDataSDK-*.zip` 離線轉檔不需要，可略過；請勿將任何 SDK 檔案提交至 Git。

## 環境需求

- Windows 10 / 11（建議搭配獨立顯示卡）
- Rust 工具鏈（`stable-x86_64-pc-windows-gnu`）
- `ffprobe` / `ffmpeg`（已加入系統 `PATH` 或於 `config.json` 指定）
- Insta360 `MediaSDK`（含 `MediaSDKTest.exe` 與 `models/`，須置於純英文路徑）

> **Windows GNU 連結器提醒**：若專案所在路徑包含中文字元，預設 GNU `ld` 無法寫入 `target/` 輸出檔。建置前請指定純英文 `CARGO_TARGET_DIR`，例如：
>
> ```powershell
> $env:CARGO_TARGET_DIR = "C:\temp\insv-stitch-target"
> cargo run -- doctor
> ```

## 快速開始

```powershell
# 1. 產生預設設定檔 config.json（可參考 config.example.json）
cargo run -- init-config

# 2. 環境健檢（檢查 MediaSDKTest.exe、models、ffprobe 與暫存路徑）
cargo run -- doctor

# 3. 掃描記憶卡或指定資料夾
cargo run -- scan
cargo run -- scan --input "E:\DCIM\Camera01"

# 4. 預覽轉檔命令（不實際執行 MediaSDK）
cargo run -- stitch --dry-run

# 5. 正式執行轉檔
cargo run -- stitch --input "E:\DCIM\Camera01"

# 6. 手動清理孤兒暫存資料夾
cargo run -- clean-tmp
```

## 模組結構

- `src/main.rs`：程式進入點
- `src/cli.rs`：子指令解析（`init-config`、`doctor`、`scan`、`stitch`、`clean-tmp`）
- `src/config.rs`：設定檔與 13 項保留 Studio 功能預設（已排除底部 Logo）
- `src/scanner.rs`：素材掃描與 SD 卡 `DCIM\Camera01` 自動偵測
- `src/staging.rs`：RAII `JobTempDir`、孤兒清掃、直讀/`hard_link`、同碟 `rename` 與空間檢查
- `src/sdk.rs`：`MediaSDKTest.exe` CLI 參數組裝與安全執行（含 FlowState / Direction Lock 防呆）
- `src/probe.rs`：`ffprobe` 輸出與 360° 球面空間媒體中繼資料檢測
- `src/state.rs`：JSON 任務佇列與斷點續傳紀錄
- `src/pipeline.rs`：四層轉檔管線編排
- `src/encoding.rs`：UTF-8 / Windows CP950（Big5）安全解碼

## 更新日誌

### v0.1.0（雛形）
- 建立模組化 Rust 專案骨架與 `config.example.json`。
- 實作 SD 卡偵測、純 ASCII 暫存隔離、三層清理與同磁碟機 `rename` 回寫機制。
- 實作 `MediaSDKTest.exe` CLI 參數組裝（含 `--dry-run` 預覽）與 `ffprobe` 球面中繼資料檢查。
- 實作 `state.json` 斷點續傳紀錄與 CP950 安全解碼。
