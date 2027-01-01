//! GUI 各功能頁籤視圖實作（直觀卡片式流程，所有輸入框皆可手動微調並搭配選取按鈕）。

use super::datetime_picker::DateTimeTarget;
use super::dialog::{PickerKind, PickerTarget};
use super::tooltips as tip;
use super::{InsvStitchApp, WorkerMessage};
use crate::cli::collect_doctor_lines;
use crate::config::{AppConfig, HdrMode, StitchType};
use crate::merge::{run_timeline_merge_with_control, MergeOptions, MergeOutcome};
use crate::pipeline::{run_batch_with_control, BatchOutcome};
use crate::scanner::{detect_sd_camera_dirs, filter_by_time_range, is_ascii_path, scan_directory};
use crate::staging::clean_orphan_jobs;
use eframe::egui;
use std::path::PathBuf;

pub(crate) fn show_doctor_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("環境檢查與暫存清理");
    ui.label("確認 MediaSDK、10-bit / HDR / Dolby Vision 支援、FFmpeg、ExifTool 與磁碟空間是否就緒。");
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if ui
            .add_enabled(!app.busy, egui::Button::new("🔄 立即檢查環境"))
            .on_hover_text(tip::TIP_RUN_DOCTOR)
            .clicked()
        {
            let cfg = app.config.clone();
            app.spawn_task("環境檢查", move |tx, _pause| {
                let lines = collect_doctor_lines(&cfg);
                let _ = tx.send(WorkerMessage::DoctorLines(lines));
                Ok("環境檢查完成".to_string())
            });
        }
        if ui
            .add_enabled(!app.busy, egui::Button::new("🧹 清理殘留暫存"))
            .on_hover_text(tip::TIP_CLEAN_TMP)
            .clicked()
        {
            let temp_root = app.config.temp_root_dir.clone();
            app.spawn_task("清理殘留暫存資料夾", move |_tx, _pause| {
                let count = clean_orphan_jobs(&temp_root)?;
                Ok(format!(
                    "已清理 {count} 個殘留暫存資料夾（{}）",
                    temp_root.display()
                ))
            });
        }
    });

    ui.add_space(10.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        if app.doctor_lines.is_empty() {
            ui.label("尚未執行檢查，請點擊「立即檢查環境」。");
        } else {
            for line in &app.doctor_lines {
                ui.label(line);
            }
        }
    });
}

pub(crate) fn show_stitch_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("360° 素材拼接轉檔");
    ui.label("照順序完成「選取來源 → 篩選時間（選填）→ 預覽清單 → 開始轉檔」，底部會即時顯示進度條與預估剩餘時間。");
    ui.add_space(8.0);

    let field_w = (ui.available_width() - 340.0).max(160.0);
    let busy = app.busy;

    // 步驟 1：來源與篩選條件
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("步驟 1：選擇素材來源與時間範圍");
        ui.add_space(4.0);
        egui::Grid::new("stitch_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("素材來源：").on_hover_text(tip::TIP_SCAN_INPUT);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut app.scan_input)
                                .desired_width(field_w)
                                .hint_text("留空自動偵測記憶卡，或選取資料夾／多個檔案"),
                        )
                        .on_hover_text(tip::TIP_SCAN_INPUT)
                        .changed()
                    {
                        app.manual_sources.clear();
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new("選資料夾..."))
                        .on_hover_text("開啟資料夾視窗，選取存放 .insv / .insp 的資料夾")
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
                        .add_enabled(!busy, egui::Button::new("選多檔..."))
                        .on_hover_text("可按住 Ctrl / Shift 同時選取多個 .insv / .insp 檔案")
                        .clicked()
                    {
                        app.spawn_picker(
                            PickerTarget::ScanSource,
                            PickerKind::OpenFiles {
                                title: "選擇一個或多個 Insta360 素材",
                                win_filter: "Insta360 素材 (*.insv;*.insp)|*.insv;*.insp|所有檔案 (*.*)|*.*",
                            },
                        );
                    }
                });
                ui.end_row();

                ui.label("起始時間：").on_hover_text(tip::TIP_FILTER_FROM);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.filter_from)
                            .desired_width(210.0)
                            .hint_text("選填，例如 2027-01-01 13:00"),
                    )
                    .on_hover_text(tip::TIP_FILTER_FROM);
                    if ui
                        .button("選日期...")
                        .on_hover_text("開啟日期與時間選取視窗（套用後仍可手動修改）")
                        .clicked()
                    {
                        app.dt_picker.open_for(DateTimeTarget::From, &app.filter_from);
                    }
                    if !app.filter_from.is_empty() && ui.button("清除").clicked() {
                        app.filter_from.clear();
                    }
                });
                ui.end_row();

                ui.label("結束時間：").on_hover_text(tip::TIP_FILTER_TO);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.filter_to)
                            .desired_width(210.0)
                            .hint_text("選填，例如 2027-01-01 15:00"),
                    )
                    .on_hover_text(tip::TIP_FILTER_TO);
                    if ui
                        .button("選日期...")
                        .on_hover_text("開啟日期與時間選取視窗（套用後仍可手動修改）")
                        .clicked()
                    {
                        app.dt_picker.open_for(DateTimeTarget::To, &app.filter_to);
                    }
                    if !app.filter_to.is_empty() && ui.button("清除").clicked() {
                        app.filter_to.clear();
                    }
                });
                ui.end_row();
            });

        if !app.manual_sources.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(format!("已指定 {} 個檔案：", app.manual_sources.len()));
                if ui.button("清空自選清單").clicked() {
                    app.manual_sources.clear();
                    app.scan_input.clear();
                }
            });
            let mut remove_idx = None;
            for (idx, p) in app.manual_sources.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("移除").clicked() {
                        remove_idx = Some(idx);
                    }
                    ui.label(p.display().to_string());
                });
            }
            if let Some(idx) = remove_idx {
                app.manual_sources.remove(idx);
                app.scan_input = app
                    .manual_sources
                    .iter()
                    .map(|p| p.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("; ");
            }
        }
    });

    ui.add_space(8.0);
    // 步驟 2：執行選項與操作
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("步驟 2：確認執行方式");
        ui.checkbox(&mut app.stitch_dry_run, "模擬預覽模式（只檢查與預估，不實際寫出檔案）")
            .on_hover_text(tip::TIP_STITCH_DRY_RUN);
        ui.checkbox(
            &mut app.stitch_auto_merge,
            "拼接轉檔完成後，自動依時間順序合成為單一 360° MP4（含 360° 球面標籤）",
        )
        .on_hover_text(tip::TIP_STITCH_AUTO_MERGE);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!busy, egui::Button::new("🔎 掃描並列出素材"))
                .on_hover_text(tip::TIP_SCAN_BTN)
                .clicked()
            {
                let input_str = app.scan_input.trim().to_string();
                let manual = app.manual_sources.clone();
                let from = non_empty_opt(&app.filter_from);
                let to = non_empty_opt(&app.filter_to);
                app.spawn_task("掃描素材", move |tx, _pause| {
                    let files =
                        collect_sources_for_gui(input_str, manual, from.as_deref(), to.as_deref())?;
                    let count = files.len();
                    let _ = tx.send(WorkerMessage::ScannedFiles(files));
                    Ok(format!("掃描完成，共找到 {count} 個素材"))
                });
            }
            let btn_label = if app.stitch_auto_merge {
                if app.stitch_dry_run {
                    "➡️ 下一步：確認合併預覽"
                } else {
                    "➡️ 下一步：確認時間軸合併"
                }
            } else if app.stitch_dry_run {
                "🚀 開始模擬預覽"
            } else {
                "🚀 開始批次轉檔"
            };
            if ui
                .add_enabled(!busy, egui::Button::new(btn_label))
                .on_hover_text(if app.stitch_auto_merge {
                    tip::TIP_STITCH_AUTO_MERGE
                } else {
                    tip::TIP_START_STITCH
                })
                .clicked()
            {
                let cfg = app.config.clone();
                let input_str = app.scan_input.trim().to_string();
                let manual = app.manual_sources.clone();
                let from = non_empty_opt(&app.filter_from);
                let to = non_empty_opt(&app.filter_to);
                let dry_run = app.stitch_dry_run;
                if app.stitch_auto_merge {
                    app.spawn_task("載入自動化時間軸清單", move |tx, _pause| {
                        let files = collect_sources_for_gui(
                            input_str,
                            manual,
                            from.as_deref(),
                            to.as_deref(),
                        )?;
                        if files.is_empty() {
                            return Ok("找不到符合條件的 .insv / .insp 素材。".to_string());
                        }
                        let count = files.len();
                        let _ = tx.send(WorkerMessage::AutoMergeReady(files, dry_run));
                        Ok(format!(
                            "已載入 {count} 個素材並自動依拍攝時間排序，請於「時間軸合併」頁籤確認後按確定開始執行。"
                        ))
                    });
                } else {
                    app.spawn_task(
                        if dry_run { "轉檔模擬預覽" } else { "批次拼接轉檔" },
                        move |tx, pause| {
                            let files = collect_sources_for_gui(
                                input_str,
                                manual,
                                from.as_deref(),
                                to.as_deref(),
                            )?;
                            if files.is_empty() {
                                return Ok("找不到符合條件的 .insv / .insp 素材。".to_string());
                            }
                            let _ = tx.send(WorkerMessage::ScannedFiles(files.clone()));
                            let tx_log = tx.clone();
                            let tx_prog = tx.clone();
                            let outcome = run_batch_with_control(
                                &cfg,
                                &cfg.default_preset,
                                &files,
                                dry_run,
                                Some(pause.as_ref()),
                                move |line| {
                                    let _ = tx_log.send(WorkerMessage::Log(line.to_string()));
                                },
                                move |p| {
                                    let _ = tx_prog.send(WorkerMessage::Progress(p));
                                },
                            )?;
                            match outcome {
                                BatchOutcome::Paused { completed, remaining } => Ok(format!(
                                    "已暫停轉檔：已完成 {completed} 筆（已保留），剩餘 {remaining} 筆待續傳"
                                )),
                                BatchOutcome::Completed(summary) => {
                                    if dry_run {
                                        Ok(format!("已完成 {} 筆素材的模擬預覽", summary.total))
                                    } else if summary.failed.is_empty() {
                                        Ok(format!(
                                            "批次轉檔完成：總計 {}（新完成 {}、沿用已完成 {}）",
                                            summary.total, summary.succeeded, summary.skipped
                                        ))
                                    } else {
                                        Ok(format!(
                                            "批次轉檔結束：總計 {}（新完成 {}、沿用 {}、失敗 {}，詳見處理紀錄）",
                                            summary.total,
                                            summary.succeeded,
                                            summary.skipped,
                                            summary.failed.len()
                                        ))
                                    }
                                }
                            }
                        },
                    );
                }
            }
        });
    });

    ui.add_space(8.0);
    // 步驟 3：掃描結果清單
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(format!("待處理素材清單（{} 筆）", app.scanned_files.len()));
        if app.scanned_files.is_empty() {
            ui.label("尚無清單，請先點擊「掃描並列出素材」。");
        } else {
            for p in &app.scanned_files {
                let mode = if is_ascii_path(p) {
                    "直讀"
                } else {
                    "安全連結"
                };
                ui.label(format!("[{mode}] {}", p.display()));
            }
        }
    });
}

pub(crate) fn show_merge_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("多檔時間軸合併為單一 YouTube 360° 影片");
    ui.label("自動依拍攝時間排序合併、統一 HDR/SDR 色彩、優先使用 GPU 加速轉碼，並補寫 360° 球面標籤。");
    ui.add_space(8.0);

    let field_w = (ui.available_width() - 270.0).max(160.0);
    let mut pick_req: Option<(PickerTarget, PickerKind)> = None;
    let busy = app.busy;
    let is_auto_confirm = app.pending_auto_merge_sources.is_some();

    if let Some(sources_preview) = app.pending_auto_merge_sources.clone() {
        let dry_run = app.pending_auto_merge_dry_run;
        let mut confirm_start = false;
        let mut cancel_auto = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.colored_label(
                egui::Color32::from_rgb(120, 220, 140),
                format!(
                    "🔗 自動化流程確認：共 {} 筆素材已自動依拍攝時間排序",
                    sources_preview.len()
                ),
            );
            ui.small("總進度 0%～70% 為多檔拼接轉檔完成，70%～100% 為時間軸合併與 360° 球面標籤補寫。請確認下方設定與順序後按確定開始執行。");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let confirm_label = if dry_run {
                    "✅ 確定並開始模擬預覽"
                } else {
                    "✅ 確定並開始拼接與合併"
                };
                if ui
                    .add_enabled(!busy, egui::Button::new(confirm_label))
                    .clicked()
                {
                    confirm_start = true;
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("取消自動化流程"))
                    .clicked()
                {
                    cancel_auto = true;
                }
            });
        });
        ui.add_space(8.0);
        if confirm_start {
            app.pending_auto_merge_sources = None;
            super::workflow::spawn_auto_stitch_and_merge(app, sources_preview, dry_run);
        } else if cancel_auto {
            app.pending_auto_merge_sources = None;
            app.active_tab = super::ActiveTab::Stitch;
            app.logs.push("ℹ️ 已取消自動化合併流程並返回「拼接轉檔」。".to_string());
            return;
        }
    }

    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("步驟 1：選擇合併資料夾與輸出位置");
        ui.add_space(4.0);
        egui::Grid::new("merge_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("素材資料夾：").on_hover_text(tip::TIP_MERGE_INPUT_DIR);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.merge_input_dir)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::TIP_MERGE_INPUT_DIR);
                    if ui
                        .add_enabled(!busy, egui::Button::new("瀏覽..."))
                        .on_hover_text("開啟資料夾瀏覽視窗，選擇要合併的素材目錄")
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::MergeInputDir,
                            PickerKind::Folder {
                                title: "選擇要合併的素材資料夾",
                            },
                        ));
                    }
                });
                ui.end_row();

                ui.label("輸出 MP4 檔案：").on_hover_text(tip::TIP_MERGE_OUTPUT_PATH);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.merge_output_path)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::TIP_MERGE_OUTPUT_PATH);
                    if ui
                        .add_enabled(!busy, egui::Button::new("瀏覽..."))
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
    });
    if let Some((target, kind)) = pick_req {
        app.spawn_picker(target, kind);
    }

    ui.add_space(8.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("步驟 2：合併選項");
        if ui
            .checkbox(
                &mut app.merge_include_photos,
                "將目錄內 360° 照片（.jpg / .jpeg / .png）依拍攝時間插播至影片",
            )
            .on_hover_text(tip::TIP_MERGE_INCLUDE_PHOTOS)
            .changed()
            && is_auto_confirm
        {
            app.refresh_auto_merge_timeline();
        }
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
            "強制統一轉換為 SDR（避免 HDR/SDR 混剪色彩異常）",
        )
        .on_hover_text(tip::TIP_MERGE_FORCE_SDR);
        ui.checkbox(
            &mut app.merge_prefer_gpu,
            "優先使用 GPU 硬體加速轉碼（不支援時自動回退 CPU）",
        )
        .on_hover_text(tip::TIP_MERGE_PREFER_GPU);
        ui.checkbox(
            &mut app.merge_dry_run,
            "模擬預覽模式（只顯示合併順序與編碼器，不實際輸出）",
        )
        .on_hover_text(tip::TIP_MERGE_DRY_RUN);

        if !is_auto_confirm {
            ui.add_space(6.0);
            let btn_label = if app.merge_dry_run {
                "🎞️ 開始模擬預覽合併計畫"
            } else {
                "🎞️ 開始時間軸合併"
            };
            if ui
                .add_enabled(!busy, egui::Button::new(btn_label))
                .on_hover_text(tip::TIP_MERGE_START)
                .clicked()
            {
                let cfg = app.config.clone();
                let custom_items = if app.merge_timeline_entries.is_empty() {
                    None
                } else {
                    Some(app.merge_timeline_entries.clone())
                };
                let options = MergeOptions {
                    input_dir: PathBuf::from(app.merge_input_dir.trim()),
                    output_path: PathBuf::from(app.merge_output_path.trim()),
                    include_photos: app.merge_include_photos,
                    photo_duration_secs: app.merge_photo_duration,
                    force_sdr: app.merge_force_sdr,
                    prefer_gpu: app.merge_prefer_gpu,
                    dry_run: app.merge_dry_run,
                    custom_items,
                };
                app.spawn_task("時間軸合併", move |tx, pause| {
                    let tx_log = tx.clone();
                    let tx_prog = tx.clone();
                    match run_timeline_merge_with_control(
                        &cfg,
                        &options,
                        Some(pause.as_ref()),
                        move |line| {
                            let _ = tx_log.send(WorkerMessage::Log(line.to_string()));
                        },
                        move |p| {
                            let _ = tx_prog.send(WorkerMessage::Progress(p));
                        },
                    )? {
                        MergeOutcome::Paused { completed, remaining } => Ok(format!(
                            "時間軸合併已暫停：已完成分段 {completed} 段，剩餘 {remaining} 個項目尚未處理"
                        )),
                        MergeOutcome::Completed(report) => {
                            let missing_note = if report.skipped_missing.is_empty() {
                                String::new()
                            } else {
                                format!("、略過缺檔 {} 項", report.skipped_missing.len())
                            };
                            Ok(format!(
                                "時間軸合併結束：{} 支影片、{} 張照片、完整轉碼 {} 段、僅音軌統一 {} 段{}｜{}",
                                report.video_count,
                                report.photo_count,
                                report.transcoded_count,
                                report.audio_only_count,
                                missing_note,
                                report.encoder_used.label()
                            ))
                        }
                    }
                });
            }
        }
    });

    super::views_advanced::show_timeline_editor(app, ui);
}

pub(crate) fn show_settings_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading("路徑與轉檔畫質設定");
    ui.label("所有欄位皆可手動調整，也可以點擊右側「瀏覽...」或「預設...」快速選取；滑鼠移到各項上會顯示詳細說明。");
    ui.add_space(6.0);

    let field_w = (ui.available_width() - 320.0).max(160.0);
    let mut pick_req: Option<(PickerTarget, PickerKind)> = None;
    let busy = app.busy;

    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("工具與資料夾路徑");
        ui.add_space(4.0);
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
                ui.label("純英文暫存目錄：").on_hover_text(tip::TIP_TEMP_DIR);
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
                ui.label("輸出資料夾：").on_hover_text(tip::TIP_OUTPUT_DIR);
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

                ui.label("ffprobe 執行檔：").on_hover_text(tip::TIP_FFPROBE);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config.ffprobe_path)
                            .desired_width(field_w),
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

                ui.label("ffmpeg 執行檔：").on_hover_text(tip::TIP_FFMPEG);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config.ffmpeg_path)
                            .desired_width(field_w),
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

                ui.label("ExifTool 執行檔：").on_hover_text(tip::TIP_EXIFTOOL);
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
                        egui::TextEdit::singleline(&mut app.spatial_media_text)
                            .desired_width(field_w),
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

                ui.label("輸出解析度：").on_hover_text(tip::TIP_OUTPUT_SIZE);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.output_size_text)
                            .desired_width(180.0)
                            .hint_text("留空自動原畫質"),
                    )
                    .on_hover_text(tip::TIP_OUTPUT_SIZE);
                    ui.menu_button("預設...", |ui| {
                        if ui.button("原畫質（自動）").clicked() {
                            app.output_size_text.clear();
                            ui.close_menu();
                        }
                        for (label, val) in [
                            ("3840x1920（4K）", "3840x1920"),
                            ("5760x2880（5.7K）", "5760x2880"),
                            ("7680x3840（8K）", "7680x3840"),
                        ] {
                            if ui.button(label).clicked() {
                                app.output_size_text = val.to_string();
                                ui.close_menu();
                            }
                        }
                    });
                });
                ui.end_row();

                ui.label("碼率（bps）：").on_hover_text(tip::TIP_BITRATE);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut app.bitrate_text).desired_width(180.0))
                        .on_hover_text(tip::TIP_BITRATE);
                    ui.menu_button("預設...", |ui| {
                        for (label, val) in [
                            ("跟隨原件（0）", "0"),
                            ("50 Mbps", "50000000"),
                            ("80 Mbps", "80000000"),
                            ("120 Mbps", "120000000"),
                            ("180 Mbps", "180000000"),
                        ] {
                            if ui.button(label).clicked() {
                                app.bitrate_text = val.to_string();
                                ui.close_menu();
                            }
                        }
                    });
                });
                ui.end_row();
            });
    });
    if let Some((target, kind)) = pick_req {
        app.spawn_picker(target, kind);
    }

    ui.add_space(8.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("畫質與拼接功能");
        ui.add_space(4.0);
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
    });

    super::views_advanced::show_advanced_settings_sections(app, ui);

    ui.add_space(10.0);
    let dirty = app.is_settings_dirty();
    ui.horizontal(|ui| {
        if ui
            .button("💾 儲存設定")
            .on_hover_text(tip::TIP_SAVE_CONFIG)
            .clicked()
        {
            if let Err(err) = app.save_settings_from_ui() {
                app.logs.push(format!("❌ 儲存設定失敗：{err}"));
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
            app.log_file_text.clear();
            app.accessory_type_text.clear();
            app.image_seq_dir_text.clear();
            app.export_frame_idx_text.clear();
            app.logs
                .push("ℹ️ 已還原為預設設定（尚未寫入檔案）。".to_string());
        }
        if dirty {
            ui.colored_label(
                egui::Color32::from_rgb(240, 190, 90),
                "⚠️ 尚有未儲存的變更",
            );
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
    manual_sources: Vec<PathBuf>,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let mut all = Vec::new();
    if !manual_sources.is_empty() {
        for p in manual_sources {
            all.extend(scan_directory(&p)?);
        }
    } else if !input_str.is_empty() {
        for part in input_str.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            all.extend(scan_directory(&PathBuf::from(part))?);
        }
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
