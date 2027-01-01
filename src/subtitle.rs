//! YouTube CC 字幕（`.srt`）生成模組（零外部依賴）。
//!
//! - 由於 Insta360 錄影無「暫停拍攝」選項，且檔名與 `creation_time` 皆為「開始錄影時間」，
//!   影片片段可直接依「開始拍攝時間 + 片段經過秒數」逐秒推算當下即時時間。
//! - 照片片段為定格畫面，整段停留期間顯示單條字幕（標註 `[照片]` 與拍攝當下時間）。
//! - 字幕第二行顯示相機種類、快門、光圈、ISO、焦距與解析度／幀率等可用詳細資訊。

use crate::merge::{TimelineItem, TimelineItemKind};
use crate::timeline::{
    format_item_shoot_time, format_unix_secs_in_offset, item_camera_name,
    resolve_item_duration_secs, resolve_item_start_unix_secs, TimezoneOption,
};
use std::fs;
use std::path::{Path, PathBuf};

/// 將秒數格式化為標準 SRT 時間碼（`HH:MM:SS,mmm`）。
pub fn format_srt_timestamp(secs: f64) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

/// 依素材之相機與拍攝資訊組合 CC 字幕第二行詳細文字。
///
/// 例如：
/// - 照片：`Insta360 X5 | f/2.0 | 1/100s | ISO 118 | 1.7mm`
/// - 影片：`Insta360 X5 | 5760x2880 30fps | 8-bit SDR`
pub fn format_camera_detail_line(item: &TimelineItem) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(cam) = item_camera_name(item) {
        parts.push(cam);
    }

    if let Some(ref info) = item.media_info {
        if let Some(ref fnum) = info.f_number {
            parts.push(fnum.clone());
        }
        if let Some(ref exp) = info.exposure_time {
            parts.push(exp.clone());
        }
        if let Some(iso) = info.iso {
            parts.push(format!("ISO {iso}"));
        }
        if let Some(ref focal) = info.focal_length {
            parts.push(focal.clone());
        }

        if item.kind == TimelineItemKind::Video {
            let mut video_spec = String::new();
            if let (Some(w), Some(h)) = (info.width, info.height) {
                video_spec.push_str(&format!("{w}x{h}"));
            }
            if let Some(fps) = info.fps {
                let fps_str = if (fps - fps.round()).abs() < 0.01 {
                    format!("{}fps", fps.round() as u32)
                } else {
                    format!("{fps:.2}fps")
                };
                if !video_spec.is_empty() {
                    video_spec.push(' ');
                }
                video_spec.push_str(&fps_str);
            }
            if !video_spec.is_empty() {
                parts.push(video_spec);
            }
            if info.is_hdr() {
                parts.push(if info.is_10bit() {
                    "10-bit HDR".to_string()
                } else {
                    "HDR".to_string()
                });
            }
        }
    }

    parts.join(" | ")
}

/// 依據已探測的時間軸素材清單產生 YouTube CC `.srt` 字幕內容，回傳 `(字幕條數, SRT 文字)`。
pub fn generate_youtube_cc_srt(
    items: &[TimelineItem],
    default_photo_duration_secs: f64,
    tz: TimezoneOption,
) -> (usize, String) {
    let offset_mins = tz.resolve_offset_minutes();
    let mut srt = String::new();
    let mut cue_index = 0usize;
    let mut cursor = 0.0f64;

    for item in items {
        let dur = resolve_item_duration_secs(item, default_photo_duration_secs);
        if dur <= 0.001 {
            continue;
        }
        let seg_start = cursor;
        let seg_end = cursor + dur;
        let detail = format_camera_detail_line(item);

        match item.kind {
            TimelineItemKind::Photo => {
                let time_label = format_item_shoot_time(item, tz);
                cue_index += 1;
                append_cue(
                    &mut srt,
                    cue_index,
                    seg_start,
                    seg_end,
                    &format!("[照片] {time_label}"),
                    &detail,
                );
            }
            TimelineItemKind::Video => {
                if let Some(base_unix) = resolve_item_start_unix_secs(item, offset_mins) {
                    // 每 1 秒推算一次當下真實時間，最後不足 1 秒的尾段精準對齊至 seg_end
                    let mut elapsed = 0usize;
                    while (elapsed as f64) < dur - 0.001 {
                        let cue_start = seg_start + elapsed as f64;
                        let cue_end = (cue_start + 1.0).min(seg_end);
                        if cue_end - cue_start < 0.01 {
                            break;
                        }
                        let current_time =
                            format_unix_secs_in_offset(base_unix + elapsed as i64, offset_mins);
                        cue_index += 1;
                        append_cue(&mut srt, cue_index, cue_start, cue_end, &current_time, &detail);
                        elapsed += 1;
                    }
                } else {
                    let fallback = format_item_shoot_time(item, tz);
                    cue_index += 1;
                    append_cue(&mut srt, cue_index, seg_start, seg_end, &fallback, &detail);
                }
            }
        }

        cursor = seg_end;
    }

    (cue_index, srt)
}

fn append_cue(
    out: &mut String,
    index: usize,
    start_secs: f64,
    end_secs: f64,
    line1: &str,
    line2: &str,
) {
    out.push_str(&format!(
        "{index}\n{} --> {}\n{line1}\n",
        format_srt_timestamp(start_secs),
        format_srt_timestamp(end_secs)
    ));
    if !line2.is_empty() {
        out.push_str(&format!("{line2}\n"));
    }
    out.push('\n');
}

/// 依合併輸出影片路徑推導預設 YouTube CC 字幕路徑（例如 `merged_360.mp4` → `merged_360_cc.srt`）。
pub fn default_cc_path_for_video(video_path: &Path) -> PathBuf {
    let stem = video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("merged_360");
    let file_name = format!("{stem}_cc.srt");
    match video_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(file_name),
        _ => PathBuf::from(file_name),
    }
}

/// 將 YouTube CC `.srt` 字幕寫入指定檔案（UTF-8 編碼）。
pub fn write_cc_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("無法建立字幕輸出目錄 {}: {e}", parent.display()))?;
        }
    }
    fs::write(path, content)
        .map_err(|e| format!("寫入 YouTube CC 字幕檔失敗（{}）：{e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::SourceMediaInfo;

    #[test]
    fn formats_srt_timestamps_accurately() {
        assert_eq!(format_srt_timestamp(0.0), "00:00:00,000");
        assert_eq!(format_srt_timestamp(5.25), "00:00:05,250");
        assert_eq!(format_srt_timestamp(3661.5), "01:01:01,500");
    }

    #[test]
    fn generates_realtime_video_cues_and_static_photo_cue() {
        let items = vec![
            TimelineItem {
                path: PathBuf::from("IMG_20270101_130900_00_034.jpg"),
                kind: TimelineItemKind::Photo,
                timestamp: Some("20270101_130900".to_string()),
                media_info: Some(SourceMediaInfo {
                    camera_model: Some("Insta360 X5".to_string()),
                    f_number: Some("f/2.0".to_string()),
                    exposure_time: Some("1/100s".to_string()),
                    iso: Some(118),
                    focal_length: Some("1.7mm".to_string()),
                    ..Default::default()
                }),
                photo_duration_override: Some(5.0),
            },
            TimelineItem {
                path: PathBuf::from("VID_20270101_143907_00_059.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_143907".to_string()),
                media_info: Some(SourceMediaInfo {
                    duration_secs: Some(2.4),
                    creation_time: Some("2027-01-01T06:39:07.000000Z".to_string()),
                    width: Some(5760),
                    height: Some(2880),
                    fps: Some(29.97),
                    camera_model: Some("Insta360 X5".to_string()),
                    ..Default::default()
                }),
                photo_duration_override: None,
            },
        ];

        let (count, srt) =
            generate_youtube_cc_srt(&items, 5.0, TimezoneOption::FixedOffsetMinutes(8 * 60));
        // 照片 1 條 + 影片 2.4 秒（0..1, 1..2, 2..2.4 共 3 條）= 4 條
        assert_eq!(count, 4);
        assert!(srt.contains("1\n00:00:00,000 --> 00:00:05,000\n[照片] 2027-01-01 13:09:00\nInsta360 X5 | f/2.0 | 1/100s | ISO 118 | 1.7mm\n"));
        assert!(srt.contains("2\n00:00:05,000 --> 00:00:06,000\n2027-01-01 14:39:07\nInsta360 X5 | 5760x2880 29.97fps\n"));
        assert!(srt.contains("3\n00:00:06,000 --> 00:00:07,000\n2027-01-01 14:39:08\n"));
        assert!(srt.contains("4\n00:00:07,000 --> 00:00:07,400\n2027-01-01 14:39:09\n"));
    }

    #[test]
    fn derives_default_cc_file_path() {
        assert_eq!(
            default_cc_path_for_video(Path::new("output/merged_360.mp4")),
            PathBuf::from("output/merged_360_cc.srt")
        );
    }
}
