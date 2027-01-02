//! 命令列介面解析與子指令分派。

use crate::config::AppConfig;
use crate::i18n::{self, t};
use crate::merge::{collect_timeline_items, run_timeline_merge, MergeOptions};
use crate::metadata::{check_exiftool_available, resolve_spatial_media_script};
use crate::pipeline::run_batch;
use crate::probe::check_ffprobe_available;
use crate::scanner::{detect_sd_camera_dirs, filter_by_time_range, is_ascii_path, scan_directory};
use crate::sdk::probe_sdk_capabilities;
use crate::staging::{clean_orphan_jobs, get_free_space_bytes};
use crate::subtitle::{generate_youtube_cc_srt, write_cc_file};
use crate::timeline::{
    parse_timezone_option, probe_and_generate_youtube_timeline, write_timeline_file, TimezoneOption,
};
use std::env;
use std::path::PathBuf;

pub fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let config_path_early = find_flag_value(&args, "--config")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("config.json"));
    let early_lang = find_flag_value(&args, "--lang").map(str::to_string).or_else(|| {
        AppConfig::load_or_default(&config_path_early)
            .ok()
            .map(|c| c.language)
    });
    i18n::init_language(early_lang.as_deref());

    if args.is_empty() {
        #[cfg(feature = "gui")]
        {
            return crate::gui::run_gui();
        }
        #[cfg(not(feature = "gui"))]
        {
            print_usage();
            return Ok(());
        }
    }
    if matches!(args[0].as_str(), "help" | "-h" | "--help") {
        print_usage();
        return Ok(());
    }

    let subcmd = args[0].as_str();
    let rest = &args[1..];
    let config_path = find_flag_value(rest, "--config")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("config.json"));

    match subcmd {
        "gui" => {
            #[cfg(feature = "gui")]
            {
                crate::gui::run_gui()
            }
            #[cfg(not(feature = "gui"))]
            {
                Err(t("cli.gui_disabled"))
            }
        }
        "init-config" => {
            let cfg = AppConfig::default();
            cfg.save(&config_path)?;
            println!("✅ 已建立預設設定檔：{}", config_path.display());
            Ok(())
        }
        "doctor" => {
            let cfg = AppConfig::load_or_default(&config_path)?;
            run_doctor(&cfg)
        }
        "scan" => {
            let inputs = find_all_flag_values(rest, "--input");
            let from = find_flag_value(rest, "--from");
            let to = find_flag_value(rest, "--to");
            run_scan(inputs, from, to)
        }
        "clean-tmp" => {
            let cfg = AppConfig::load_or_default(&config_path)?;
            let count = clean_orphan_jobs(&cfg.temp_root_dir)?;
            println!("🧹 已清理 {count} 個孤兒暫存資料夾（{}）", cfg.temp_root_dir.display());
            Ok(())
        }
        "stitch" => {
            let mut cfg = AppConfig::load_or_default(&config_path)?;
            let dry_run = rest.iter().any(|a| a == "--dry-run");
            let inputs = find_all_flag_values(rest, "--input");
            let from = find_flag_value(rest, "--from");
            let to = find_flag_value(rest, "--to");
            apply_stitch_cli_overrides(&mut cfg, rest);
            let sources = resolve_sources(inputs, from, to)?;
            if sources.is_empty() {
                println!("ℹ️ 找不到符合條件的 .insv / .insp 素材。");
                return Ok(());
            }
            run_batch(&cfg, &cfg.default_preset, &sources, dry_run)
        }
        "merge" => {
            let cfg = AppConfig::load_or_default(&config_path)?;
            let input_dir = find_flag_value(rest, "--input")
                .map(PathBuf::from)
                .unwrap_or_else(|| cfg.output_dir.clone());
            let output_path = find_flag_value(rest, "--output")
                .map(PathBuf::from)
                .unwrap_or_else(|| cfg.output_dir.join("merged_360.mp4"));
            let include_photos = rest.iter().any(|a| a == "--include-photos");
            let photo_duration_secs = find_flag_value(rest, "--photo-duration")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(5.0);
            let force_sdr = rest.iter().any(|a| a == "--force-sdr");
            let prefer_gpu = !rest.iter().any(|a| a == "--cpu-only");
            let dry_run = rest.iter().any(|a| a == "--dry-run");
            let export_youtube_timeline = !rest.iter().any(|a| a == "--no-timeline");
            let export_youtube_cc = !rest.iter().any(|a| a == "--no-cc");
            let timeline_timezone = match find_flag_value(rest, "--timezone") {
                Some(raw) => parse_timezone_option(raw)?,
                None => TimezoneOption::Auto,
            };
            let options = MergeOptions {
                input_dir,
                output_path,
                include_photos,
                photo_duration_secs,
                force_sdr,
                prefer_gpu,
                dry_run,
                custom_items: None,
                export_youtube_timeline,
                export_youtube_cc,
                timeline_timezone,
            };
            let report = run_timeline_merge(&cfg, &options, |msg| println!("{msg}"))?;
            let spherical_label = match report.has_spherical_metadata {
                Some(true) => "已具備 360° 球面標籤",
                Some(false) => "缺少球面標籤",
                None => "未驗證",
            };
            println!(
                "📊 合併摘要：共 {} 項（{} 支影片、{} 張照片）、完整轉碼 {} 段、僅音軌統一 {} 段｜編碼器：{}｜{}｜輸出：{}",
                report.item_count,
                report.video_count,
                report.photo_count,
                report.transcoded_count,
                report.audio_only_count,
                report.encoder_used.label(),
                spherical_label,
                report.output_path.display(),
            );
            if let Some(ref tl_path) = report.timeline_file_path {
                println!("🕒 YouTube 時間軸檔案：{}", tl_path.display());
            }
            if let Some(ref cc_path) = report.cc_file_path {
                println!("💬 YouTube CC 字幕檔：{}", cc_path.display());
            }
            if !report.skipped_missing.is_empty() {
                println!(
                    "⚠️ 合併時已自動略過 {} 個缺檔項目。",
                    report.skipped_missing.len()
                );
            }
            if !report.color_report.all_consistent {
                println!("⚠️ 色彩檢查提醒：偵測到 HDR/SDR 混剪，已自動套用色彩一致性處理。");
            }
            Ok(())
        }
        "timeline" => {
            let cfg = AppConfig::load_or_default(&config_path)?;
            let input_dir = find_flag_value(rest, "--input")
                .map(PathBuf::from)
                .unwrap_or_else(|| cfg.output_dir.clone());
            let include_photos = rest.iter().any(|a| a == "--include-photos");
            let photo_duration_secs = find_flag_value(rest, "--photo-duration")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(5.0);
            let tz = match find_flag_value(rest, "--timezone") {
                Some(raw) => parse_timezone_option(raw)?,
                None => TimezoneOption::Auto,
            };
            let mut items = collect_timeline_items(&input_dir, include_photos)?;
            if items.is_empty() {
                return Err(format!(
                    "找不到可建立時間軸的 .mp4{} 素材：{}",
                    if include_photos { " / .jpg / .jpeg / .png" } else { "" },
                    input_dir.display()
                ));
            }
            let (chapters, text) = probe_and_generate_youtube_timeline(
                &cfg.ffprobe_path,
                &mut items,
                photo_duration_secs,
                tz,
            );
            println!(
                "🕒 YouTube 說明欄時間軸（共 {} 段｜時區：{}）：\n{}",
                chapters.len(),
                tz.display_label(),
                text.trim_end()
            );
            if let Some(out_path) = find_flag_value(rest, "--output").map(PathBuf::from) {
                write_timeline_file(&out_path, &text)?;
                println!("✅ 已寫入時間軸檔案：{}", out_path.display());
            }
            if let Some(cc_path) = find_flag_value(rest, "--cc-output").map(PathBuf::from) {
                let (cue_count, srt) =
                    generate_youtube_cc_srt(&items, photo_duration_secs, tz);
                write_cc_file(&cc_path, &srt)?;
                println!(
                    "✅ 已寫入 YouTube CC 字幕檔（共 {cue_count} 條）：{}",
                    cc_path.display()
                );
            }
            Ok(())
        }
        other => Err(format!("未知的子指令：{other}（使用 `insv-stitch help` 查看說明）")),
    }
}

fn apply_stitch_cli_overrides(cfg: &mut AppConfig, rest: &[String]) {
    let p = &mut cfg.default_preset;
    if rest.iter().any(|a| a == "--debug") {
        p.enable_debug_log = true;
    }
    if let Some(level) = find_flag_value(rest, "--log-level") {
        p.log_level = Some(level.to_string());
    }
    if let Some(log_file) = find_flag_value(rest, "--log-file") {
        p.log_file = Some(PathBuf::from(log_file));
    }
    if rest.iter().any(|a| a == "--colorplus") {
        p.enable_colorplus = true;
    }
    if rest.iter().any(|a| a == "--coolingshell") {
        p.enable_coolingshell = true;
    }
    if let Some(acc) = find_flag_value(rest, "--accessory-type").and_then(|s| s.parse::<i32>().ok()) {
        p.camera_accessory_type = Some(acc);
    }
    if rest.iter().any(|a| a == "--disable-cuda") {
        p.disable_cuda = true;
    }
    if rest.iter().any(|a| a == "--soft-encode") {
        p.enable_soft_encode = true;
    }
    if rest.iter().any(|a| a == "--soft-decode") {
        p.enable_soft_decode = true;
    }
    if let Some(accel) = find_flag_value(rest, "--accel") {
        p.image_processing_accel = accel.to_string();
    }
    if let Some(img_type) = find_flag_value(rest, "--image-type") {
        p.image_type = img_type.to_string();
    }
    if let Some(seq_dir) = find_flag_value(rest, "--image-sequence-dir") {
        p.image_sequence_dir = Some(PathBuf::from(seq_dir));
    }
    if let Some(frame_idx) = find_flag_value(rest, "--export-frame-index") {
        p.export_frame_index = Some(frame_idx.to_string());
    }
}

fn find_flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut iter = args.iter();
    while let Some(item) = iter.next() {
        if item == flag {
            return iter.next().map(|s| s.as_str());
        }
    }
    None
}

fn find_all_flag_values(args: &[String], flag: &str) -> Vec<PathBuf> {
    let mut values = Vec::new();
    let mut iter = args.iter();
    while let Some(item) = iter.next() {
        if item == flag {
            if let Some(val) = iter.next() {
                values.push(PathBuf::from(val));
            }
        }
    }
    values
}

fn resolve_sources(
    inputs: Vec<PathBuf>,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let mut all = Vec::new();
    if !inputs.is_empty() {
        for path in inputs {
            all.extend(scan_directory(&path)?);
        }
    } else {
        let sd_dirs = detect_sd_camera_dirs();
        if sd_dirs.is_empty() {
            return Err("未指定 `--input`，且未自動偵測到任何記憶卡 `DCIM\\Camera01` 目錄。".to_string());
        }
        for dir in sd_dirs {
            println!("🔎 偵測到記憶卡目錄：{}", dir.display());
            all.extend(scan_directory(&dir)?);
        }
    }
    all.sort();
    all.dedup();
    filter_by_time_range(all, from, to)
}

fn run_scan(inputs: Vec<PathBuf>, from: Option<&str>, to: Option<&str>) -> Result<(), String> {
    let sources = resolve_sources(inputs, from, to)?;
    println!("找到 {} 個素材：", sources.len());
    for path in sources {
        let mode = if is_ascii_path(&path) {
            "ASCII 直讀"
        } else {
            "中文路徑 (hard_link)"
        };
        println!("  - [{}] {}", mode, path.display());
    }
    Ok(())
}

/// 供 CLI 與 GUI 共用之環境健檢文字報告。
pub fn collect_doctor_lines(cfg: &AppConfig) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!(
        "🩺 insv-stitch 環境健檢（{} / {}）",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    lines.push(format!(
        "  - {}: {} ({})",
        t("cli.lang_label"),
        i18n::current_language().code(),
        cfg.language
    ));
    let sdk_ok = cfg.sdk_exe_path.exists();
    lines.push(format!(
        "  - MediaSDK 執行檔: {} ({})",
        if sdk_ok { "✅ 存在" } else { "⚠️ 尚未找到" },
        cfg.sdk_exe_path.display()
    ));
    if sdk_ok {
        match probe_sdk_capabilities(&cfg.sdk_exe_path) {
            Ok(caps) => {
                lines.push(format!(
                    "  - SDK 指令 `-enable_10bit`: {}",
                    if caps.supports_10bit { "✅ 支援" } else { "⚠️ 不支援（維持 8-bit）" }
                ));
                lines.push(format!(
                    "  - SDK 硬體加速 (CUDA/NVENC/NVDEC): CUDA 控制={}｜硬體編碼切換={}｜硬體解碼切換={}｜影像加速={}",
                    if caps.supports_cuda_control { "✅ 預設開啟" } else { "ℹ️ 未列出" },
                    if caps.supports_soft_encode_toggle { "✅ 預設硬體" } else { "ℹ️ 未列出" },
                    if caps.supports_soft_decode_toggle { "✅ 預設硬體" } else { "ℹ️ 未列出" },
                    if caps.supports_image_processing_accel { "✅ 支援 auto" } else { "ℹ️ 未列出" },
                ));
                lines.push(format!(
                    "  - SDK 進階功能: 除錯日誌={}｜ColorPlus={}｜散熱殼={}｜配件補償={}｜影格序列={}｜進階調色={}",
                    if caps.supports_debug_flags { "✅" } else { "ℹ️" },
                    if caps.supports_colorplus { "✅" } else { "ℹ️" },
                    if caps.supports_coolingshell { "✅" } else { "ℹ️" },
                    if caps.supports_accessory_type { "✅" } else { "ℹ️" },
                    if caps.supports_image_sequence { "✅" } else { "ℹ️" },
                    if caps.supports_color_grading { "✅" } else { "ℹ️" },
                ));
                lines.push(format!(
                    "  - SDK HDR 旗標: {}",
                    caps.hdr_flag
                        .as_deref()
                        .map(|f| format!("✅ 支援 ({f})"))
                        .unwrap_or_else(|| "ℹ️ 無獨立 HDR 旗標（由 SDK 依素材自動辨識）".to_string())
                ));
                lines.push(format!(
                    "  - SDK Dolby Vision 旗標: {}",
                    caps.dolby_vision_flag
                        .as_deref()
                        .map(|f| format!("✅ 支援 ({f})"))
                        .unwrap_or_else(|| {
                            if cfg!(target_os = "macos") {
                                "⚠️ 目前 macOS SDK 未提供 Dolby Vision 指令旗標".to_string()
                            } else {
                                "⚠️ 無法執行（僅支援 macOS M 系列 SDK）".to_string()
                            }
                        })
                ));
            }
            Err(err) => lines.push(format!("  - SDK 指令驗證: ⚠️ {err}")),
        }
    }
    let model_ok = cfg.model_root_dir.exists();
    lines.push(format!(
        "  - models 目錄: {} ({})",
        if model_ok { "✅ 存在" } else { "⚠️ 尚未找到" },
        cfg.model_root_dir.display()
    ));
    match check_ffprobe_available(&cfg.ffprobe_path) {
        Ok(ver) => lines.push(format!("  - ffprobe: ✅ {ver}")),
        Err(err) => lines.push(format!("  - ffprobe: ⚠️ {err}")),
    }
    match check_exiftool_available(&cfg.exiftool_path) {
        Ok(ver) => lines.push(format!("  - ExifTool: ✅ {ver}")),
        Err(err) => lines.push(format!("  - ExifTool: ⚠️ {err}")),
    }
    match resolve_spatial_media_script(cfg.spatial_media_path.as_deref()) {
        Some(p) => lines.push(format!("  - spatial-media: ✅ 存在 ({})（內建純 Rust 注入器隨時待命）", p.display())),
        None => lines.push("  - spatial-media: ✅ 將使用內建純 Rust 360° 球面標籤注入器（免 Python）".to_string()),
    }
    let tmp_ascii = is_ascii_path(&cfg.temp_root_dir);
    lines.push(format!(
        "  - 暫存根目錄: {} ({})",
        if tmp_ascii { "✅ 純 ASCII" } else { "❌ 非純 ASCII" },
        cfg.temp_root_dir.display()
    ));
    if let Some(free) = get_free_space_bytes(&cfg.temp_root_dir) {
        let gb = free as f64 / (1024.0 * 1024.0 * 1024.0);
        lines.push(format!("  - 暫存磁碟可用空間: {gb:.1} GiB"));
    }
    lines
}

fn run_doctor(cfg: &AppConfig) -> Result<(), String> {
    for line in collect_doctor_lines(cfg) {
        println!("{line}");
    }
    Ok(())
}

fn app_version() -> &'static str {
    match option_env!("APP_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

fn print_usage() {
    println!(
        "insv-stitch {} — {}",
        app_version(),
        t("cli.description")
    );
    println!();
    println!("{}", t("cli.usage_header"));
    #[cfg(feature = "gui")]
    println!("  insv-stitch [gui]                                Start desktop GUI (default for GUI build)");
    println!("  insv-stitch init-config [--config config.json]   Create default config file");
    println!("  insv-stitch doctor [--config config.json]        Check SDK, ffprobe, and temp paths");
    println!("  insv-stitch scan [--input <path>...] [--from <time>] [--to <time>]");
    println!("  insv-stitch stitch [--input <path>...] [--from <time>] [--to <time>] [--dry-run]");
    println!("                     [--lang auto|en|zh-TW|ja]");
    println!("                     [--debug] [--log-level <level>] [--log-file <path>]");
    println!("                     [--colorplus] [--coolingshell] [--accessory-type <N>]");
    println!("                     [--disable-cuda] [--soft-encode] [--soft-decode] [--accel auto|cpu]");
    println!("                     [--image-type jpg|png] [--image-sequence-dir <dir>] [--export-frame-index <range>]");
    println!("  insv-stitch merge [--input <dir>] [--output <merged.mp4>] [--include-photos] [--photo-duration <sec>] [--force-sdr] [--cpu-only] [--timezone <auto|+08:00>] [--no-timeline] [--no-cc] [--dry-run]");
    println!("  insv-stitch timeline [--input <dir>] [--output <timeline.txt>] [--cc-output <cc.srt>] [--include-photos] [--photo-duration <sec>] [--timezone <auto|+08:00>]");
    println!("  insv-stitch clean-tmp [--config config.json]     Clean orphan temp folders");
}
