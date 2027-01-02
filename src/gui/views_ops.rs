//! GUI 各功能頁籤視圖實作（直觀卡片式流程，所有輸入框皆可手動微調並搭配選取按鈕）。

use super::datetime_picker::DateTimeTarget;
use super::dialog::{PickerKind, PickerTarget};
use super::tooltips as tip;
use super::{InsvStitchApp, WorkerMessage};
use crate::cli::collect_doctor_lines;
use crate::config::{AppConfig, HdrMode, StitchType};
use crate::i18n::{self, t, tf, Language};
use crate::merge::{run_timeline_merge_with_control, MergeOptions, MergeOutcome};
use crate::pipeline::{run_batch_with_control, BatchOutcome};
use crate::scanner::{detect_sd_camera_dirs, filter_by_time_range, is_ascii_path, scan_directory};
use crate::staging::clean_orphan_jobs;
use crate::timeline::{format_utc_offset, TimezoneOption, COMMON_TIMEZONES};
use eframe::egui;
use std::path::PathBuf;

pub(crate) fn show_doctor_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading(t("doctor.heading"))
        .on_hover_text(t("doctor.hover"));
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        if ui
            .add_enabled(!app.busy, egui::Button::new(t("doctor.btn_check")))
            .on_hover_text(tip::run_doctor())
            .clicked()
        {
            let cfg = app.config.clone();
            app.spawn_task(&t("doctor.heading"), move |tx, _pause| {
                let lines = collect_doctor_lines(&cfg);
                let _ = tx.send(WorkerMessage::DoctorLines(lines));
                Ok(t("doctor.task_done"))
            });
        }
        if ui
            .add_enabled(!app.busy, egui::Button::new(t("doctor.btn_clean")))
            .on_hover_text(tip::clean_tmp())
            .clicked()
        {
            let temp_root = app.config.temp_root_dir.clone();
            app.spawn_task(&t("doctor.btn_clean"), move |_tx, _pause| {
                let count = clean_orphan_jobs(&temp_root)?;
                Ok(tf(
                    "doctor.cleaned_tmp",
                    &[
                        ("count", &count.to_string()),
                        ("path", &temp_root.display().to_string()),
                    ],
                ))
            });
        }
    });

    ui.add_space(8.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        if app.doctor_lines.is_empty() {
            ui.label(t("doctor.not_checked"));
        } else {
            for line in &app.doctor_lines {
                ui.label(line);
            }
        }
    });
}

pub(crate) fn show_stitch_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading(t("stitch.heading"))
        .on_hover_text(t("stitch.hover"));
    ui.add_space(6.0);

    let field_w = (ui.available_width() - 340.0).max(160.0);
    let busy = app.busy;

    // 1. 來源
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(t("stitch.step1"));
        ui.add_space(4.0);
        egui::Grid::new("stitch_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(t("stitch.label_source")).on_hover_text(tip::scan_input());
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut app.scan_input)
                                .desired_width(field_w)
                                .hint_text(t("stitch.hint_source")),
                        )
                        .on_hover_text(tip::scan_input())
                        .changed()
                    {
                        app.manual_sources.clear();
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("stitch.btn_folder")))
                        .on_hover_text(t("stitch.btn_folder_hover"))
                        .clicked()
                    {
                        app.spawn_picker(
                            PickerTarget::ScanSource,
                            PickerKind::Folder {
                                title: "Select media source folder",
                            },
                        );
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("stitch.btn_files")))
                        .on_hover_text(t("stitch.btn_files_hover"))
                        .clicked()
                    {
                        app.spawn_picker(
                            PickerTarget::ScanSource,
                            PickerKind::OpenFiles {
                                title: "Select Insta360 media file(s)",
                                win_filter: "Insta360 Media (*.insv;*.insp)|*.insv;*.insp|All files (*.*)|*.*",
                            },
                        );
                    }
                });
                ui.end_row();

                ui.label(t("stitch.label_from")).on_hover_text(tip::filter_from());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.filter_from)
                            .desired_width(210.0)
                            .hint_text("YYYY-MM-DD HH:MM"),
                    )
                    .on_hover_text(tip::filter_from());
                    if ui
                        .button(t("stitch.btn_date"))
                        .on_hover_text(t("stitch.btn_date_hover"))
                        .clicked()
                    {
                        app.dt_picker.open_for(DateTimeTarget::From, &app.filter_from);
                    }
                    if !app.filter_from.is_empty() && ui.button(t("app.clear")).clicked() {
                        app.filter_from.clear();
                    }
                });
                ui.end_row();

                ui.label(t("stitch.label_to")).on_hover_text(tip::filter_to());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.filter_to)
                            .desired_width(210.0)
                            .hint_text("YYYY-MM-DD HH:MM"),
                    )
                    .on_hover_text(tip::filter_to());
                    if ui
                        .button(t("stitch.btn_date"))
                        .on_hover_text(t("stitch.btn_date_hover"))
                        .clicked()
                    {
                        app.dt_picker.open_for(DateTimeTarget::To, &app.filter_to);
                    }
                    if !app.filter_to.is_empty() && ui.button(t("app.clear")).clicked() {
                        app.filter_to.clear();
                    }
                });
                ui.end_row();
            });

        if !app.manual_sources.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(tf(
                    "stitch.selected_count",
                    &[("count", &app.manual_sources.len().to_string())],
                ));
                if ui.button(t("stitch.btn_clear_list")).clicked() {
                    app.manual_sources.clear();
                    app.scan_input.clear();
                }
            });
            let mut remove_idx = None;
            for (idx, p) in app.manual_sources.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button(t("app.remove")).clicked() {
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
    // 2. 執行
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(t("stitch.step2"));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut app.stitch_dry_run, t("stitch.chk_dry_run"))
                .on_hover_text(tip::stitch_dry_run());
            ui.checkbox(&mut app.stitch_auto_merge, t("stitch.chk_auto_merge"))
                .on_hover_text(tip::stitch_auto_merge());
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!busy, egui::Button::new(t("stitch.btn_scan")))
                .on_hover_text(tip::scan_btn())
                .clicked()
            {
                let input_str = app.scan_input.trim().to_string();
                let manual = app.manual_sources.clone();
                let from = non_empty_opt(&app.filter_from);
                let to = non_empty_opt(&app.filter_to);
                app.spawn_task(&t("stitch.btn_scan"), move |tx, _pause| {
                    let files =
                        collect_sources_for_gui(input_str, manual, from.as_deref(), to.as_deref())?;
                    let count = files.len();
                    let _ = tx.send(WorkerMessage::ScannedFiles(files));
                    Ok(tf("stitch.found_count", &[("count", &count.to_string())]))
                });
            }
            let btn_label = if app.stitch_auto_merge {
                t("stitch.btn_next")
            } else if app.stitch_dry_run {
                t("stitch.btn_preview")
            } else {
                t("stitch.btn_start")
            };
            if ui
                .add_enabled(!busy, egui::Button::new(btn_label))
                .on_hover_text(if app.stitch_auto_merge {
                    tip::stitch_auto_merge()
                } else {
                    tip::start_stitch()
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
                    app.spawn_task(&t("tab.merge"), move |tx, _pause| {
                        let files = collect_sources_for_gui(
                            input_str,
                            manual,
                            from.as_deref(),
                            to.as_deref(),
                        )?;
                        if files.is_empty() {
                            return Ok(t("stitch.no_match"));
                        }
                        let count = files.len();
                        let _ = tx.send(WorkerMessage::AutoMergeReady(files, dry_run));
                        Ok(tf("stitch.auto_loaded", &[("count", &count.to_string())]))
                    });
                } else {
                    let task_title = if dry_run {
                        t("stitch.btn_preview")
                    } else {
                        t("stitch.btn_start")
                    };
                    app.spawn_task(
                        &task_title,
                        move |tx, pause| {
                            let files = collect_sources_for_gui(
                                input_str,
                                manual,
                                from.as_deref(),
                                to.as_deref(),
                            )?;
                            if files.is_empty() {
                                return Ok(t("stitch.no_match"));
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
                                BatchOutcome::Paused { completed, remaining } => Ok(tf(
                                    "stitch.paused",
                                    &[
                                        ("completed", &completed.to_string()),
                                        ("remaining", &remaining.to_string()),
                                    ],
                                )),
                                BatchOutcome::Completed(summary) => {
                                    if dry_run {
                                        Ok(tf(
                                            "stitch.preview_done",
                                            &[("total", &summary.total.to_string())],
                                        ))
                                    } else if summary.failed.is_empty() {
                                        Ok(tf(
                                            "stitch.batch_done",
                                            &[
                                                ("total", &summary.total.to_string()),
                                                ("succeeded", &summary.succeeded.to_string()),
                                                ("skipped", &summary.skipped.to_string()),
                                            ],
                                        ))
                                    } else {
                                        Ok(tf(
                                            "stitch.batch_done_failed",
                                            &[
                                                ("total", &summary.total.to_string()),
                                                ("succeeded", &summary.succeeded.to_string()),
                                                ("skipped", &summary.skipped.to_string()),
                                                ("failed", &summary.failed.len().to_string()),
                                            ],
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
    // 3. 清單
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(tf(
            "stitch.step3",
            &[("count", &app.scanned_files.len().to_string())],
        ));
        if app.scanned_files.is_empty() {
            ui.label(t("stitch.empty_list"));
        } else {
            for p in &app.scanned_files {
                let mode = if is_ascii_path(p) {
                    t("stitch.mode_direct")
                } else {
                    t("stitch.mode_link")
                };
                ui.label(format!("[{mode}] {}", p.display()));
            }
        }
    });
}

pub(crate) fn show_merge_tab(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.heading(t("merge.heading"))
        .on_hover_text(t("merge.hover"));
    ui.add_space(6.0);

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
                tf(
                    "merge.auto_loaded_banner",
                    &[("count", &sources_preview.len().to_string())],
                ),
            )
            .on_hover_text(t("merge.auto_loaded_hover"));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let confirm_label = if dry_run {
                    t("merge.btn_start_preview")
                } else {
                    t("merge.btn_start_exec")
                };
                if ui
                    .add_enabled(!busy, egui::Button::new(confirm_label))
                    .clicked()
                {
                    confirm_start = true;
                }
                if ui
                    .add_enabled(!busy, egui::Button::new(t("app.cancel")))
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
            app.logs.push(t("merge.auto_cancelled"));
            return;
        }
    }

    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(t("merge.step1"));
        ui.add_space(4.0);
        egui::Grid::new("merge_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(t("merge.label_input")).on_hover_text(tip::merge_input_dir());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.merge_input_dir)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::merge_input_dir());
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::merge_input_dir())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::MergeInputDir,
                            PickerKind::Folder {
                                title: "Select folder to merge",
                            },
                        ));
                    }
                });
                ui.end_row();

                ui.label(t("merge.label_output")).on_hover_text(tip::merge_output_path());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.merge_output_path)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::merge_output_path());
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::merge_output_path())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::MergeOutputFile,
                            PickerKind::SaveFile {
                                title: "Select merged MP4 output path",
                                win_filter: "MP4 Video (*.mp4)|*.mp4|All files (*.*)|*.*",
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
        ui.strong(t("merge.step2"));
        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(&mut app.merge_include_photos, t("merge.chk_photos"))
                .on_hover_text(tip::merge_include_photos())
                .changed()
                && is_auto_confirm
            {
                app.refresh_auto_merge_timeline();
            }
            if app.merge_include_photos {
                ui.add(
                    egui::DragValue::new(&mut app.merge_photo_duration)
                        .range(1.0..=60.0)
                        .speed(0.5)
                        .suffix(t("merge.sec_suffix")),
                )
                .on_hover_text(tip::merge_photo_duration());
            }
            ui.checkbox(&mut app.merge_force_sdr, t("merge.chk_force_sdr"))
                .on_hover_text(tip::merge_force_sdr());
            ui.checkbox(&mut app.merge_prefer_gpu, t("merge.chk_gpu"))
                .on_hover_text(tip::merge_prefer_gpu());
            ui.checkbox(&mut app.merge_export_timeline, t("merge.chk_timeline"))
                .on_hover_text(tip::merge_export_timeline());
            ui.checkbox(&mut app.merge_export_cc, t("merge.chk_cc"))
                .on_hover_text(tip::merge_export_cc());
            ui.checkbox(&mut app.merge_dry_run, t("merge.chk_dry_run"))
                .on_hover_text(tip::merge_dry_run());
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(t("merge.label_timezone")).on_hover_text(tip::merge_timezone());
            let selected_label = app.merge_timezone.display_label();
            egui::ComboBox::from_id_salt("merge_timezone_combo")
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut app.merge_timezone,
                        TimezoneOption::Auto,
                        TimezoneOption::Auto.display_label(),
                    );
                    for &(offset_mins, city) in COMMON_TIMEZONES {
                        let label = format!("{} {}", format_utc_offset(offset_mins), city);
                        ui.selectable_value(
                            &mut app.merge_timezone,
                            TimezoneOption::FixedOffsetMinutes(offset_mins),
                            label,
                        );
                    }
                });
        });

        if !is_auto_confirm {
            ui.add_space(6.0);
            let btn_label = if app.merge_dry_run {
                t("merge.btn_preview")
            } else {
                t("merge.btn_start")
            };
            if ui
                .add_enabled(!busy, egui::Button::new(btn_label))
                .on_hover_text(tip::merge_start())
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
                    export_youtube_timeline: app.merge_export_timeline,
                    export_youtube_cc: app.merge_export_cc,
                    timeline_timezone: app.merge_timezone,
                };
                app.spawn_task(&t("merge.heading"), move |tx, pause| {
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
                        MergeOutcome::Paused { completed, remaining } => Ok(tf(
                            "merge.paused",
                            &[
                                ("completed", &completed.to_string()),
                                ("remaining", &remaining.to_string()),
                            ],
                        )),
                        MergeOutcome::Completed(report) => {
                            if let Some(ref tl) = report.youtube_timeline {
                                let _ = tx.send(WorkerMessage::TimelineGenerated(tl.clone()));
                            }
                            if let Some(ref srt) = report.youtube_cc_srt {
                                let _ = tx.send(WorkerMessage::CcSrtGenerated(srt.clone()));
                            }
                            let missing_note = if report.skipped_missing.is_empty() {
                                String::new()
                            } else {
                                tf(
                                    "merge.skipped_missing",
                                    &[("count", &report.skipped_missing.len().to_string())],
                                )
                            };
                            Ok(tf(
                                "merge.done",
                                &[
                                    ("videos", &report.video_count.to_string()),
                                    ("photos", &report.photo_count.to_string()),
                                    ("transcoded", &report.transcoded_count.to_string()),
                                    ("audio", &report.audio_only_count.to_string()),
                                    ("missing", &missing_note),
                                    ("encoder", &report.encoder_used.label()),
                                ],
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
    ui.heading(t("settings.heading"))
        .on_hover_text(t("settings.hover"));
    ui.add_space(6.0);

    let field_w = (ui.available_width() - 320.0).max(160.0);
    let mut pick_req: Option<(PickerTarget, PickerKind)> = None;
    let busy = app.busy;

    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(t("settings.section_paths"));
        ui.add_space(4.0);
        egui::Grid::new("settings_paths")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                // 介面語言選擇（立即生效）
                ui.label(t("settings.label_language"));
                ui.horizontal(|ui| {
                    let cur_label = match i18n::parse_language_tag(&app.config.language) {
                        Some(lang) => lang.native_name().to_string(),
                        None => format!(
                            "{} ({})",
                            t("settings.lang_auto"),
                            i18n::current_language().native_name()
                        ),
                    };
                    let mut changed = false;
                    egui::ComboBox::from_id_salt("settings_language_combo")
                        .selected_text(cur_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_value(
                                    &mut app.config.language,
                                    "auto".to_string(),
                                    t("settings.lang_auto"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            for &lang in Language::ALL {
                                if ui
                                    .selectable_value(
                                        &mut app.config.language,
                                        lang.code().to_string(),
                                        lang.native_name(),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        });
                    if changed {
                        i18n::init_language(Some(&app.config.language));
                    }
                });
                ui.end_row();

                let mut sdk = app.config.sdk_exe_path.to_string_lossy().into_owned();
                ui.label("MediaSDK").on_hover_text(tip::sdk_exe());
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::TextEdit::singleline(&mut sdk).desired_width(field_w))
                        .on_hover_text(tip::sdk_exe())
                        .changed()
                    {
                        app.config.sdk_exe_path = PathBuf::from(sdk);
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::sdk_exe())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::SdkExePath,
                            PickerKind::OpenFile {
                                title: "Select MediaSDKTest executable",
                                win_filter: "Executable (*.exe)|*.exe|All files (*.*)|*.*",
                            },
                        ));
                    }
                });
                ui.end_row();

                let mut models = app.config.model_root_dir.to_string_lossy().into_owned();
                ui.label("models").on_hover_text(tip::models_dir());
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::TextEdit::singleline(&mut models).desired_width(field_w))
                        .on_hover_text(tip::models_dir())
                        .changed()
                    {
                        app.config.model_root_dir = PathBuf::from(models);
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::models_dir())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::ModelRootDir,
                            PickerKind::Folder {
                                title: "Select models folder",
                            },
                        ));
                    }
                });
                ui.end_row();

                let mut tmp = app.config.temp_root_dir.to_string_lossy().into_owned();
                ui.label(t("settings.label_temp_dir")).on_hover_text(tip::temp_dir());
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::TextEdit::singleline(&mut tmp).desired_width(field_w))
                        .on_hover_text(tip::temp_dir())
                        .changed()
                    {
                        app.config.temp_root_dir = PathBuf::from(tmp);
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::temp_dir())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::TempRootDir,
                            PickerKind::Folder {
                                title: "Select ASCII temp folder",
                            },
                        ));
                    }
                });
                ui.end_row();

                let mut out = app.config.output_dir.to_string_lossy().into_owned();
                ui.label(t("settings.label_output_dir")).on_hover_text(tip::output_dir());
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::TextEdit::singleline(&mut out).desired_width(field_w))
                        .on_hover_text(tip::output_dir())
                        .changed()
                    {
                        app.config.output_dir = PathBuf::from(out);
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::output_dir())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::OutputDir,
                            PickerKind::Folder {
                                title: "Select output folder",
                            },
                        ));
                    }
                });
                ui.end_row();

                ui.label("ffprobe").on_hover_text(tip::ffprobe());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config.ffprobe_path)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::ffprobe());
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::ffprobe())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::FfprobePath,
                            PickerKind::OpenFile {
                                title: "Select ffprobe executable",
                                win_filter: "Executable (*.exe)|*.exe|All files (*.*)|*.*",
                            },
                        ));
                    }
                });
                ui.end_row();

                ui.label("ffmpeg").on_hover_text(tip::ffmpeg());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config.ffmpeg_path)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::ffmpeg());
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::ffmpeg())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::FfmpegPath,
                            PickerKind::OpenFile {
                                title: "Select ffmpeg executable",
                                win_filter: "Executable (*.exe)|*.exe|All files (*.*)|*.*",
                            },
                        ));
                    }
                });
                ui.end_row();

                ui.label("ExifTool").on_hover_text(tip::exiftool());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config.exiftool_path)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::exiftool());
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::exiftool())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::ExiftoolPath,
                            PickerKind::OpenFile {
                                title: "Select ExifTool executable",
                                win_filter: "Executable (*.exe)|*.exe|All files (*.*)|*.*",
                            },
                        ));
                    }
                });
                ui.end_row();

                ui.label("spatial-media")
                    .on_hover_text(tip::spatial_media());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.spatial_media_text)
                            .desired_width(field_w),
                    )
                    .on_hover_text(tip::spatial_media());
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("app.browse")))
                        .on_hover_text(tip::spatial_media())
                        .clicked()
                    {
                        pick_req = Some((
                            PickerTarget::SpatialMediaPath,
                            PickerKind::Folder {
                                title: "Select spatial-media folder",
                            },
                        ));
                    }
                });
                ui.end_row();

                ui.label(t("settings.label_resolution")).on_hover_text(tip::output_size());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.output_size_text)
                            .desired_width(180.0)
                            .hint_text(t("settings.hint_auto")),
                    )
                    .on_hover_text(tip::output_size());
                    ui.menu_button(t("settings.btn_preset"), |ui| {
                        if ui.button(t("settings.res_auto")).clicked() {
                            app.output_size_text.clear();
                            ui.close_menu();
                        }
                        for (label, val) in [
                            ("3840x1920 (4K)", "3840x1920"),
                            ("5760x2880 (5.7K)", "5760x2880"),
                            ("7680x3840 (8K)", "7680x3840"),
                        ] {
                            if ui.button(label).clicked() {
                                app.output_size_text = val.to_string();
                                ui.close_menu();
                            }
                        }
                    });
                });
                ui.end_row();

                ui.label(t("settings.label_bitrate")).on_hover_text(tip::bitrate());
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut app.bitrate_text).desired_width(180.0))
                        .on_hover_text(tip::bitrate());
                    ui.menu_button(t("settings.btn_preset"), |ui| {
                        let auto_label = t("settings.bitrate_auto");
                        for (label, val) in [
                            (auto_label.as_str(), "0"),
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
        ui.strong(t("settings.section_quality"));
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.label(t("settings.label_stitch"))
                .on_hover_text(t("settings.stitch_hover"));
            ui.selectable_value(&mut p.stitch_type, StitchType::Optflow, "optflow")
                .on_hover_text(tip::stitch_optflow());
            ui.selectable_value(&mut p.stitch_type, StitchType::Aistitch, "aistitch")
                .on_hover_text(tip::stitch_aistitch());
            ui.selectable_value(&mut p.stitch_type, StitchType::Template, "template")
                .on_hover_text(tip::stitch_template());
            ui.selectable_value(&mut p.stitch_type, StitchType::Dynamicstitch, "dynamicstitch")
                .on_hover_text(tip::stitch_dynamic());
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(t("settings.label_hdr"))
                .on_hover_text(t("settings.hdr_hover"));
            ui.selectable_value(&mut p.hdr_mode, HdrMode::Off, t("settings.hdr_off"))
                .on_hover_text(tip::hdr_off());
            ui.selectable_value(&mut p.hdr_mode, HdrMode::Auto, t("settings.hdr_auto"))
                .on_hover_text(tip::hdr_auto());
            ui.selectable_value(&mut p.hdr_mode, HdrMode::DolbyVision, "Dolby Vision")
                .on_hover_text(tip::hdr_dolby());
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.enable_h265_encoder, "H.265")
                .on_hover_text(tip::h265());
            ui.checkbox(&mut p.enable_10bit, "10-bit")
                .on_hover_text(tip::ten_bit());
            ui.checkbox(&mut p.enable_deflicker, t("settings.chk_deflicker"))
                .on_hover_text(tip::deflicker());
            ui.checkbox(&mut p.enable_flowstate, t("settings.chk_flowstate"))
                .on_hover_text(tip::flowstate());
            ui.checkbox(&mut p.enable_directionlock, t("settings.chk_direction_lock"))
                .on_hover_text(tip::direction_lock());
            ui.checkbox(&mut p.enable_stitchfusion, t("settings.chk_stitch_fusion"))
                .on_hover_text(tip::stitch_fusion());
            ui.checkbox(&mut p.enable_denoise, t("settings.chk_denoise"))
                .on_hover_text(tip::denoise());
            ui.checkbox(&mut p.enable_defringe, t("settings.chk_defringe"))
                .on_hover_text(tip::defringe());
            ui.checkbox(&mut p.inject_spatial_media, t("settings.chk_spatial"))
                .on_hover_text(tip::spatial_media_inject());
            ui.checkbox(&mut p.preserve_camera_metadata, t("settings.chk_camera_meta"))
                .on_hover_text(tip::preserve_metadata());
        });
    });

    super::views_advanced::show_advanced_settings_sections(app, ui);

    ui.add_space(10.0);
    let dirty = app.is_settings_dirty();
    ui.horizontal(|ui| {
        if ui
            .button(t("app.save"))
            .on_hover_text(tip::save_config())
            .clicked()
        {
            if let Err(err) = app.save_settings_from_ui() {
                app.logs.push(tf("settings.save_err", &[("err", &err)]));
            }
        }
        if ui
            .button(t("app.reset"))
            .on_hover_text(tip::reset_config())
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
            i18n::init_language(Some(&app.config.language));
            app.logs.push(t("settings.reset_log"));
        }
        if dirty {
            ui.colored_label(
                egui::Color32::from_rgb(240, 190, 90),
                t("settings.unsaved"),
            )
            .on_hover_text(t("settings.unsaved_hover"));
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
