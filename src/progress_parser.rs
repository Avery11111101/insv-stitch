//! Insta360 MediaSDK 與 FFmpeg 輸出串流讀取與即時進度解析模組。
//!
//! - 支援 `\r` 與 `\n` 即時分段讀取（解決 FFmpeg `-stats` 與 MediaSDK `\rprocess = XX%`
//!   因缺少換行符而卡在緩衝區、無法即時更新進度的問題）。
//! - 解析 MediaSDK 進度百分比與執行階段提示。
//! - 解析 FFmpeg `-stats` 的 `frame`、`fps`、`time`、`size`、`bitrate`、`speed`，並依總時長換算百分比。

use crate::encoding::decode_output;
use std::io::Read;

/// 由 Insta360 MediaSDK 輸出解析出的細項進度。
#[derive(Debug, Clone, PartialEq)]
pub struct SdkProgress {
    /// 百分比（0.0..=100.0）。
    pub percent: f32,
}

impl SdkProgress {
    /// 轉為 0.0..=1.0 比例。
    pub fn fraction(&self) -> f32 {
        (self.percent / 100.0).clamp(0.0, 1.0)
    }

    /// 格式化為 GUI 細項顯示文字。
    pub fn format_detail(&self) -> String {
        if (self.percent.fract()).abs() < 0.05 {
            format!("Insta360 SDK {:.0}%", self.percent)
        } else {
            format!("Insta360 SDK {:.1}%", self.percent)
        }
    }
}

/// 由 FFmpeg `-stats` 輸出解析出的細項進度。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FfmpegProgress {
    pub frame: Option<u64>,
    pub fps: Option<f64>,
    pub time_secs: Option<f64>,
    pub size_text: Option<String>,
    pub bitrate_text: Option<String>,
    pub speed: Option<f64>,
}

impl FfmpegProgress {
    /// 依目標總時長計算 0.0..=1.0 進度比例。
    pub fn fraction(&self, total_duration_secs: Option<f64>) -> Option<f32> {
        let cur = self.time_secs?;
        let total = total_duration_secs?;
        if total <= 0.05 {
            return None;
        }
        Some((cur / total).clamp(0.0, 1.0) as f32)
    }

    /// 格式化為簡潔的 GUI 細項顯示文字。
    pub fn format_detail(&self, total_duration_secs: Option<f64>) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(frac) = self.fraction(total_duration_secs) {
            parts.push(format!("FFmpeg {:.0}%", frac * 100.0));
        } else {
            parts.push("FFmpeg".to_string());
        }

        if let Some(cur) = self.time_secs {
            if let Some(total) = total_duration_secs.filter(|t| *t > 0.05) {
                parts.push(format!(
                    "{} / {}",
                    format_hms_short(cur),
                    format_hms_short(total)
                ));
            } else {
                parts.push(format_hms_short(cur));
            }
        }
        if let Some(fps) = self.fps.filter(|f| *f > 0.0) {
            parts.push(format!("{fps:.1} fps"));
        }
        if let Some(speed) = self.speed.filter(|s| *s > 0.0) {
            parts.push(format!("{speed:.2}x"));
        }
        if let Some(ref size) = self.size_text {
            parts.push(size.clone());
        }
        if let Some(ref br) = self.bitrate_text {
            parts.push(br.clone());
        }
        parts.join("｜")
    }
}

/// 串流讀取器事件：區分「進度片段（`\r` 或即時 flush 片段）」與「完整換行日誌（`\n`）」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamChunk {
    /// 由 `\r` 分隔或即時辨識為進度列的片段（通常用於更新進度條，不洗版日誌）。
    Progress(String),
    /// 由 `\n` 分隔的完整日誌行。
    Line(String),
}

/// 從子行程 stdout / stderr 逐塊讀取，同時以 `\r` 與 `\n` 切分，
/// 並對 MediaSDK 前置 `\r` 無尾端換行的 `process = XX%` 做即時 flush 回報。
pub fn read_stream_chunks<R: Read, F: FnMut(StreamChunk)>(mut reader: R, mut on_chunk: F) {
    let mut raw_buf = [0u8; 256];
    let mut pending: Vec<u8> = Vec::with_capacity(256);
    let mut last_delim_was_cr = false;

    loop {
        match reader.read(&mut raw_buf) {
            Ok(0) => break,
            Ok(n) => {
                for &b in &raw_buf[..n] {
                    if b == b'\r' || b == b'\n' {
                        if !pending.is_empty() {
                            let text = decode_output(&pending).trim().to_string();
                            pending.clear();
                            if !text.is_empty() {
                                if b == b'\r' || last_delim_was_cr {
                                    on_chunk(StreamChunk::Progress(text));
                                } else {
                                    on_chunk(StreamChunk::Line(text));
                                }
                            }
                        }
                        last_delim_was_cr = b == b'\r';
                    } else {
                        pending.push(b);
                    }
                }

                // MediaSDK 3.2.0 會輸出 `\rprocess = 42%` 並 flush（尾端沒有 \r 或 \n）；
                // 若目前 pending 已經構成完整進度片段，立即即時回報避免延遲。
                if !pending.is_empty() {
                    let preview = decode_output(&pending);
                    let trimmed = preview.trim();
                    if is_complete_inline_progress(trimmed) {
                        on_chunk(StreamChunk::Progress(trimmed.to_string()));
                        pending.clear();
                    }
                }
            }
            Err(_) => break,
        }
    }

    if !pending.is_empty() {
        let text = decode_output(&pending).trim().to_string();
        if !text.is_empty() {
            if last_delim_was_cr {
                on_chunk(StreamChunk::Progress(text));
            } else {
                on_chunk(StreamChunk::Line(text));
            }
        }
    }
}

/// 判斷尚未遇到換行符的緩衝文字是否已經是一個完整的即時進度輸出。
fn is_complete_inline_progress(text: &str) -> bool {
    if text.ends_with('%') && parse_sdk_progress(text).is_some() {
        return true;
    }
    if text.ends_with('x') && parse_ffmpeg_progress(text).is_some() {
        return true;
    }
    false
}

/// 解析 Insta360 MediaSDK 的進度輸出。
///
/// 支援格式：
/// - `process = 45%` / `process=45.5%`（MediaSDK 3.2.0 `main.cc` 標準輸出）
/// - `progress: 45; finished: 0`（MediaSDK 3.2.0 `cond.wait` 輸出）
/// - `progress = 45%` / `progress: 45%` / `stitch progress: 45%`
pub fn parse_sdk_progress(line: &str) -> Option<SdkProgress> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();

    // 1. `process = 45%` 或 `progress = 45%` 或 `progress: 45%`
    for key in ["process", "progress"] {
        if let Some(pos) = lower.find(key) {
            let after = &trimmed[pos + key.len()..];
            let rest = after.trim_start();
            let rest = rest
                .strip_prefix('=')
                .or_else(|| rest.strip_prefix(':'))
                .map(str::trim_start)?;
            let num_str: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if num_str.is_empty() {
                continue;
            }
            if let Ok(val) = num_str.parse::<f32>() {
                let tail = &rest[num_str.len()..];
                let looks_valid = tail.is_empty()
                    || tail.starts_with('%')
                    || tail.starts_with(';')
                    || tail.starts_with(char::is_whitespace);
                if looks_valid && (0.0..=100.0).contains(&val) {
                    return Some(SdkProgress {
                        percent: val.clamp(0.0, 100.0),
                    });
                }
            }
        }
    }

    None
}

/// 解析 Insta360 MediaSDK 的關鍵狀態行（非百分比但有助於細項預覽）。
pub fn parse_sdk_status_hint(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "start stitch" || lower.starts_with("start stitch") {
        return Some("Insta360 SDK 開始拼接...".to_string());
    }
    if lower == "end stitch" || lower.starts_with("end stitch") {
        return Some("Insta360 SDK 拼接完成，正在收尾...".to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[Export Summary]") {
        let clean = rest.trim();
        if !clean.is_empty() {
            return Some(format!("SDK 匯出摘要：{clean}"));
        }
    }
    None
}

/// 解析 FFmpeg `-stats` 輸出行。
///
/// 範例：
/// - `frame=  120 fps= 45.2 q=28.0 size=   12345KiB time=00:00:04.00 bitrate=25282.5kbits/s speed=1.50x`
/// - `size=  102400KiB time=00:01:23.45 bitrate=10050.2kbits/s speed=42.3x`
pub fn parse_ffmpeg_progress(line: &str) -> Option<FfmpegProgress> {
    let trimmed = line.trim();
    if !trimmed.contains("time=") && !trimmed.contains("frame=") {
        return None;
    }

    let frame = extract_kv_value(trimmed, "frame=")
        .and_then(|v| v.parse::<u64>().ok());
    let fps = extract_kv_value(trimmed, "fps=")
        .and_then(|v| v.parse::<f64>().ok());
    let time_secs = extract_kv_value(trimmed, "time=")
        .and_then(parse_ffmpeg_timestamp);
    let size_text = extract_kv_value(trimmed, "size=")
        .filter(|v| !v.eq_ignore_ascii_case("n/a"))
        .map(format_size_token);
    let bitrate_text = extract_kv_value(trimmed, "bitrate=")
        .filter(|v| !v.eq_ignore_ascii_case("n/a"))
        .map(str::to_string);
    let speed = extract_kv_value(trimmed, "speed=")
        .and_then(|v| v.trim_end_matches('x').parse::<f64>().ok());

    if frame.is_none() && time_secs.is_none() && speed.is_none() {
        return None;
    }

    Some(FfmpegProgress {
        frame,
        fps,
        time_secs,
        size_text,
        bitrate_text,
        speed,
    })
}

/// 從 `key=  value` 格式取出空白後的第一個 token。
fn extract_kv_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut search_from = 0;
    while let Some(rel) = line[search_from..].find(key) {
        let pos = search_from + rel;
        let boundary_ok = pos == 0
            || line[..pos]
                .chars()
                .next_back()
                .map(|c| c.is_whitespace())
                .unwrap_or(true);
        if boundary_ok {
            let after = line[pos + key.len()..].trim_start();
            let val = after.split_whitespace().next()?;
            return Some(val);
        }
        search_from = pos + key.len();
    }
    None
}

/// 解析 FFmpeg `HH:MM:SS.xx` 時間字串為秒數。
pub fn parse_ffmpeg_timestamp(token: &str) -> Option<f64> {
    let cleaned = token.trim();
    if cleaned.is_empty() || cleaned.eq_ignore_ascii_case("n/a") || cleaned.starts_with('-') {
        return None;
    }
    let mut parts = cleaned.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(h * 3600.0 + m * 60.0 + s)
}

fn format_size_token(token: &str) -> String {
    let lower = token.to_ascii_lowercase();
    if let Some(num) = lower
        .strip_suffix("kib")
        .or_else(|| lower.strip_suffix("kb"))
    {
        if let Ok(kb) = num.parse::<f64>() {
            if kb >= 1024.0 {
                return format!("{:.1} MB", kb / 1024.0);
            }
            return format!("{kb:.0} KB");
        }
    }
    token.to_string()
}

fn format_hms_short(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_insta360_sdk_progress_variants() {
        let p1 = parse_sdk_progress("process = 42%").unwrap();
        assert!((p1.percent - 42.0).abs() < 1e-4);
        assert_eq!(p1.format_detail(), "Insta360 SDK 42%");

        let p2 = parse_sdk_progress("progress: 75; finished: 0").unwrap();
        assert!((p2.percent - 75.0).abs() < 1e-4);

        let p3 = parse_sdk_progress("  stitch progress: 99.5% ").unwrap();
        assert!((p3.percent - 99.5).abs() < 1e-4);
        assert_eq!(p3.format_detail(), "Insta360 SDK 99.5%");

        assert!(parse_sdk_progress("SDK version: 3.2.0").is_none());
    }

    #[test]
    fn parses_ffmpeg_stats_line_and_calculates_fraction() {
        let line = "frame=  360 fps= 48.5 q=26.0 size=   25600KiB time=00:00:12.00 bitrate=17476.3kbits/s speed=1.62x";
        let p = parse_ffmpeg_progress(line).unwrap();
        assert_eq!(p.frame, Some(360));
        assert!((p.fps.unwrap() - 48.5).abs() < 1e-4);
        assert!((p.time_secs.unwrap() - 12.0).abs() < 1e-4);
        assert!((p.speed.unwrap() - 1.62).abs() < 1e-4);
        assert_eq!(p.size_text.as_deref(), Some("25.0 MB"));

        let frac = p.fraction(Some(30.0)).unwrap();
        assert!((frac - 0.40).abs() < 1e-4);
        let detail = p.format_detail(Some(30.0));
        assert!(detail.contains("FFmpeg 40%"));
        assert!(detail.contains("00:12 / 00:30"));
        assert!(detail.contains("48.5 fps"));
        assert!(detail.contains("1.62x"));
        assert!(detail.contains("25.0 MB"));
    }

    #[test]
    fn parses_ffmpeg_copy_stats_without_frame_or_fps() {
        let line = "size=  102400KiB time=00:01:30.00 bitrate=9320.1kbits/s speed=35.4x";
        let p = parse_ffmpeg_progress(line).unwrap();
        assert_eq!(p.frame, None);
        assert_eq!(p.fps, None);
        assert!((p.time_secs.unwrap() - 90.0).abs() < 1e-4);
        assert!((p.speed.unwrap() - 35.4).abs() < 1e-4);
        assert!((p.fraction(Some(180.0)).unwrap() - 0.5).abs() < 1e-4);
    }

    #[test]
    fn reads_cr_and_lf_stream_chunks_incrementally() {
        let stream = b"start stitch \n\rprocess = 10%\rprocess = 55%\rprocess = 100%\nend stitch \n";
        let mut chunks = Vec::new();
        read_stream_chunks(Cursor::new(stream), |c| chunks.push(c));

        assert!(chunks.contains(&StreamChunk::Line("start stitch".to_string())));
        assert!(chunks.contains(&StreamChunk::Progress("process = 10%".to_string())));
        assert!(chunks.contains(&StreamChunk::Progress("process = 55%".to_string())));
        assert!(chunks.contains(&StreamChunk::Progress("process = 100%".to_string())));
        assert!(chunks.contains(&StreamChunk::Line("end stitch".to_string())));
    }
}
