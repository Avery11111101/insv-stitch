//! 影片時間軸與封包健康度驗證模組。
//!
//! 負責於單檔拼接與多檔時間軸合併後，透過 `ffprobe` 串流掃描視訊封包的
//! PTS / DTS / Duration 與影音時長一致性，主動攔截因 `time_base` 錯位、
//! 容器損毀或 `concat -c copy` 不相容導致的畫面凍結（巨型影格時長）與時間戳斷裂。

use crate::probe::{probe_source_media, resolve_tool_path};
use crate::process_util::command_no_window;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;

/// 單幀異常凍結／時間戳跳空之警戒門檻（秒）。
pub const MAX_HEALTHY_FRAME_DURATION_SECS: f64 = 1.0;
/// DTS 倒退容忍值（秒），避免浮點精度誤差誤判。
const DTS_REGRESSION_TOLERANCE_SECS: f64 = 0.005;
/// 視訊與音訊總時長允許之最大落差（秒）。
const MAX_AV_DURATION_DIFF_SECS: f64 = 3.0;

/// 影片時間軸健康度驗證結果。
#[derive(Debug, Clone)]
pub struct TimelineHealthReport {
    pub is_healthy: bool,
    pub video_packets: usize,
    #[allow(dead_code)]
    pub video_duration_secs: Option<f64>,
    #[allow(dead_code)]
    pub audio_duration_secs: Option<f64>,
    pub max_frame_duration_secs: f64,
    pub max_dts_gap_secs: f64,
    #[allow(dead_code)]
    pub dts_regression_count: usize,
    pub issues: Vec<String>,
}

impl TimelineHealthReport {
    /// 產出精簡可讀的健康度摘要文字。
    pub fn summary(&self) -> String {
        if self.is_healthy {
            format!(
                "共 {} 幀｜最大幀間隔 {:.3}s｜DTS 連續正常",
                self.video_packets,
                self.max_frame_duration_secs.max(self.max_dts_gap_secs)
            )
        } else {
            self.issues.join("；")
        }
    }
}

/// 逐行累加封包指標的狀態機（串流解析用，記憶體固定 O(1)）。
#[derive(Default)]
struct PacketScanAccumulator {
    video_packets: usize,
    prev_dts: Option<f64>,
    max_frame_duration_secs: f64,
    max_dts_gap_secs: f64,
    dts_regression_count: usize,
    first_freeze_info: Option<(usize, f64, f64)>, // (pkt_idx, at_secs, dur_secs)
    first_gap_info: Option<(usize, f64, f64)>,    // (pkt_idx, from_secs, gap_secs)
}

impl PacketScanAccumulator {
    fn feed_csv_line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut parts = trimmed.split(',');
        let pts = parts.next().and_then(parse_opt_f64);
        let dts = parts.next().and_then(parse_opt_f64);
        let dur = parts.next().and_then(parse_opt_f64);

        self.video_packets += 1;
        let ts = dts.or(pts);

        if let Some(d) = dur {
            if d > self.max_frame_duration_secs {
                self.max_frame_duration_secs = d;
            }
            if d > MAX_HEALTHY_FRAME_DURATION_SECS && self.first_freeze_info.is_none() {
                self.first_freeze_info = Some((self.video_packets, ts.unwrap_or(0.0), d));
            }
        }

        if let (Some(prev), Some(curr)) = (self.prev_dts, dts) {
            let delta = curr - prev;
            if delta > self.max_dts_gap_secs {
                self.max_dts_gap_secs = delta;
            }
            if delta > MAX_HEALTHY_FRAME_DURATION_SECS && self.first_gap_info.is_none() {
                self.first_gap_info = Some((self.video_packets, prev, delta));
            }
            if delta < -DTS_REGRESSION_TOLERANCE_SECS {
                self.dts_regression_count += 1;
            }
        }

        if dts.is_some() {
            self.prev_dts = dts;
        }
    }

    fn finalize(
        self,
        expected_duration_secs: Option<f64>,
        video_duration_secs: Option<f64>,
        audio_duration_secs: Option<f64>,
    ) -> TimelineHealthReport {
        let mut issues = Vec::new();

        if self.video_packets == 0 {
            issues.push("未偵測到任何有效視訊封包".to_string());
        }
        if let Some((pkt, at, dur)) = self.first_freeze_info {
            issues.push(format!(
                "偵測到異常凍結幀（第 {pkt} 幀 @ {at:.2}s，單幀停留 {dur:.2}s）"
            ));
        }
        if let Some((pkt, from, gap)) = self.first_gap_info {
            issues.push(format!(
                "偵測到時間戳跳空（第 {pkt} 幀 @ {from:.2}s，跳空 {gap:.2}s）"
            ));
        }
        if self.dts_regression_count > 0 {
            issues.push(format!(
                "偵測到 {} 次 DTS 時間戳倒退",
                self.dts_regression_count
            ));
        }
        if let (Some(vd), Some(ad)) = (video_duration_secs, audio_duration_secs) {
            let diff = (vd - ad).abs();
            if diff > MAX_AV_DURATION_DIFF_SECS {
                issues.push(format!(
                    "影音時長嚴重落差（視訊 {vd:.1}s vs 音訊 {ad:.1}s，相差 {diff:.1}s）"
                ));
            }
        }
        if let (Some(exp), Some(actual)) = (expected_duration_secs, video_duration_secs) {
            if exp > 1.0 {
                let tolerance = (exp * 0.05).max(5.0);
                let diff = (actual - exp).abs();
                if diff > tolerance {
                    issues.push(format!(
                        "輸出總時長與預期不符（預期 {exp:.1}s，實際 {actual:.1}s，誤差 {diff:.1}s）"
                    ));
                }
            }
        }

        TimelineHealthReport {
            is_healthy: issues.is_empty(),
            video_packets: self.video_packets,
            video_duration_secs,
            audio_duration_secs,
            max_frame_duration_secs: self.max_frame_duration_secs,
            max_dts_gap_secs: self.max_dts_gap_secs,
            dts_regression_count: self.dts_regression_count,
            issues,
        }
    }
}

fn parse_opt_f64(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("N/A") {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// 解析 `ffprobe` 輸出的視訊封包 CSV（供離線單元測試與驗證邏輯共用）。
#[cfg(test)]
pub fn analyze_video_packet_csv(
    csv: &str,
    expected_duration_secs: Option<f64>,
    video_duration_secs: Option<f64>,
    audio_duration_secs: Option<f64>,
) -> TimelineHealthReport {
    let mut acc = PacketScanAccumulator::default();
    for line in csv.lines() {
        acc.feed_csv_line(line);
    }
    acc.finalize(expected_duration_secs, video_duration_secs, audio_duration_secs)
}

/// 透過 `ffprobe` 驗證輸出 MP4 的視訊封包時間軸健康度（串流讀取，支援大檔且低記憶體佔用）。
pub fn verify_video_timeline_integrity(
    ffprobe_bin: &str,
    media_path: &Path,
    expected_duration_secs: Option<f64>,
) -> Result<TimelineHealthReport, String> {
    let info = probe_source_media(ffprobe_bin, media_path)?;
    if info.width.unwrap_or(0) == 0 || info.height.unwrap_or(0) == 0 {
        return Err("輸出影片缺少有效視訊解析度資訊".to_string());
    }
    let video_dur = info.video_duration_secs.or(info.duration_secs);
    let audio_dur = info.audio_duration_secs;

    let resolved = resolve_tool_path(ffprobe_bin);
    let mut child = command_no_window(&resolved)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time,dts_time,duration_time",
            "-of",
            "csv=p=0",
        ])
        .arg(media_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("啟動 ffprobe 時間軸驗證失敗：{e}"))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "無法取得 ffprobe 標準輸出".to_string())?;
    let mut acc = PacketScanAccumulator::default();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("讀取 ffprobe 封包資料失敗：{e}"))?;
        if n == 0 {
            break;
        }
        acc.feed_csv_line(&line);
    }

    let status = child
        .wait()
        .map_err(|e| format!("等待 ffprobe 時間軸驗證結束失敗：{e}"))?;
    if !status.success() {
        return Err(format!("ffprobe 封包時間軸掃描回傳非零結束碼（{status}）"));
    }

    Ok(acc.finalize(expected_duration_secs, video_dur, audio_dur))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_healthy_constant_fps_packet_stream() {
        let csv = "\
0.000000,0.000000,0.033367
0.033367,0.033367,0.033367
0.066733,0.066733,0.033367
0.100100,0.100100,0.033367
";
        let report = analyze_video_packet_csv(csv, Some(10.0), Some(10.0), Some(10.02));
        assert!(report.is_healthy, "預期健康，實際問題：{:?}", report.issues);
        assert_eq!(report.video_packets, 4);
        assert_eq!(report.dts_regression_count, 0);
    }

    #[test]
    fn catches_timescale_mismatch_freeze_and_dts_jump() {
        // 模擬本案實際發生的 1/30000 與 1/90000 混拼災難
        let csv = "\
35.022967,35.022967,0.033367
35.056333,35.056333,69.869800
105.226433,104.926133,0.100100
";
        let report = analyze_video_packet_csv(csv, Some(120.0), Some(120.0), Some(120.0));
        assert!(!report.is_healthy);
        assert!(report.max_frame_duration_secs > 69.0);
        assert!(report.max_dts_gap_secs > 69.0);
        assert!(report.issues.iter().any(|s| s.contains("異常凍結幀")));
        assert!(report.issues.iter().any(|s| s.contains("時間戳跳空")));
    }

    #[test]
    fn catches_dts_regression_and_av_duration_mismatch() {
        let csv = "\
1.000,1.000,0.033
1.033,0.900,0.033
";
        let report = analyze_video_packet_csv(csv, Some(60.0), Some(60.0), Some(45.0));
        assert!(!report.is_healthy);
        assert_eq!(report.dts_regression_count, 1);
        assert!(report.issues.iter().any(|s| s.contains("DTS 時間戳倒退")));
        assert!(report.issues.iter().any(|s| s.contains("影音時長嚴重落差")));
    }
}
