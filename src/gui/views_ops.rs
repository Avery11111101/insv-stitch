//! GUI 各功能頁籤視圖實作。

use super::dialog::{PickerKind, PickerTarget};
use super::tooltips as tip;
use super::{InsvStitchApp, WorkerMessage};
use crate::cli::collect_doctor_lines;
use crate::config::{AppConfig, HdrMode, StitchType};
use crate::merge::{run_timeline_merge, MergeOptions};
use crate::pipeline::run_batch;
use crate::scanner::{detect_sd_camera_dirs, filter_by_time_range, is_ascii_path, scan_directory};
use crate::staging::clean_orphan_jobs;
use eframe::egui;
use std::path::PathBuf;

pub(crate) fn show_doctor_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("環境健檢與暫存管理");
    ui.label("檢查 MediaSDK 執行檔、10-bit / HDR / Dolby Vision 旗標、ffprobe、ExifTool、spatial-media 與暫存磁碟空間。");
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if ui
            .add_enabled(!app.busy, egui::Button::new("🔄 執行環境健檢"))
            .on_hover_text(tip::TIP_RUN_DOCTOR)
            .clicked()
        {
            let cfg = app.config.clone();
            app.spawn_task("環境健檢", move |tx| {
                let lines = collect_doctor_lines(&cfg);
                let _ = tx.send(WorkerMessage::DoctorLines(lines));
                Ok("環境健檢完成".to_string())
            });
        }
        if ui
            .add_enabled(!app.busy, egui::Button::new("🧹 清理孤兒暫存"))
            .on_hover_text(tip::TIP_CLEAN_TMP)
            .clicked()
        {
            let temp_root = app.config.temp_root_dir.clone();
            app.spawn_task("清理孤兒暫存資料夾", move |_tx| {
                let count = clean_orphan_jobs(&temp_root)?;
                Ok(format!(
                    "已清理 {count} 個孤兒暫存資料夾（{}）",
                    temp_root.display()
                ))
            });
        }
    });

    ui.add_space(10.0);
    if app.doctor_lines.is_empty() {
        ui.label("尚未執行健檢，請點擊上方「執行環境健檢」。");
    } else {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            for line in &app.doctor_lines {
                ui.label(line);
            }
        });
    }
}

pub(crate) fn show_stitch_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("素材掃描與批次轉檔");
    ui.label("留空來源路徑會自動偵測 SD 卡的 DCIM\\Camera01；亦可點擊右側按鈕瀏覽資料夾或單一檔案。");
    ui.add_space(8.0);

    let field_w = (ui.available_width() - 340.0).max(160.0);
    egui::Grid::new("stitch_grid")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("來源路徑（選填）：").on_hover_text(tip::TIP_SCAN_INPUT);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.scan_input)
                        .desired_width(field_w)
                        .hint_text("例如 E:\\DCIM\\Camera01 或單一 .insv / .insp"),
                )
                .on_hover_text(tip::TIP_SCAN_INPUT);
                if ui
                    .add_enabled(!app.busy, egui::Button::new("資料夾..."))
                    .on_hover_text("開啟資料夾瀏覽視窗，選擇存放 .insv / .insp 的來源目錄")
                    .clicked()
                {
                    app.spawn_picker(
                        PickerTarget::ScanSource,
                        PickerKind::Folder {
                            title: "選擇素材來源資料夾",
                        },
                    );
                }
                if ui
                    .add_enabled(!app.busy, egui::Button::new("檔案..."))
                    .on_hover_text("開啟檔案瀏覽視窗，選擇單一 .insv / .insp 素材")
                    .clicked()
                {
                    app.spawn_picker(
                        PickerTarget::ScanSource,
                        PickerKind::OpenFile {
                            title: "選擇單一 Insta360 素材",
                            win_filter: "Insta360 素材 (*.insv;*.insp)|*.insv;*.insp|所有檔案 (*.*)|*.*",
                        },
                    );
                }
            });
            ui.end_row();

            ui.label("起始時間（--from）：").on_hover_text(tip::TIP_FILTER_FROM);
            ui.add(
                egui::TextEdit::singleline(&mut app.filter_from)
                    .desired_width(240.0)
                    .hint_text("例如 2027-01-01 13:00"),
            )
            .on_hover_text(tip::TIP_FILTER_FROM);
            ui.end_row();

            ui.label("結束時間（--to）：").on_hover_text(tip::TIP_FILTER_TO);
            ui.add(
                egui::TextEdit::singleline(&mut app.filter_to)
                    .desired_width(240.0)
                    .hint_text("例如 2027-01-01 15:00"),
            )
            .on_hover_text(tip::TIP_FILTER_TO);
            ui.end_row();
        });

    ui.checkbox(&mut app.stitch_dry_run, "僅預覽命令列（--dry-run，不實際執行轉檔）")
        .on_hover_text(tip::TIP_STITCH_DRY_RUN);
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if ui
            .add_enabled(!app.busy, egui::Button::new("🔎 掃描素材"))
            .on_hover_text(tip::TIP_SCAN_BTN)
            .clicked()
        {
            let input_str = app.scan_input.trim().to_string();
            let from = non_empty_opt(&app.filter_from);
            let to = non_empty_opt(&app.filter_to);
            app.spawn_task("掃描素材", move |tx| {
                let files = collect_sources_for_gui(input_str, from.as_deref(), to.as_deref())?;
                let count = files.len();
                let _ = tx.send(WorkerMessage::ScannedFiles(files));
                Ok(format!("掃描完成，共找到 {count} 個素材"))
            });
        }
        if ui
            .add_enabled(!app.busy, egui::Button::new("🚀 開始轉檔"))
            .on_hover_text(tip::TIP_START_STITCH)
            .clicked()
        {
            let cfg = app.config.clone();
            let input_str = app.scan_input.trim().to_string();
            let from = non_empty_opt(&app.filter_from);
            let to = non_empty_opt(&app.filter_to);
            let dry_run = app.stitch_dry_run;
            app.spawn_task(
                if dry_run { "轉檔預覽 (dry-run)" } else { "批次轉檔" },
                move |tx| {
                    let files = collect_sources_for_gui(input_str, from.as_deref(), to.as_deref())?;
                    if files.is_empty() {
                        return Ok("找不到符合條件的 .insv / .insp 素材。".to_string());
                    }
                    let _ = tx.send(WorkerMessage::ScannedFiles(files.clone()));
                    run_batch(&cfg, &cfg.default_preset, &files, dry_run)?;
                    Ok(if dry_run {
                        format!(
                            "已完成 {} 筆素材的 dry-run 預覽",
                            files.len()
                        )
                    } else {
                        format!("已完成 {} 筆素材的批次轉檔", files.len())
                    })
                },
            );
        }
    });

    ui.add_space(10.0);
    ui.strong(format!("掃描結果（{} 筆）", app.scanned_files.len()));
    egui::Frame::group(ui.style()).show(ui, |ui| {
        if app.scanned_files.is_empty() {
            ui.label("尚無掃描資料。");
        } else {
            for p in &app.scanned_files {
                let mode = if is_ascii_path(p) {
                    "ASCII 直讀"
                } else {
                    "中文路徑 hard_link"
                };
                ui.label(format!("[{mode}] {}", p.display()));
            }
        }
    });
}

pub(crate) fn show_merge_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("多檔時間軸合併單一 YouTube 360° MP4");
    ui.label("自動依拍攝時間排序合併、檢查 HDR/SDR 色彩一致性、對不一致規格轉碼（GPU 優先 / CPU 回退），並補寫 360° 球面標籤。");
    ui.add_space(8.0);

    let field_w = (ui.available_width() - 260.0).max(160.0);
    let mut pick_req: Option<(PickerTarget, PickerKind)> = None;
    egui::Grid::new("merge_grid")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("合併來源目錄：").on_hover_text(tip::TIP_MERGE_INPUT_DIR);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.merge_input_dir).desired_width(field_w),
                )
                .on_hover_text(tip::TIP_MERGE_INPUT_DIR);
                if ui
                    .add_enabled(!app.busy, egui::Button::new("瀏覽..."))
                    .on_hover_text("開啟資料夾瀏覽視窗，選擇要合併的影片目錄")
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::MergeInputDir,
                        PickerKind::Folder {
                            title: "選擇要合併的素材目錄",
                        },
                    ));
                }
            });
            ui.end_row();

            ui.label("輸出 MP4 路徑：").on_hover_text(tip::TIP_MERGE_OUTPUT_PATH);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.merge_output_path).desired_width(field_w),
                )
                .on_hover_text(tip::TIP_MERGE_OUTPUT_PATH);
                if ui
                    .add_enabled(!app.busy, egui::Button::new("瀏覽..."))
                    .on_hover_text("選擇合併後 MP4 的儲存位置與檔名")
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::MergeOutputFile,
                        PickerKind::SaveFile {
                            title: "選擇合併輸出 MP4 檔案",
                            win_filter: "MP4 影片 (*.mp4)|*.mp4|所有檔案 (*.*)|*.*",
                            default_name: "merged_360.mp4",
                        },
                    ));
                }
            });
            ui.end_row();
        });
    if let Some((target, kind)) = pick_req {
        app.spawn_picker(target, kind);
    }

    ui.checkbox(
        &mut app.merge_include_photos,
        "將目錄內 360° 照片（.jpg）依拍攝時間插播至影片",
    )
    .on_hover_text(tip::TIP_MERGE_INCLUDE_PHOTOS);
    if app.merge_include_photos {
        ui.horizontal(|ui| {
            ui.label("每張照片停留秒數：")
                .on_hover_text(tip::TIP_MERGE_PHOTO_DURATION);
            ui.add(
                egui::DragValue::new(&mut app.merge_photo_duration)
                    .range(1.0..=60.0)
                    .speed(0.5)
                    .suffix(" 秒"),
            )
            .on_hover_text(tip::TIP_MERGE_PHOTO_DURATION);
        });
    }
    ui.checkbox(
        &mut app.merge_force_sdr,
        "強制統一轉換為 SDR（BT.709 / yuv420p，避免 HDR/SDR 色彩異常）",
    )
    .on_hover_text(tip::TIP_MERGE_FORCE_SDR);
    ui.checkbox(
        &mut app.merge_prefer_gpu,
        "優先使用 GPU 硬體加速轉碼（無可用 GPU 時自動回退 CPU）",
    )
    .on_hover_text(tip::TIP_MERGE_PREFER_GPU);
    ui.checkbox(&mut app.merge_dry_run, "僅預覽合併計畫（--dry-run，不實際輸出）")
        .on_hover_text(tip::TIP_MERGE_DRY_RUN);

    ui.add_space(8.0);
    if ui
        .add_enabled(!app.busy, egui::Button::new("🎞️ 開始時間軸合併"))
        .on_hover_text(tip::TIP_MERGE_START)
        .clicked()
    {
        let cfg = app.config.clone();
        let options = MergeOptions {
            input_dir: PathBuf::from(app.merge_input_dir.trim()),
            output_path: PathBuf::from(app.merge_output_path.trim()),
            include_photos: app.merge_include_photos,
            photo_duration_secs: app.merge_photo_duration,
            force_sdr: app.merge_force_sdr,
            prefer_gpu: app.merge_prefer_gpu,
            dry_run: app.merge_dry_run,
        };
        app.spawn_task("時間軸合併", move |tx| {
            let report = run_timeline_merge(&cfg, &options, |line| {
                let _ = tx.send(WorkerMessage::Log(line.to_string()));
            })?;
            Ok(format!(
                "時間軸合併結束：{} 支影片、{} 張照片、轉碼 {} 段｜{}",
                report.video_count,
                report.photo_count,
                report.transcoded_count,
                report.encoder_used.label()
            ))
        });
    }
}

pub(crate) fn show_settings_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("路徑與轉檔預設設定");
    ui.label("將滑鼠移到任何欄位、按鈕、演算法或功能上，即可查看用途說明與常見檔案位置。");
    ui.add_space(6.0);

    let field_w = (ui.available_width() - 310.0).max(160.0);
    let mut pick_req: Option<(PickerTarget, PickerKind)> = None;
    let busy = app.busy;
    egui::Grid::new("settings_paths")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            let mut sdk = app.config.sdk_exe_path.to_string_lossy().into_owned();
            ui.label("MediaSDK 執行檔：").on_hover_text(tip::TIP_SDK_EXE);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::TextEdit::singleline(&mut sdk).desired_width(field_w))
                    .on_hover_text(tip::TIP_SDK_EXE)
                    .changed()
                {
                    app.config.sdk_exe_path = PathBuf::from(sdk);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_SDK_EXE)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::SdkExePath,
                        PickerKind::OpenFile {
                            title: "選擇 MediaSDKTest 執行檔（通常在解壓資料夾/bin/ 內）",
                            win_filter: "執行檔 (*.exe)|*.exe|所有檔案 (*.*)|*.*",
                        },
                    ));
                }
            });
            ui.end_row();

            let mut models = app.config.model_root_dir.to_string_lossy().into_owned();
            ui.label("models 目錄：").on_hover_text(tip::TIP_MODELS_DIR);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::TextEdit::singleline(&mut models).desired_width(field_w))
                    .on_hover_text(tip::TIP_MODELS_DIR)
                    .changed()
                {
                    app.config.model_root_dir = PathBuf::from(models);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_MODELS_DIR)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::ModelRootDir,
                        PickerKind::Folder {
                            title: "選擇 models 資料夾（通常在解壓資料夾/bin/models）",
                        },
                    ));
                }
            });
            ui.end_row();

            let mut tmp = app.config.temp_root_dir.to_string_lossy().into_owned();
            ui.label("純 ASCII 暫存目錄：").on_hover_text(tip::TIP_TEMP_DIR);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::TextEdit::singleline(&mut tmp).desired_width(field_w))
                    .on_hover_text(tip::TIP_TEMP_DIR)
                    .changed()
                {
                    app.config.temp_root_dir = PathBuf::from(tmp);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_TEMP_DIR)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::TempRootDir,
                        PickerKind::Folder {
                            title: "選擇純英文（ASCII）暫存資料夾",
                        },
                    ));
                }
            });
            ui.end_row();

            let mut out = app.config.output_dir.to_string_lossy().into_owned();
            ui.label("輸出目錄：").on_hover_text(tip::TIP_OUTPUT_DIR);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::TextEdit::singleline(&mut out).desired_width(field_w))
                    .on_hover_text(tip::TIP_OUTPUT_DIR)
                    .changed()
                {
                    app.config.output_dir = PathBuf::from(out);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_OUTPUT_DIR)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::OutputDir,
                        PickerKind::Folder {
                            title: "選擇輸出資料夾",
                        },
                    ));
                }
            });
            ui.end_row();

            ui.label("ffprobe 指令/路徑：").on_hover_text(tip::TIP_FFPROBE);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.ffprobe_path).desired_width(field_w),
                )
                .on_hover_text(tip::TIP_FFPROBE);
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_FFPROBE)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::FfprobePath,
                        PickerKind::OpenFile {
                            title: "選擇 ffprobe 執行檔",
                            win_filter: "執行檔 (*.exe)|*.exe|所有檔案 (*.*)|*.*",
                        },
                    ));
                }
            });
            ui.end_row();

            ui.label("ffmpeg 指令/路徑：").on_hover_text(tip::TIP_FFMPEG);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.ffmpeg_path).desired_width(field_w),
                )
                .on_hover_text(tip::TIP_FFMPEG);
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_FFMPEG)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::FfmpegPath,
                        PickerKind::OpenFile {
                            title: "選擇 ffmpeg 執行檔",
                            win_filter: "執行檔 (*.exe)|*.exe|所有檔案 (*.*)|*.*",
                        },
                    ));
                }
            });
            ui.end_row();

            ui.label("ExifTool 指令/路徑：").on_hover_text(tip::TIP_EXIFTOOL);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.exiftool_path)
                        .desired_width(field_w),
                )
                .on_hover_text(tip::TIP_EXIFTOOL);
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_EXIFTOOL)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::ExiftoolPath,
                        PickerKind::OpenFile {
                            title: "選擇 ExifTool 執行檔",
                            win_filter: "執行檔 (*.exe)|*.exe|所有檔案 (*.*)|*.*",
                        },
                    ));
                }
            });
            ui.end_row();

            ui.label("spatial-media 路徑（選填）：")
                .on_hover_text(tip::TIP_SPATIAL_MEDIA);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.spatial_media_text).desired_width(field_w),
                )
                .on_hover_text(tip::TIP_SPATIAL_MEDIA);
                if ui
                    .add_enabled(!busy, egui::Button::new("瀏覽..."))
                    .on_hover_text(tip::TIP_SPATIAL_MEDIA)
                    .clicked()
                {
                    pick_req = Some((
                        PickerTarget::SpatialMediaPath,
                        PickerKind::Folder {
                            title: "選擇 spatial-media 資料夾",
                        },
                    ));
                }
            });
            ui.end_row();

            ui.label("輸出解析度（留空自動原畫質）：")
                .on_hover_text(tip::TIP_OUTPUT_SIZE);
            ui.add(
                egui::TextEdit::singleline(&mut app.output_size_text)
                    .desired_width(180.0)
                    .hint_text("5760x2880"),
            )
            .on_hover_text(tip::TIP_OUTPUT_SIZE);
            ui.end_row();

            ui.label("碼率 bps（0 為跟隨原件）：")
                .on_hover_text(tip::TIP_BITRATE);
            ui.add(egui::TextEdit::singleline(&mut app.bitrate_text).desired_width(180.0))
                .on_hover_text(tip::TIP_BITRATE);
            ui.end_row();
        });
    if let Some((target, kind)) = pick_req {
        app.spawn_picker(target, kind);
    }

    ui.add_space(8.0);
    let p = &mut app.config.default_preset;
    ui.horizontal_wrapped(|ui| {
        ui.label("拼接演算法：")
            .on_hover_text("滑鼠移到各演算法按鈕上可查看優缺點與適用場景");
        ui.selectable_value(&mut p.stitch_type, StitchType::Optflow, "optflow")
            .on_hover_text(tip::TIP_STITCH_OPTFLOW);
        ui.selectable_value(&mut p.stitch_type, StitchType::Aistitch, "aistitch")
            .on_hover_text(tip::TIP_STITCH_AISTITCH);
        ui.selectable_value(&mut p.stitch_type, StitchType::Template, "template")
            .on_hover_text(tip::TIP_STITCH_TEMPLATE);
        ui.selectable_value(&mut p.stitch_type, StitchType::Dynamicstitch, "dynamicstitch")
            .on_hover_text(tip::TIP_STITCH_DYNAMIC);
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("HDR 模式：")
            .on_hover_text("滑鼠移到各模式上可查看平台支援與輸出行為說明");
        ui.selectable_value(&mut p.hdr_mode, HdrMode::Off, "關閉")
            .on_hover_text(tip::TIP_HDR_OFF);
        ui.selectable_value(&mut p.hdr_mode, HdrMode::Auto, "自動 (10-bit)")
            .on_hover_text(tip::TIP_HDR_AUTO);
        ui.selectable_value(
            &mut p.hdr_mode,
            HdrMode::DolbyVision,
            "Dolby Vision（僅 macOS M 系列）",
        )
        .on_hover_text(tip::TIP_HDR_DOLBY);
    });

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut p.enable_h265_encoder, "H.265 編碼")
            .on_hover_text(tip::TIP_H265);
        ui.checkbox(&mut p.enable_10bit, "10-bit 輸出")
            .on_hover_text(tip::TIP_10BIT);
        ui.checkbox(&mut p.enable_deflicker, "Deflicker 去閃爍")
            .on_hover_text(tip::TIP_DEFLICKER);
        ui.checkbox(&mut p.enable_flowstate, "FlowState 防手震")
            .on_hover_text(tip::TIP_FLOWSTATE);
        ui.checkbox(&mut p.enable_directionlock, "Direction Lock 方向鎖定")
            .on_hover_text(tip::TIP_DIRECTION_LOCK);
        ui.checkbox(&mut p.enable_stitchfusion, "StitchFusion 接縫融合")
            .on_hover_text(tip::TIP_STITCH_FUSION);
        ui.checkbox(&mut p.enable_denoise, "降噪")
            .on_hover_text(tip::TIP_DENOISE);
        ui.checkbox(&mut p.enable_defringe, "去紫邊")
            .on_hover_text(tip::TIP_DEFRINGE);
        ui.checkbox(&mut p.inject_spatial_media, "注入 YouTube 360° 球面標籤")
            .on_hover_text(tip::TIP_SPATIAL_MEDIA_INJECT);
        ui.checkbox(&mut p.preserve_camera_metadata, "保留／補寫相機中繼資料")
            .on_hover_text(tip::TIP_PRESERVE_METADATA);
    });

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui
            .button("💾 儲存至 config.json")
            .on_hover_text(tip::TIP_SAVE_CONFIG)
            .clicked()
        {
            app.config.default_preset.output_size = non_empty_opt(&app.output_size_text);
            if let Ok(bps) = app.bitrate_text.trim().parse::<u64>() {
                app.config.default_preset.bitrate_bps = bps;
            }
            app.config.spatial_media_path =
                non_empty_opt(&app.spatial_media_text).map(PathBuf::from);
            match app.config.save(&app.config_path) {
                Ok(()) => app
                    .logs
                    .push(format!("✅ 已儲存設定至 {}", app.config_path.display())),
                Err(err) => app.logs.push(format!("❌ 儲存設定失敗：{err}")),
            }
        }
        if ui
            .button("↩ 重設為預設值")
            .on_hover_text(tip::TIP_RESET_CONFIG)
            .clicked()
        {
            app.config = AppConfig::default();
            app.output_size_text.clear();
            app.bitrate_text = "0".to_string();
            app.spatial_media_text.clear();
            app.logs
                .push("ℹ️ 已還原為預設設定（尚未寫入檔案）。".to_string());
        }
    });
}

fn non_empty_opt(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn collect_sources_for_gui(
    input_str: String,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let mut all = Vec::new();
    if !input_str.is_empty() {
        all.extend(scan_directory(&PathBuf::from(input_str))?);
    } else {
        let sd_dirs = detect_sd_camera_dirs();
        if sd_dirs.is_empty() {
            return Err(
                "未指定來源路徑，且未自動偵測到任何記憶卡 DCIM\\Camera01 目錄。".to_string(),
            );
        }
        for dir in sd_dirs {
            all.extend(scan_directory(&dir)?);
        }
    }
    all.sort();
    all.dedup();
    filter_by_time_range(all, from, to)
}
