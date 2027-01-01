//! GUI 各按鈕、欄位、演算法與轉檔選項的滑鼠懸停說明文字。

// === 環境健檢 ===
pub(crate) const TIP_RUN_DOCTOR: &str =
    "檢查本機環境：MediaSDK 執行檔、models 目錄、10-bit / HDR / Dolby Vision 支援旗標、ffprobe、ExifTool、spatial-media 與暫存磁碟剩餘空間。";
pub(crate) const TIP_CLEAN_TMP: &str =
    "立即刪除純 ASCII 暫存目錄下，因上次異常中斷或當機遺留的孤兒 job_* 暫存資料夾，釋放磁碟空間。";

// === 掃描與轉檔 ===
pub(crate) const TIP_SCAN_INPUT: &str =
    "素材來源（資料夾或單一 .insv / .insp 檔案）。留空時會自動偵測已插入的記憶卡 DCIM/Camera01；可點右側按鈕瀏覽選取。";
pub(crate) const TIP_FILTER_FROM: &str =
    "選填：只處理此時間之後（含）拍攝的素材，格式例如 2027-01-01 13:00。留空表示不限制起始時間。";
pub(crate) const TIP_FILTER_TO: &str =
    "選填：只處理此時間之前（含）拍攝的素材，格式例如 2027-01-01 15:00。留空表示不限制結束時間。";
pub(crate) const TIP_STITCH_DRY_RUN: &str =
    "勾選後僅檢查環境、探測解析度並預覽將要執行的 MediaSDK 指令，不會真的開始轉檔或寫入檔案。";
pub(crate) const TIP_SCAN_BTN: &str =
    "掃描來源目錄內的 .insv / .insp 素材，並顯示各檔案會採用的讀取模式（ASCII 直讀或中文路徑 hard_link）。";
pub(crate) const TIP_START_STITCH: &str =
    "依「設定」頁的轉檔預設批次執行全景拼接，完成後自動搬回輸出目錄並補寫相機／360° 球面標籤。";

// === 時間軸合併 ===
pub(crate) const TIP_STITCH_AUTO_MERGE: &str =
    "勾選後，點擊下一步會先切換到「時間軸合併」頁籤，自動載入依拍攝時間排序的清單供您確認與微調；按下確定後將一次執行「拼接轉檔（0%～70%）→ 自動合併單一 360° MP4 並補寫 360° 標籤（70%～100%）」。";
pub(crate) const TIP_MERGE_INPUT_DIR: &str =
    "要合併的已拼接 360° 影片（.mp4）與選填照片（.jpg / .jpeg / .png）所在資料夾；程式會依拍攝時間自動排序。";
pub(crate) const TIP_MERGE_OUTPUT_PATH: &str =
    "合併後的單一 YouTube 360° MP4 輸出檔案路徑（含檔名與 .mp4 副檔名）。";
pub(crate) const TIP_MERGE_INCLUDE_PHOTOS: &str =
    "將資料夾中的 360° 照片（.jpg / .jpeg / .png）依拍攝時間轉成靜態影片片段（含靜音音軌），依序插播在影片之間。";
pub(crate) const TIP_MERGE_PHOTO_DURATION: &str =
    "每張插播的 360° 照片在合併影片中停留顯示的秒數（1～60 秒）。";
pub(crate) const TIP_MERGE_FORCE_SDR: &str =
    "強制把所有片段統一轉為 SDR（BT.709 / yuv420p），適合 HDR 與 SDR 混剪時避免色彩過曝或變灰。";
pub(crate) const TIP_MERGE_PREFER_GPU: &str =
    "需要重新轉碼時，優先使用顯示卡硬體編碼（NVENC / AMF / QSV / VideoToolbox）；若本機不支援則自動回退 CPU（libx265 / libx264）。";
pub(crate) const TIP_MERGE_DRY_RUN: &str =
    "僅顯示時間軸排序順序、規格差異與預計使用的編碼器，不會實際輸出合併影片。";
pub(crate) const TIP_MERGE_START: &str =
    "依拍攝時間排序並合併所有素材，最後自動檢查與補寫 YouTube 360° 球面中繼資料。";

// === 設定：路徑與外部工具 ===
pub(crate) const TIP_SDK_EXE: &str =
    "取得方式：前往 Insta360 官方 SDK 申請頁（https://www.insta360.com/sdk/apply）申請下載。\n\
     解壓提醒：壓縮包內有多個 zip 時，只需解壓 MediaSDK-*.zip（可略過 CameraSDK 與 InsMetaDataSDK）。\n\
     常見位置（請放在純英文路徑）：\n\
     • Windows：解壓資料夾/bin/MediaSDKTest.exe\n\
     • macOS：解壓資料夾/bin/MediaSDKTest";
pub(crate) const TIP_MODELS_DIR: &str =
    "MediaSDK 拼接與 AI 功能所需的模型資料夾。\n\
     常見位置：通常與 MediaSDKTest 位於同一個 bin 資料夾底下，例如：\n\
     • 解壓資料夾/bin/models";
pub(crate) const TIP_TEMP_DIR: &str =
    "轉檔期間的暫存輸出資料夾，必須是純英文路徑（ASCII）以避免 MediaSDK 處理中文路徑異常。\n\
     建議與輸出目錄放在同一顆磁碟機，完成後即可瞬間搬移（rename）不額外複製。";
pub(crate) const TIP_OUTPUT_DIR: &str =
    "完成拼接並搬移後的最終檔案存放資料夾（可使用中文路徑）。";
pub(crate) const TIP_FFPROBE: &str =
    "用於讀取影片解析度、編碼、幀率與色彩空間（10-bit / HDR）。\n\
     若已加入系統 PATH 或透過 WinGet 安裝，保持預設「ffprobe」即可自動偵測，亦可手動指定 ffprobe.exe 路徑。";
pub(crate) const TIP_FFMPEG: &str =
    "用於時間軸合併、照片轉影片與 HDR/SDR 規格統一轉碼。\n\
     若已加入系統 PATH 或透過 WinGet 安裝，保持預設「ffmpeg」即可自動偵測，亦可手動指定 ffmpeg.exe 路徑。";
pub(crate) const TIP_EXIFTOOL: &str =
    "用於保留／補寫相機型號、建立時間、GPS 與照片 GPano 全景標籤。\n\
     若已加入系統 PATH，保持預設「exiftool」即可，亦可手動指定 ExifTool 執行檔路徑。";
pub(crate) const TIP_SPATIAL_MEDIA: &str =
    "選填：google/spatial-media 腳本或資料夾路徑，用於在缺少球面標籤時補寫 YouTube 360° 標籤。\n\
     留空時會自動搜尋 tools/spatial-media/ 或系統已安裝的 spatialmedia 套件。";
pub(crate) const TIP_OUTPUT_SIZE: &str =
    "指定輸出 2:1 全景解析度（例如 5760x2880）。\n\
     留空代表自動依每支原素材解析度一對一換算（避免被 SDK 預設降為 1920x960）。";
pub(crate) const TIP_BITRATE: &str =
    "指定輸出影片碼率，單位 bps（例如 80000000 代表 80 Mbps）。\n\
     填 0 代表跟隨原始素材碼率。";

// === 拼接演算法 ===
pub(crate) const TIP_STITCH_OPTFLOW: &str =
    "光流拼接（optflow）：\n\
     • 優點：依像素動態計算對齊，畫質細膩、中近距離接縫自然。\n\
     • 缺點：運算量較大、轉檔時間較久。\n\
     • 適用：重視畫質、有近景或移動物體的一般拍攝。";
pub(crate) const TIP_STITCH_AISTITCH: &str =
    "AI 拼接（aistitch）：\n\
     • 優點：利用 AI 模型辨識人物與複雜紋理，接縫與邊緣過渡更穩定。\n\
     • 缺點：需要 models 模型檔，對 GPU／運算資源需求較高。\n\
     • 適用：有人物經過接縫或底部畫面複雜的場景。";
pub(crate) const TIP_STITCH_TEMPLATE: &str =
    "範本拼接（template）：\n\
     • 優點：套用固定鏡頭幾何範本，轉檔速度最快、資源消耗最低。\n\
     • 缺點：無法補償視差，近距離物體容易出現明顯接縫或重影。\n\
     • 適用：純遠景（例如空拍、海邊）、或只需要快速預覽時。";
pub(crate) const TIP_STITCH_DYNAMIC: &str =
    "動態拼接（dynamicstitch）：\n\
     • 優點：依畫面即時微調接縫位置，兼顧轉檔速度與動態場景穩定性。\n\
     • 缺點：極近距離的細節融合度通常略遜於 optflow 或 aistitch。\n\
     • 適用：想比光流更快、又比範本更自然的日常紀錄。";

// === HDR 模式 ===
pub(crate) const TIP_HDR_OFF: &str =
    "關閉 HDR 模式，不額外請求 HDR 輸出，維持一般 SDR 色彩流程。";
pub(crate) const TIP_HDR_AUTO: &str =
    "自動 HDR（10-bit）：對支援的 SDK 自動開啟 -enable_10bit 並改用 H.265。\n\
     僅在原始素材本身為 10-bit 時生效，8-bit 素材會由 SDK 自動降級。";
pub(crate) const TIP_HDR_DOLBY: &str =
    "Dolby Vision 輸出：僅支援 macOS（Apple Silicon M 系列晶片）且 SDK 具備對應旗標。\n\
     在 Windows 或不支援的 SDK 上執行時，會自動警告無法執行並略過。";

// === 轉檔功能核取方塊 ===
pub(crate) const TIP_H265: &str =
    "使用 H.265（HEVC）編碼輸出。體積較小、畫質效率佳；寬度大於 4096（5.7K / 8K）時建議開啟以利硬體加速。";
pub(crate) const TIP_10BIT: &str =
    "請求 10-bit 色深輸出，保留更平滑的亮暗部漸層（僅對 10-bit 來源有效，並會自動搭配 H.265）。";
pub(crate) const TIP_DEFLICKER: &str =
    "去閃爍（Deflicker）：減輕室內日光燈、LED 看板或高快門拍攝造成的畫面頻閃。";
pub(crate) const TIP_FLOWSTATE: &str =
    "FlowState 防手震：利用相機陀螺儀資料消除晃動，讓全景畫面保持平穩。";
pub(crate) const TIP_DIRECTION_LOCK: &str =
    "方向鎖定（Direction Lock）：讓觀看視角維持朝向前方，不隨相機轉向劇烈旋轉。\n\
     ※ 需同時開啟「FlowState 防手震」才會生效。";
pub(crate) const TIP_STITCH_FUSION: &str =
    "接縫融合（StitchFusion）：平滑雙鏡頭交界處的亮度與色差（Chromatic Calibration），讓接縫更不明顯。";
pub(crate) const TIP_DENOISE: &str =
    "降噪：抑制夜景或高 ISO 低光環境下的畫面顆粒雜訊（可能略微增加轉檔時間與平滑掉部分細節）。";
pub(crate) const TIP_DEFRINGE: &str =
    "去紫邊：消除高反差邊緣（如逆光樹枝、建築輪廓）出現的紫色或綠色色邊。";
pub(crate) const TIP_SPATIAL_MEDIA_INJECT: &str =
    "檢查輸出 MP4 是否含 YouTube 360° 球面標籤，若缺少則自動呼叫 spatial-media 補寫，確保上傳後能正常滑動旋轉。";
pub(crate) const TIP_PRESERVE_METADATA: &str =
    "透過 ExifTool 保留或補寫相機廠牌、型號、建立時間、GPS 與照片 GPano 等距柱狀全景標籤。";

// === 設定頁按鈕 ===
pub(crate) const TIP_SAVE_CONFIG: &str =
    "將目前所有路徑與轉檔預設寫入 config.json，下次開啟程式會自動載入。";
pub(crate) const TIP_RESET_CONFIG: &str =
    "將畫面上的所有設定欄位還原為程式預設值（尚未寫入 config.json，需再按儲存才會生效）。";

// === v0.4.0 ~ v0.8.0 進階 SDK 設定 ===
pub(crate) const TIP_DEBUG_LOG: &str =
    "啟用 MediaSDK 的 --debug 詳細診斷輸出，方便排查 CUDA / NVENC 是否正常啟用。";
pub(crate) const TIP_LOG_LEVEL: &str =
    "指定 MediaSDK 輸出日誌的詳細程度：verbose、info、warning、error 或 fatal。";
pub(crate) const TIP_LOG_FILE: &str =
    "選填：將 MediaSDK 內部除錯日誌另外寫入指定檔案路徑。";
pub(crate) const TIP_COLORPLUS: &str =
    "啟用 ColorPlus 色彩增強，提升藍天、植被與陰影處的色彩層次。";
pub(crate) const TIP_COOLINGSHELL: &str =
    "啟用散熱殼偵測與邊緣幾何矯正（拍攝時有安裝散熱保護殼建議開啟）。";
pub(crate) const TIP_ACCESSORY_TYPE: &str =
    "選填：指定保護鏡或潛水殼等鏡頭配件代碼（對應 MediaSDK common.h 的 -camera_accessory_type）。";
pub(crate) const TIP_DISABLE_CUDA: &str =
    "手動停用 CUDA 加速（僅在顯卡驅動異常或除錯對比時開啟）。";
pub(crate) const TIP_SOFT_ENCODE: &str =
    "強制使用 CPU 軟體編碼（-enable_soft_encode），轉檔較慢但可避開硬體編碼問題。";
pub(crate) const TIP_SOFT_DECODE: &str =
    "強制使用 CPU 軟體解碼（-enable_soft_decode），遇個別素材硬解異常時可開啟容錯。";
pub(crate) const TIP_ACCEL_MODE: &str =
    "影像處理加速模式：auto 為自動使用硬體加速（建議），cpu 為強制改用 CPU 計算。";
pub(crate) const TIP_IMAGE_TYPE: &str =
    "靜態全景照片（.insp）的輸出格式：JPG 體積小相容性高，PNG 為無損畫質。";
pub(crate) const TIP_IMAGE_SEQ_DIR: &str =
    "選填：影格序列匯出資料夾（-image_sequence_dir），留空代表不匯出圖片序列。";
pub(crate) const TIP_EXPORT_FRAME_INDEX: &str =
    "選填：匯出影格區間與間隔（-export_frame_index），例如 20-50-30。";
pub(crate) const TIP_COLOR_GRADING: &str =
    "進階調色參數：保持 0 代表不調整且不會傳入 MediaSDK CLI；調整後僅傳遞非 0 項目。";
pub(crate) const TIP_TIMELINE_EDITOR: &str =
    "載入資料夾素材後可自由調整合併順序（上移／下移）、剔除特定片段，以及個別設定每張照片停留秒數。";
pub(crate) const TIP_MERGE_EXPORT_TIMELINE: &str =
    "勾選後將於合併完成時自動在輸出 MP4 旁產生 YouTube 說明欄時間軸（_timeline.txt），上方標明拍攝相機、時間範圍與時區，下方列出各段跳轉時間。";
pub(crate) const TIP_MERGE_EXPORT_CC: &str =
    "勾選後將於合併完成時自動在輸出 MP4 旁產生 YouTube CC 字幕檔（_cc.srt），依各段開始拍攝時間每秒即時推算當下時間，並顯示相機種類、快門、光圈、ISO、解析度等詳細資訊。";
pub(crate) const TIP_MERGE_TIMEZONE: &str =
    "設定 YouTube 時間軸與 CC 字幕中拍攝時間的顯示時區：預設「自動」會依電腦系統時區換算，亦可手動選擇其他時區。";
pub(crate) const TIP_PREGENERATE_TIMELINE: &str =
    "不需等待合併完成，直接依目前排序清單（或來源目錄的原始 MP4／照片）探測時長、拍攝時間與相機資訊，立即產生 YouTube 說明欄時間軸與 CC 字幕（.srt）。";
