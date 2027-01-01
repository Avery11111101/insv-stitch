//! YouTube 說明欄時間軸（章節）生成與跨平台時區轉換模組（零外部依賴）。
//!
//! - 支援於時間軸合併完成時自動輸出，亦支援在排序清單階段直接依原始 MP4／照片預先生成。
//! - 說明欄上方自動彙整「拍攝相機（單台統一標明／多台逐段標註）」、「拍攝時間範圍」與「標註時區」。
//! - 每一章節內容為對應片段之開始拍攝時間（優先取自 `creation_time` 並換算至指定時區，
//!   若無則自動回退至 Insta360 檔名時間戳）。
//! - 時區預設為 `Auto`（自動偵測電腦目前時區），亦可手動指定任意 UTC 偏移。

use crate::merge::{TimelineItem, TimelineItemKind};
use crate::probe::probe_source_media;
use std::fs;
use std::path::{Path, PathBuf};

/// 時區選擇（預設自動偵測電腦目前時區）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimezoneOption {
    /// 自動依據作業系統目前時區換算。
    Auto,
    /// 手動指定固定 UTC 偏移（單位：分鐘，例如 UTC+8 為 `+480`）。
    FixedOffsetMinutes(i32),
}

impl Default for TimezoneOption {
    fn default() -> Self {
        TimezoneOption::Auto
    }
}

impl TimezoneOption {
    /// 解析為實際 UTC 偏移分鐘數。
    pub fn resolve_offset_minutes(self) -> i32 {
        match self {
            TimezoneOption::Auto => local_utc_offset_minutes(),
            TimezoneOption::FixedOffsetMinutes(m) => m.clamp(-12 * 60, 14 * 60),
        }
    }

    /// 產生適合 UI 顯示的友善標籤（例如 `自動（UTC+08:00）`）。
    pub fn display_label(self) -> String {
        match self {
            TimezoneOption::Auto => {
                format!("自動（{}）", format_utc_offset(local_utc_offset_minutes()))
            }
            TimezoneOption::FixedOffsetMinutes(m) => {
                if let Some((_, city)) = COMMON_TIMEZONES.iter().find(|(off, _)| *off == m) {
                    format!("{} {}", format_utc_offset(m), city)
                } else {
                    format_utc_offset(m)
                }
            }
        }
    }

    /// 產生適合寫入 YouTube 說明欄標頭的時區描述（例如 `UTC+08:00（台北 / 香港 / 新加坡）`）。
    pub fn description_label(self) -> String {
        let resolved = self.resolve_offset_minutes();
        let offset_str = format_utc_offset(resolved);
        if let Some((_, city)) = COMMON_TIMEZONES.iter().find(|(off, _)| *off == resolved) {
            format!("{offset_str}（{city}）")
        } else {
            offset_str
        }
    }
}

/// 常用時區選項（偏移分鐘數與代表地區）。
pub const COMMON_TIMEZONES: &[(i32, &str)] = &[
    (-8 * 60, "洛杉磯 / 溫哥華"),
    (-5 * 60, "紐約 / 多倫多"),
    (0, "UTC / 倫敦"),
    (60, "巴黎 / 柏林"),
    (5 * 60 + 30, "印度"),
    (7 * 60, "曼谷 / 雅加達"),
    (8 * 60, "台北 / 香港 / 新加坡"),
    (9 * 60, "東京 / 首爾"),
    (10 * 60, "雪梨"),
    (12 * 60, "奧克蘭"),
];

/// 解析 CLI / 設定字串為 `TimezoneOption`（支援 `auto`、`UTC`、`+8`、`+08:00`、`-05:00`、`+05:30`）。
pub fn parse_timezone_option(raw: &str) -> Result<TimezoneOption, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return Ok(TimezoneOption::Auto);
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper == "UTC" || upper == "Z" || upper == "GMT" {
        return Ok(TimezoneOption::FixedOffsetMinutes(0));
    }
    let rest = upper
        .strip_prefix("UTC")
        .or_else(|| upper.strip_prefix("GMT"))
        .unwrap_or(&upper)
        .trim();
    if rest.is_empty() {
        return Ok(TimezoneOption::FixedOffsetMinutes(0));
    }
    let (sign, body) = if let Some(b) = rest.strip_prefix('+') {
        (1i32, b)
    } else if let Some(b) = rest.strip_prefix('-') {
        (-1i32, b)
    } else {
        (1i32, rest)
    };

    let (hours, mins) = if let Some((h_s, m_s)) = body.split_once(':') {
        let h = h_s
            .parse::<i32>()
            .map_err(|_| format!("無法解析時區偏移：{raw}"))?;
        let m = m_s
            .parse::<i32>()
            .map_err(|_| format!("無法解析時區偏移：{raw}"))?;
        (h, m)
    } else {
        let h = body
            .parse::<i32>()
            .map_err(|_| format!("無法解析時區偏移：{raw}"))?;
        (h, 0)
    };

    if !(0..=14).contains(&hours) || !(0..60).contains(&mins) {
        return Err(format!("時區偏移超出合理範圍（-12:00 ~ +14:00）：{raw}"));
    }
    let total = sign * (hours * 60 + mins);
    if !(-12 * 60..=14 * 60).contains(&total) {
        return Err(format!("時區偏移超出合理範圍（-12:00 ~ +14:00）：{raw}"));
    }
    Ok(TimezoneOption::FixedOffsetMinutes(total))
}

/// 將 UTC 偏移分鐘數格式化為 `UTC+08:00` / `UTC-05:00`。
pub fn format_utc_offset(offset_minutes: i32) -> String {
    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let abs = offset_minutes.abs();
    let h = abs / 60;
    let m = abs % 60;
    format!("UTC{sign}{h:02}:{m:02}")
}

/// 跨平台取得目前電腦系統時區之 UTC 偏移分鐘數（零外部依賴）。
pub fn local_utc_offset_minutes() -> i32 {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            w_year: u16,
            w_month: u16,
            w_day_of_week: u16,
            w_day: u16,
            w_hour: u16,
            w_minute: u16,
            w_second: u16,
            w_milliseconds: u16,
        }
        #[repr(C)]
        struct TimeZoneInformation {
            bias: i32,
            standard_name: [u16; 32],
            standard_date: SystemTime,
            standard_bias: i32,
            daylight_name: [u16; 32],
            daylight_date: SystemTime,
            daylight_bias: i32,
        }
        extern "system" {
            fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInformation) -> u32;
        }
        const TIME_ZONE_ID_STANDARD: u32 = 1;
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
        unsafe {
            let mut tzi: TimeZoneInformation = std::mem::zeroed();
            let id = GetTimeZoneInformation(&mut tzi);
            // Windows 定義：UTC = local + Bias（例如台北 Bias = -480）
            let total_bias = match id {
                TIME_ZONE_ID_DAYLIGHT => tzi.bias + tzi.daylight_bias,
                TIME_ZONE_ID_STANDARD => tzi.bias + tzi.standard_bias,
                _ => tzi.bias,
            };
            -total_bias
        }
    }
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const i8,
        }
        extern "C" {
            fn time(t: *mut i64) -> i64;
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        unsafe {
            let now = time(std::ptr::null_mut());
            let mut out: Tm = std::mem::zeroed();
            if !localtime_r(&now, &mut out).is_null() {
                (out.tm_gmtoff / 60) as i32
            } else {
                0
            }
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        0
    }
}

/// 單一 YouTube 時間軸章節資訊。
#[derive(Debug, Clone)]
pub struct TimelineChapter {
    pub start_secs: f64,
    #[allow(dead_code)]
    pub duration_secs: f64,
    pub label: String,
}

/// 將秒數格式化為 YouTube 說明欄章節時間格式（`< 1h` 為 `MM:SS`，`>= 1h` 為 `HH:MM:SS`）。
pub fn format_yt_timestamp(secs: f64, use_hours: bool) -> String {
    let total = secs.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if use_hours || h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// 將 ISO-8601 `creation_time`（例如 `2027-01-01T06:39:07.000000Z` 或帶 `+08:00`）解析為 Unix 秒數。
pub fn parse_iso8601_to_unix_secs(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year: i32 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let minute: i64 = s[14..16].parse().ok()?;
    let second: i64 = s[17..19].parse().ok()?;

    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }

    // 解析小數秒後的時區標記（Z / +HH:MM / -HH:MM / +HHMM）
    let mut tail = &s[19..];
    if let Some(after_dot) = tail.strip_prefix('.') {
        let non_digit = after_dot
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_dot.len());
        tail = &after_dot[non_digit..];
    }
    let tail = tail.trim();
    let tz_offset_secs: i64 = if tail.is_empty() || tail.eq_ignore_ascii_case("Z") {
        0
    } else if let Some(sign) = tail.chars().next().filter(|c| *c == '+' || *c == '-') {
        let mult: i64 = if sign == '-' { -1 } else { 1 };
        let num = &tail[1..];
        let (oh, om) = if let Some((h, m)) = num.split_once(':') {
            (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
        } else if num.len() == 4 {
            (num[0..2].parse::<i64>().ok()?, num[2..4].parse::<i64>().ok()?)
        } else if num.len() == 2 {
            (num.parse::<i64>().ok()?, 0)
        } else {
            return None;
        };
        mult * (oh * 3600 + om * 60)
    } else {
        0
    };

    let days = days_from_civil(year, month, day);
    let local_secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    Some(local_secs - tz_offset_secs)
}

/// 將檔名本地時間戳（`YYYYMMDD_HHMMSS`）依目標時區偏移（分鐘）解析為 Unix 秒數。
pub fn parse_filename_timestamp_to_unix_secs(ts: &str, offset_minutes: i32) -> Option<i64> {
    if ts.len() != 15 || ts.as_bytes()[8] != b'_' {
        return None;
    }
    let d = &ts[0..8];
    let t = &ts[9..15];
    if !d.bytes().all(|b| b.is_ascii_digit()) || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i32 = d[0..4].parse().ok()?;
    let month: u32 = d[4..6].parse().ok()?;
    let day: u32 = d[6..8].parse().ok()?;
    let hour: i64 = t[0..2].parse().ok()?;
    let minute: i64 = t[2..4].parse().ok()?;
    let second: i64 = t[4..6].parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let local_secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    Some(local_secs - (offset_minutes as i64) * 60)
}

/// 將 Unix 秒數加上目標時區偏移（分鐘）格式化為 `YYYY-MM-DD HH:MM:SS`。
pub fn format_unix_secs_in_offset(unix_secs: i64, offset_minutes: i32) -> String {
    let shifted = unix_secs + (offset_minutes as i64) * 60;
    let days = shifted.div_euclid(86_400);
    let sod = shifted.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// 將檔名時間戳（`YYYYMMDD_HHMMSS`）格式化為 `YYYY-MM-DD HH:MM:SS`。
pub fn format_filename_timestamp(ts: &str) -> Option<String> {
    if ts.len() == 15 && ts.as_bytes()[8] == b'_' {
        let d = &ts[0..8];
        let t = &ts[9..15];
        if d.bytes().all(|b| b.is_ascii_digit()) && t.bytes().all(|b| b.is_ascii_digit()) {
            return Some(format!(
                "{}-{}-{} {}:{}:{}",
                &d[0..4],
                &d[4..6],
                &d[6..8],
                &t[0..2],
                &t[2..4],
                &t[4..6]
            ));
        }
    }
    None
}

/// 計算單一時間軸項目於合併影片中的實際播放長度（秒）。
pub fn resolve_item_duration_secs(item: &TimelineItem, default_photo_duration_secs: f64) -> f64 {
    match item.kind {
        TimelineItemKind::Photo => item
            .photo_duration_override
            .unwrap_or(default_photo_duration_secs)
            .max(0.0),
        TimelineItemKind::Video => item
            .media_info
            .as_ref()
            .and_then(|i| i.duration_secs)
            .unwrap_or(0.0)
            .max(0.0),
    }
}

/// 解析單一素材的「開始拍攝時間」（Unix 秒數）。
///
/// Insta360 檔名與 `creation_time` 皆為「開始錄影時間」且無暫停錄影功能，
/// 因此後續推算 CC 字幕與拍攝時間範圍皆以此值為基準。
pub fn resolve_item_start_unix_secs(item: &TimelineItem, offset_minutes: i32) -> Option<i64> {
    if let Some(ref info) = item.media_info {
        if let Some(ref ct) = info.creation_time {
            if let Some(unix) = parse_iso8601_to_unix_secs(ct) {
                return Some(unix);
            }
        }
    }
    if let Some(ref ts) = item.timestamp {
        if let Some(unix) = parse_filename_timestamp_to_unix_secs(ts, offset_minutes) {
            return Some(unix);
        }
    }
    None
}

/// 依素材之 `creation_time`、檔名時間戳與指定時區，產生該片段的拍攝時間顯示標籤。
pub fn format_item_shoot_time(item: &TimelineItem, tz: TimezoneOption) -> String {
    let offset_mins = tz.resolve_offset_minutes();
    if let Some(unix) = resolve_item_start_unix_secs(item, offset_mins) {
        return format_unix_secs_in_offset(unix, offset_mins);
    }
    if let Some(ref ts) = item.timestamp {
        if let Some(formatted) = format_filename_timestamp(ts) {
            return formatted;
        }
    }
    item.path
        .file_stem()
        .or_else(|| item.path.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未知片段".to_string())
}

/// 取得素材的相機顯示名稱（優先 `camera_model`，其次 `camera_make`）。
pub fn item_camera_name(item: &TimelineItem) -> Option<String> {
    let info = item.media_info.as_ref()?;
    if let Some(ref model) = info.camera_model {
        let trimmed = model.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(ref make) = info.camera_make {
        let trimmed = make.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// 彙整所有素材的相機清單與是否全數來自同一台相機。
struct CameraSummary {
    /// 出現過的不重複相機名稱（依出現順序）。
    unique_names: Vec<String>,
    /// 若全部來自同一台相機，組合詳細說明（含廠牌與韌體）。
    single_camera_detail: Option<String>,
}

fn summarize_cameras(items: &[TimelineItem]) -> CameraSummary {
    let mut unique_names: Vec<String> = Vec::new();
    let mut first_make: Option<String> = None;
    let mut first_software: Option<String> = None;

    for item in items {
        if let Some(name) = item_camera_name(item) {
            if !unique_names.iter().any(|existing| existing == &name) {
                unique_names.push(name);
            }
            if let Some(ref info) = item.media_info {
                if first_make.is_none() {
                    first_make = info.camera_make.clone();
                }
                if first_software.is_none() {
                    first_software = info.camera_software.clone();
                }
            }
        }
    }

    let single_camera_detail = if unique_names.len() == 1 {
        let model = &unique_names[0];
        let mut extras = Vec::new();
        if let Some(ref make) = first_make {
            if !model.to_ascii_lowercase().contains(&make.to_ascii_lowercase()) {
                extras.push(make.clone());
            }
        }
        if let Some(ref sw) = first_software {
            extras.push(format!("韌體 {sw}"));
        }
        if extras.is_empty() {
            Some(model.clone())
        } else {
            Some(format!("{model}（{}）", extras.join("，")))
        }
    } else {
        None
    };

    CameraSummary {
        unique_names,
        single_camera_detail,
    }
}

/// 格式化涵蓋時間範圍：若起訖為同一天，終點僅顯示 `HH:MM:SS` 以保持簡潔。
fn format_time_range(min_unix: i64, max_unix: i64, offset_minutes: i32) -> String {
    let start_str = format_unix_secs_in_offset(min_unix, offset_minutes);
    let end_str = format_unix_secs_in_offset(max_unix, offset_minutes);
    if start_str == end_str {
        return start_str;
    }
    if start_str.len() >= 19 && end_str.len() >= 19 && start_str[0..10] == end_str[0..10] {
        format!("{start_str} ～ {}", &end_str[11..19])
    } else {
        format!("{start_str} ～ {end_str}")
    }
}

/// 由已探測完畢的時間軸素材清單計算章節並產生 YouTube 說明欄時間軸文字（含相機、時間範圍與時區標頭）。
pub fn generate_youtube_timeline(
    items: &[TimelineItem],
    default_photo_duration_secs: f64,
    tz: TimezoneOption,
) -> (Vec<TimelineChapter>, String) {
    let offset_mins = tz.resolve_offset_minutes();
    let cam_summary = summarize_cameras(items);
    let multi_camera = cam_summary.unique_names.len() > 1;

    let mut chapters = Vec::with_capacity(items.len());
    let mut cursor = 0.0f64;
    let mut min_unix: Option<i64> = None;
    let mut max_unix: Option<i64> = None;

    for item in items {
        let dur = resolve_item_duration_secs(item, default_photo_duration_secs);
        if let Some(start_unix) = resolve_item_start_unix_secs(item, offset_mins) {
            let end_unix = match item.kind {
                TimelineItemKind::Video => start_unix + dur.round() as i64,
                TimelineItemKind::Photo => start_unix,
            };
            min_unix = Some(min_unix.map_or(start_unix, |m| m.min(start_unix)));
            max_unix = Some(max_unix.map_or(end_unix, |m| m.max(end_unix)));
        }

        let mut label = format_item_shoot_time(item, tz);
        if multi_camera {
            if let Some(cam) = item_camera_name(item) {
                label = format!("{label} [{cam}]");
            }
        }
        chapters.push(TimelineChapter {
            start_secs: cursor,
            duration_secs: dur,
            label,
        });
        cursor += dur;
    }

    let mut text = String::new();
    // 說明欄標頭：拍攝相機、拍攝時間範圍、標註時區
    if let Some(ref single) = cam_summary.single_camera_detail {
        text.push_str(&format!("拍攝相機：{single}\n"));
    } else if !cam_summary.unique_names.is_empty() {
        text.push_str(&format!("拍攝相機：{}\n", cam_summary.unique_names.join("、")));
    }
    if let (Some(lo), Some(hi)) = (min_unix, max_unix) {
        text.push_str(&format!(
            "拍攝時間範圍：{}\n",
            format_time_range(lo, hi, offset_mins)
        ));
    }
    text.push_str(&format!("標註時區：{}\n\n", tz.description_label()));

    let use_hours = cursor >= 3600.0;
    for ch in &chapters {
        let ts = format_yt_timestamp(ch.start_secs, use_hours);
        text.push_str(&format!("{ts} {}\n", ch.label));
    }
    (chapters, text)
}

/// 針對已排序的時間軸素材清單即時呼叫 `ffprobe`（與內建 JPEG EXIF 解析）取得時長、拍攝時間與相機資訊，
/// 預先生成 YouTube 說明欄時間軸。
pub fn probe_and_generate_youtube_timeline(
    ffprobe_bin: &str,
    items: &mut [TimelineItem],
    default_photo_duration_secs: f64,
    tz: TimezoneOption,
) -> (Vec<TimelineChapter>, String) {
    for item in items.iter_mut() {
        if item.media_info.is_none() && item.path.is_file() {
            if let Ok(info) = probe_source_media(ffprobe_bin, &item.path) {
                item.media_info = Some(info);
            }
        }
    }
    generate_youtube_timeline(items, default_photo_duration_secs, tz)
}

/// 依合併輸出影片路徑推導預設時間軸文字檔路徑（例如 `merged_360.mp4` → `merged_360_timeline.txt`）。
pub fn default_timeline_path_for_video(video_path: &Path) -> PathBuf {
    let stem = video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("merged_360");
    let file_name = format!("{stem}_timeline.txt");
    match video_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(file_name),
        _ => PathBuf::from(file_name),
    }
}

/// 將 YouTube 時間軸文字寫入指定 `.txt` 檔案。
pub fn write_timeline_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("無法建立時間軸輸出目錄 {}: {e}", parent.display()))?;
        }
    }
    fs::write(path, content)
        .map_err(|e| format!("寫入 YouTube 時間軸檔案失敗（{}）：{e}", path.display()))
}

// Howard Hinnant civil calendar 演算法（無溢位、完整支援閏年）。
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::SourceMediaInfo;

    #[test]
    fn parses_iso8601_and_converts_timezones_across_day_and_year() {
        // UTC 2026-12-31 23:30:00 -> UTC+08:00 應為 2027-01-01 07:30:00
        let unix = parse_iso8601_to_unix_secs("2026-12-31T23:30:00.000000Z").unwrap();
        assert_eq!(
            format_unix_secs_in_offset(unix, 8 * 60),
            "2027-01-01 07:30:00"
        );
        assert_eq!(
            format_unix_secs_in_offset(unix, -5 * 60),
            "2026-12-31 18:30:00"
        );
        assert_eq!(format_unix_secs_in_offset(unix, 0), "2026-12-31 23:30:00");
    }

    #[test]
    fn parses_timezone_options() {
        assert_eq!(parse_timezone_option("auto").unwrap(), TimezoneOption::Auto);
        assert_eq!(
            parse_timezone_option("UTC").unwrap(),
            TimezoneOption::FixedOffsetMinutes(0)
        );
        assert_eq!(
            parse_timezone_option("+08:00").unwrap(),
            TimezoneOption::FixedOffsetMinutes(480)
        );
        assert_eq!(
            parse_timezone_option("UTC-5").unwrap(),
            TimezoneOption::FixedOffsetMinutes(-300)
        );
        assert_eq!(
            parse_timezone_option("+05:30").unwrap(),
            TimezoneOption::FixedOffsetMinutes(330)
        );
        assert!(parse_timezone_option("+25:00").is_err());
    }

    #[test]
    fn generates_youtube_timeline_with_single_camera_header_range_and_timezone() {
        let items = vec![
            TimelineItem {
                path: PathBuf::from("IMG_20270101_130900_00_034.jpg"),
                kind: TimelineItemKind::Photo,
                timestamp: Some("20270101_130900".to_string()),
                media_info: Some(SourceMediaInfo {
                    camera_make: Some("Arashi Vision".to_string()),
                    camera_model: Some("Insta360 X5".to_string()),
                    ..Default::default()
                }),
                photo_duration_override: Some(5.0),
            },
            TimelineItem {
                path: PathBuf::from("VID_20270101_143907_00_059.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_143907".to_string()),
                media_info: Some(SourceMediaInfo {
                    duration_secs: Some(125.4),
                    creation_time: Some("2027-01-01T06:39:07.000000Z".to_string()),
                    camera_make: Some("Arashi Vision".to_string()),
                    camera_model: Some("Insta360 X5".to_string()),
                    camera_software: Some("v1.13.21_build1".to_string()),
                    ..Default::default()
                }),
                photo_duration_override: None,
            },
            TimelineItem {
                path: PathBuf::from("VID_20270101_150000_00_060.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_150000".to_string()),
                media_info: Some(SourceMediaInfo {
                    duration_secs: Some(40.0),
                    creation_time: Some("2027-01-01T07:00:00.000000Z".to_string()),
                    camera_make: Some("Arashi Vision".to_string()),
                    camera_model: Some("Insta360 X5".to_string()),
                    ..Default::default()
                }),
                photo_duration_override: None,
            },
        ];

        let (chapters, text) =
            generate_youtube_timeline(&items, 5.0, TimezoneOption::FixedOffsetMinutes(8 * 60));
        assert_eq!(chapters.len(), 3);
        assert!(text.contains("拍攝相機：Insta360 X5（Arashi Vision，韌體 v1.13.21_build1）"));
        assert!(text.contains("拍攝時間範圍：2027-01-01 13:09:00 ～ 15:00:40"));
        assert!(text.contains("標註時區：UTC+08:00（台北 / 香港 / 新加坡）"));
        assert!(text.contains("00:00 2027-01-01 13:09:00\n"));
        assert!(text.contains("00:05 2027-01-01 14:39:07\n"));
        assert!(text.contains("02:10 2027-01-01 15:00:00\n"));

        // 切換至東京時區 (UTC+9) 驗證 creation_time 會隨之換算
        let (_, tokyo_text) =
            generate_youtube_timeline(&items, 5.0, TimezoneOption::FixedOffsetMinutes(9 * 60));
        assert!(tokyo_text.contains("標註時區：UTC+09:00（東京 / 首爾）"));
        assert!(tokyo_text.contains("00:05 2027-01-01 15:39:07"));
        assert!(tokyo_text.contains("02:10 2027-01-01 16:00:00"));
    }

    #[test]
    fn annotates_each_chapter_when_multiple_cameras_are_mixed() {
        let items = vec![
            TimelineItem {
                path: PathBuf::from("VID_20270101_100000_00_001.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_100000".to_string()),
                media_info: Some(SourceMediaInfo {
                    duration_secs: Some(3665.0),
                    camera_model: Some("Insta360 X5".to_string()),
                    ..Default::default()
                }),
                photo_duration_override: None,
            },
            TimelineItem {
                path: PathBuf::from("VID_20270101_110105_00_002.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_110105".to_string()),
                media_info: Some(SourceMediaInfo {
                    duration_secs: Some(10.0),
                    camera_model: Some("Insta360 X4".to_string()),
                    ..Default::default()
                }),
                photo_duration_override: None,
            },
        ];
        let (_, long_text) =
            generate_youtube_timeline(&items, 5.0, TimezoneOption::FixedOffsetMinutes(0));
        assert!(long_text.contains("拍攝相機：Insta360 X5、Insta360 X4"));
        assert!(long_text.contains("00:00:00 2027-01-01 10:00:00 [Insta360 X5]"));
        assert!(long_text.contains("01:01:05 2027-01-01 11:01:05 [Insta360 X4]"));
    }

    #[test]
    fn derives_default_timeline_file_path() {
        assert_eq!(
            default_timeline_path_for_video(Path::new("output/merged_360.mp4")),
            PathBuf::from("output/merged_360_timeline.txt")
        );
    }
}
