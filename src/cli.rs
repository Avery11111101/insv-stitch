//! 命令列介面解析與子指令分派。

use crate::config::AppConfig;
use crate::pipeline::run_batch;
use crate::probe::check_ffprobe_available;
use crate::scanner::{detect_sd_camera_dirs, is_ascii_path, scan_directory};
use crate::staging::{clean_orphan_jobs, get_free_space_bytes};
use std::env;
use std::path::PathBuf;

pub fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "help" | "-h" | "--help") {
        print_usage();
        return Ok(());
    }

    let subcmd = args[0].as_str();
    let rest = &args[1..];
    let config_path = find_flag_value(rest, "--config")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("config.json"));

    match subcmd {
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
            let input = find_flag_value(rest, "--input").map(PathBuf::from);
            run_scan(input)
        }
        "clean-tmp" => {
            let cfg = AppConfig::load_or_default(&config_path)?;
            let count = clean_orphan_jobs(&cfg.temp_root_dir)?;
            println!("🧹 已清理 {count} 個孤兒暫存資料夾（{}）", cfg.temp_root_dir.display());
            Ok(())
        }
        "stitch" => {
            let cfg = AppConfig::load_or_default(&config_path)?;
            let dry_run = rest.iter().any(|a| a == "--dry-run");
            let input = find_flag_value(rest, "--input").map(PathBuf::from);
            let sources = resolve_sources(input)?;
            if sources.is_empty() {
                println!("ℹ️ 找不到任何 .insv / .insp 素材。");
                return Ok(());
            }
            run_batch(&cfg, &cfg.default_preset, &sources, dry_run)
        }
        other => Err(format!("未知的子指令：{other}（使用 `insv-stitch help` 查看說明）")),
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

fn resolve_sources(input: Option<PathBuf>) -> Result<Vec<PathBuf>, String> {
    if let Some(path) = input {
        return scan_directory(&path);
    }
    let sd_dirs = detect_sd_camera_dirs();
    if sd_dirs.is_empty() {
        return Err("未指定 `--input`，且未自動偵測到任何記憶卡 `DCIM\\Camera01` 目錄。".to_string());
    }
    let mut all = Vec::new();
    for dir in sd_dirs {
        println!("🔎 偵測到記憶卡目錄：{}", dir.display());
        all.extend(scan_directory(&dir)?);
    }
    Ok(all)
}

fn run_scan(input: Option<PathBuf>) -> Result<(), String> {
    let sources = resolve_sources(input)?;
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

fn run_doctor(cfg: &AppConfig) -> Result<(), String> {
    println!("🩺 insv-stitch 環境健檢");
    let sdk_ok = cfg.sdk_exe_path.exists();
    println!(
        "  - MediaSDKTest.exe: {} ({})",
        if sdk_ok { "✅ 存在" } else { "⚠️ 尚未找到" },
        cfg.sdk_exe_path.display()
    );
    let model_ok = cfg.model_root_dir.exists();
    println!(
        "  - models 目錄: {} ({})",
        if model_ok { "✅ 存在" } else { "⚠️ 尚未找到" },
        cfg.model_root_dir.display()
    );
    match check_ffprobe_available(&cfg.ffprobe_path) {
        Ok(ver) => println!("  - ffprobe: ✅ {ver}"),
        Err(err) => println!("  - ffprobe: ⚠️ {err}"),
    }
    let tmp_ascii = is_ascii_path(&cfg.temp_root_dir);
    println!(
        "  - 暫存根目錄: {} ({})",
        if tmp_ascii { "✅ 純 ASCII" } else { "❌ 非純 ASCII" },
        cfg.temp_root_dir.display()
    );
    if let Some(free) = get_free_space_bytes(&cfg.temp_root_dir) {
        let gb = free as f64 / (1024.0 * 1024.0 * 1024.0);
        println!("  - 暫存磁碟可用空間: {gb:.1} GiB");
    }
    Ok(())
}

fn print_usage() {
    println!("insv-stitch 0.1.0 — Insta360 自動拼接單一 MP4 工具（雛形）");
    println!();
    println!("用法：");
    println!("  insv-stitch init-config [--config config.json]   產生預設設定檔");
    println!("  insv-stitch doctor [--config config.json]        檢查 SDK、ffprobe 與暫存路徑");
    println!("  insv-stitch scan [--input <路徑>]                掃描 .insv/.insp（省略則自動找 SD 卡）");
    println!("  insv-stitch stitch [--input <路徑>] [--dry-run]  執行轉檔（--dry-run 僅預覽命令）");
    println!("  insv-stitch clean-tmp [--config config.json]     清理孤兒暫存資料夾");
}
