//! Lean 4-Label Window Orchestration (`CD-12`), Multi-Action Global Hotkeys (`CD-01`–`CD-05`),
//! and `15m` Drag-Out Staging (`CD-15`) Tauri IPC commands.

use crate::hotkeys::{self, HotkeyPrefs, HotkeyRegistrationReport, TargetPlatform};
use crate::overlay_windows::{
    self, DragStageItem, OverlayMode, OverlayOpenPartialPayload, OverlayOpenPayload,
    ShelfPopoverAnchorRect, ShelfPopoverMode, StagedDragResult, WorkOverlayOpen,
};
use crate::paste_stack::now_unix_ms;
use crate::{
    lock_unpoisoned, read_unpoisoned, remote_host, write_desktop_prefs_to_dir, write_unpoisoned,
    AppState, DesktopPrefs,
};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tauri::{AppHandle, Emitter, State};
use unisync_protocol::PasteType;
use uuid::Uuid;

#[tauri::command]
pub fn get_content_hidden(window: tauri::WebviewWindow, state: State<'_, Arc<AppState>>) -> bool {
    if window.label() == overlay_windows::AMBIENT_HUD_LABEL {
        state.request_ambient_hud_sync();
    }
    state.overlays.content_hidden()
}

#[tauri::command]
pub async fn set_content_hidden(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    hidden: bool,
) -> Result<(), String> {
    if window.label() != overlay_windows::MAIN_WINDOW_LABEL {
        return Err("Change content visibility in the main window".into());
    }
    // Serialize privacy transitions with present_overlay without blocking the UI thread.
    let main_app = app.clone();
    let main_state = state.inner().clone();
    let (done, completion) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let runtime = &main_state.overlays;
        runtime.set_content_hidden(hidden);
        if hidden {
            overlay_windows::hide_quick_overlay(&main_app, runtime);
            overlay_windows::hide_shelf_popover(&main_app, runtime);
            overlay_windows::hide_ambient_hud(&main_app, runtime);
        }
        let _ = done.send(main_app.emit("unisync://content-hidden", hidden));
    })
    .map_err(|err| err.to_string())?;
    completion
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;
    if !hidden {
        crate::sync_ambient_hud(&app, state.inner());
    }
    Ok(())
}

#[tauri::command]
pub async fn open_quick_overlay(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    payload: OverlayOpenPayload,
) -> Result<(), String> {
    overlay_windows::open_quick_overlay(&app, &state.overlays, payload)
}

#[tauri::command]
pub async fn resize_quick_overlay_stack(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    logical_height: f64,
    peek_open: bool,
) -> Result<(), String> {
    if !logical_height.is_finite() || !(1.0..=1000.0).contains(&logical_height) {
        return Err("Invalid Copied Stack height.".into());
    }
    if !overlay_windows::QUICK_OVERLAY_LABELS.contains(&window.label()) {
        return Err("Resize must come from Copied Stack.".into());
    }
    overlay_windows::resize_quick_overlay_stack(&window, &state.overlays, logical_height, peek_open)
}

#[tauri::command]
pub fn pending_work_overlay(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
) -> Option<WorkOverlayOpen> {
    if window.label() == overlay_windows::WORK_OVERLAY_LABEL {
        overlay_windows::pending_work_overlay(&state.overlays)
    } else {
        None
    }
}

#[tauri::command]
pub fn acknowledge_work_overlay(window: tauri::WebviewWindow, id: u64) -> Result<(), String> {
    if window.label() != overlay_windows::WORK_OVERLAY_LABEL {
        return Err("Acknowledgement must come from the Work Safe overlay.".into());
    }
    overlay_windows::acknowledge_work_overlay(window, id)
}

#[tauri::command]
pub async fn resize_ambient_hud(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    logical_height: f64,
) -> Result<(), String> {
    if !logical_height.is_finite() || !(1.0..=5000.0).contains(&logical_height) {
        return Err("Invalid pop-up height.".into());
    }
    overlay_windows::resize_ambient_hud(&app, &state.overlays, logical_height);
    Ok(())
}

/// Returns whether macOS currently allows UniSync to paste automatically without showing a prompt.
#[tauri::command]
pub async fn check_paste_permission() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(|| unisync_platform_macos::is_accessibility_trusted(false))
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(true)
    }
}

/// Shows the macOS prompt that lets UniSync paste. Returns whether pasting is already allowed.
#[tauri::command]
pub async fn request_paste_permission() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(|| unisync_platform_macos::is_accessibility_trusted(true))
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(true)
    }
}

#[tauri::command]
pub fn hide_quick_overlay(app: AppHandle, state: State<'_, Arc<AppState>>) {
    overlay_windows::hide_quick_overlay(&app, &state.overlays);
}

#[tauri::command]
pub async fn switch_quick_overlay_mode(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    mode: OverlayMode,
    payload: Option<OverlayOpenPartialPayload>,
) -> Result<(), String> {
    overlay_windows::switch_quick_overlay_mode(&app, &state.overlays, mode, payload)
}

#[tauri::command]
pub async fn open_shelf_popover(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    mut mode: ShelfPopoverMode,
    anchor_rect: Option<ShelfPopoverAnchorRect>,
) -> Result<(), String> {
    if let ShelfPopoverMode::QuickLook {
        ref item_id,
        ref mut item,
    } = mode
    {
        if item.is_none() && !item_id.trim().is_empty() {
            if let Ok(rec) = state.record(item_id) {
                let dto = state.record_to_dto(&rec);
                if let Ok(val) = serde_json::to_value(dto) {
                    *item = Some(val);
                }
            }
        }
    }
    overlay_windows::open_shelf_popover(&app, &state.overlays, &mode, anchor_rect)
}

#[tauri::command]
pub fn hide_shelf_popover(app: AppHandle, state: State<'_, Arc<AppState>>) {
    overlay_windows::hide_shelf_popover(&app, &state.overlays);
}

#[tauri::command]
pub fn focus_main_item(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
) -> Result<(), String> {
    overlay_windows::hide_shelf_popover(&app, &state.overlays);
    overlay_windows::hide_quick_overlay(&app, &state.overlays);
    let trimmed = item_id.trim();
    let id_opt = (!trimmed.is_empty()).then_some(trimmed);
    overlay_windows::focus_main_window(&app, id_opt)
}

#[tauri::command]
pub fn get_hotkey_prefs(state: State<'_, Arc<AppState>>) -> HotkeyPrefs {
    let prefs = read_unpoisoned(&state.prefs);
    let mut hotkeys = hotkeys::migrate_from_legacy_hotkey(&prefs.hotkey, prefs.hotkeys.clone());
    hotkeys.experimental_auto_pop = false;
    hotkeys
}

/// Atomically validates, registers, persists, and commits local hotkey preferences under
/// `prefs_writer`.
///
/// On ANY partial or total OS shortcut registration failure (or disk persistence failure),
/// rolls back to `prev_hotkeys`, updates `hotkey_registered` and `effective_os.hotkey_preset`
/// honestly from the rollback result, leaves persisted and in-memory preferences unchanged, and
/// returns `Err(...)` describing the failure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_local_hotkey_prefs_transactional<F>(
    prefs_lock: &Arc<RwLock<DesktopPrefs>>,
    prefs_writer: &Arc<Mutex<()>>,
    data_dir: &Path,
    hotkey_registered: &Arc<AtomicBool>,
    effective_os: &Arc<Mutex<remote_host::EffectiveOsSettings>>,
    shutting_down: &Arc<AtomicBool>,
    next_hotkeys: HotkeyPrefs,
    platform: TargetPlatform,
    mut register_fn: F,
) -> Result<HotkeyPrefs, String>
where
    F: FnMut(&HotkeyPrefs) -> Result<HotkeyRegistrationReport, String>,
{
    hotkeys::validate_hotkey_prefs_for_platform(&next_hotkeys, platform)?;
    if shutting_down.load(Ordering::Acquire) {
        return Err("Desktop host is shutting down.".into());
    }
    let _writer = lock_unpoisoned(prefs_writer);
    if shutting_down.load(Ordering::Acquire) {
        return Err("Desktop host is shutting down.".into());
    }

    let prev_prefs = read_unpoisoned(prefs_lock).clone();
    let prev_hotkeys = prev_prefs.effective_hotkeys();

    let reg_result = register_fn(&next_hotkeys);
    if shutting_down.load(Ordering::Acquire) {
        lock_unpoisoned(effective_os).hotkey_preset = None;
        return Err("Desktop host is shutting down.".into());
    }

    let report = match reg_result {
        Ok(report) => report,
        Err(err) => {
            let rb_result = register_fn(&prev_hotkeys);
            let (rb_any, rb_preset) = remote_host::evaluate_hotkey_registration_for_platform(
                &prev_hotkeys,
                platform,
                &rb_result,
            );
            hotkey_registered.store(rb_any, Ordering::Relaxed);
            lock_unpoisoned(effective_os).hotkey_preset = rb_preset;
            return Err(err);
        }
    };

    let expected = next_hotkeys.bindings().len();
    if !report.failed.is_empty() || report.registered.len() != expected {
        let rb_result = register_fn(&prev_hotkeys);
        let (rb_any, rb_preset) = remote_host::evaluate_hotkey_registration_for_platform(
            &prev_hotkeys,
            platform,
            &rb_result,
        );
        hotkey_registered.store(rb_any, Ordering::Relaxed);
        lock_unpoisoned(effective_os).hotkey_preset = rb_preset;
        let msg = if report.failed.is_empty() {
            format!(
                "Only {} of {} shortcuts registered with the OS.",
                report.registered.len(),
                expected
            )
        } else {
            report
                .failed
                .into_iter()
                .map(|(_, e)| e)
                .collect::<Vec<_>>()
                .join("; ")
        };
        return Err(msg);
    }

    let (any_registered, effective_preset) = remote_host::evaluate_hotkey_registration_for_platform(
        &next_hotkeys,
        platform,
        &Ok(report),
    );

    let mut candidate = prev_prefs;
    candidate.hotkey = next_hotkeys.legacy_hotkey();
    candidate.hotkeys = Some(next_hotkeys.clone());

    if let Err(err) = write_desktop_prefs_to_dir(data_dir, &candidate) {
        if shutting_down.load(Ordering::Acquire) {
            lock_unpoisoned(effective_os).hotkey_preset = None;
            return Err("Desktop host is shutting down.".into());
        }
        let rb_result = register_fn(&prev_hotkeys);
        let (rb_any, rb_preset) = remote_host::evaluate_hotkey_registration_for_platform(
            &prev_hotkeys,
            platform,
            &rb_result,
        );
        hotkey_registered.store(rb_any, Ordering::Relaxed);
        lock_unpoisoned(effective_os).hotkey_preset = rb_preset;
        return Err(err);
    }

    *write_unpoisoned(prefs_lock) = candidate;
    hotkey_registered.store(any_registered, Ordering::Relaxed);
    lock_unpoisoned(effective_os).hotkey_preset = effective_preset;
    Ok(next_hotkeys)
}

#[tauri::command]
pub async fn set_hotkey_prefs(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    prefs: HotkeyPrefs,
) -> Result<HotkeyPrefs, String> {
    if prefs.experimental_auto_pop {
        return Err("Auto-pop is unavailable. Use Paste Next to paste queued items.".into());
    }
    hotkeys::validate_hotkey_prefs(&prefs)?;

    let st = state.inner().clone();
    let app_for_reg = app.clone();
    let next_hotkeys = prefs.clone();
    let saved = tokio::task::spawn_blocking(move || -> Result<HotkeyPrefs, String> {
        apply_local_hotkey_prefs_transactional(
            &st.prefs,
            &st.prefs_writer,
            &st.data_dir,
            &st.hotkey_registered,
            &st.effective_os,
            &st.shutting_down,
            next_hotkeys,
            TargetPlatform::current(),
            |hotkeys_to_bind| {
                hotkeys::register_hotkey_prefs_with_shutdown(
                    &app_for_reg,
                    hotkeys_to_bind,
                    &st.shutting_down,
                    |app_handle, action| {
                        crate::handle_hotkey_action(app_handle, action);
                    },
                )
            },
        )
    })
    .await
    .map_err(|e| e.to_string())??;

    if !saved.experimental_auto_pop {
        let now = now_unix_ms();
        let stack_dto = state.overlays.with_paste_stack(|stack| {
            let _ = stack.set_auto_pop_experimental(false, now);
            stack.to_state_dto(now)
        });
        overlay_windows::emit_paste_stack_changed(&app, &stack_dto);
    }

    let _ = app.emit("unisync://changed", ());
    Ok(saved)
}

pub(crate) fn extension_for_image_mime(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/heic" => "heic",
        "image/heif" => "heif",
        _ => return None,
    })
}

#[tauri::command]
pub async fn stage_items_for_drag(
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<String>,
) -> Result<StagedDragResult, String> {
    state.overlays.require_visible_content()?;
    if item_ids.is_empty() {
        return overlay_windows::stage_items_for_drag(&state.data_dir, &[]);
    }

    let mut stage_items: Vec<DragStageItem> = Vec::new();
    let mut direct_staged_dirs: Vec<String> = Vec::new();

    for (idx, item_id) in item_ids.iter().enumerate() {
        state.overlays.require_visible_content()?;
        let rec = state.record(item_id)?;
        let rec = unisync_core::UniSyncEngine::large_image_file(&rec).unwrap_or(rec);
        match rec.primary_type {
            PasteType::File => {
                state.overlays.require_visible_content()?;
                // Stage file bundles into a `drag-` prefixed subfolder so the 15m drag GC sweeps them.
                let bundle_dir = state
                    .data_dir
                    .join("staging")
                    .join(format!("{}files-{}", overlay_windows::DRAG_STAGING_BATCH_PREFIX, Uuid::now_v7()));
                let paths = state
                    .engine
                    .stage_file_bundle(&rec, &bundle_dir)
                    .await
                    .map_err(|e| e.to_string())?;
                let received = rec.origin_device_id != state.engine.device_id();
                for path in paths {
                    if path.is_file() {
                        stage_items.push(DragStageItem::ExistingFile {
                            source_path: path,
                            display_name: None,
                            received,
                        });
                    } else if path.exists() {
                        let staged = path.to_string_lossy().to_string();
                        if received {
                            tokio::task::spawn_blocking(move || {
                                crate::file_actions::mark_received(&path)
                            })
                            .await
                            .map_err(|err| err.to_string())?
                            .map_err(|err| format!("Could not mark the received folder: {err}"))?;
                        }
                        direct_staged_dirs.push(staged);
                    }
                }
            }
            PasteType::Image => {
                let image_rep = rec
                    .representations
                    .iter()
                    .find(|r| r.rep_type == PasteType::Image);
                let ext = image_rep.and_then(|r| extension_for_image_mime(&r.mime_type)).unwrap_or("png");
                let filename = image_rep
                    .and_then(|r| r.blob_ref.as_ref())
                    .and_then(|b| b.file_name.clone())
                    .unwrap_or_else(|| format!("unisync-image-{}.{ext}", idx + 1));
                let bytes = if let Some(bref) = image_rep.and_then(|r| r.blob_ref.as_ref()) {
                    state
                        .engine
                        .pull_remote_blob(
                            rec.id,
                            bref.blob_hash,
                            bref.total_size_bytes,
                            Some(rec.origin_device_id),
                        )
                        .await
                        .map_err(|e| e.to_string())?
                } else if let Some(inline) = image_rep.and_then(|r| r.inline_data.clone()) {
                    inline
                } else {
                    continue;
                };
                stage_items.push(DragStageItem::Bytes { filename, bytes });
            }
            PasteType::Html => {
                let html = rec
                    .representations
                    .iter()
                    .find(|r| r.rep_type == PasteType::Html)
                    .and_then(|r| r.inline_data.as_ref())
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .or_else(|| rec.plain_text_preview())
                    .unwrap_or_default();
                stage_items.push(DragStageItem::Text {
                    filename: format!("unisync-clip-{}.html", idx + 1),
                    text: html,
                });
            }
            PasteType::Url => {
                let url = rec.plain_text_preview().unwrap_or_default();
                stage_items.push(DragStageItem::Text {
                    filename: format!("unisync-link-{}.txt", idx + 1),
                    text: url,
                });
            }
            _ => {
                let text = rec.plain_text_preview().unwrap_or_default();
                stage_items.push(DragStageItem::Text {
                    filename: format!("unisync-clip-{}.txt", idx + 1),
                    text,
                });
            }
        }
    }

    let state = state.inner().clone();
    let mut result = tokio::task::spawn_blocking(move || {
        state.overlays.require_visible_content()?;
        overlay_windows::stage_items_for_drag(&state.data_dir, &stage_items)
    })
    .await
    .map_err(|e| e.to_string())??;

    result.staged_paths.extend(direct_staged_dirs);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::{HotkeyAction, HotkeyPresetId};

    fn read_saved_prefs(dir: &Path) -> DesktopPrefs {
        let raw = std::fs::read_to_string(dir.join("desktop_prefs.json"))
            .expect("read desktop_prefs.json");
        serde_json::from_str(&raw).expect("parse desktop_prefs.json")
    }

    #[test]
    fn mf_partial_local_hotkey_registration_failure_rolls_back_and_returns_error() {
        let dir = tempfile::tempdir().unwrap();
        let platform = TargetPlatform::Windows;

        let initial_hotkeys = HotkeyPrefs::for_preset(HotkeyPresetId::Standard, platform);
        let initial_prefs = DesktopPrefs {
            hotkey: initial_hotkeys.legacy_hotkey(),
            hotkeys: Some(initial_hotkeys.clone()),
            ..DesktopPrefs::default()
        };
        write_desktop_prefs_to_dir(dir.path(), &initial_prefs).unwrap();

        let prefs_lock = Arc::new(RwLock::new(initial_prefs));
        let prefs_writer = Arc::new(Mutex::new(()));
        let hotkey_registered = Arc::new(AtomicBool::new(true));
        let effective_os = Arc::new(Mutex::new(remote_host::EffectiveOsSettings::new(
            Some(false),
            Some(HotkeyPresetId::Standard),
        )));
        let shutting_down = Arc::new(AtomicBool::new(false));

        // 1. Attempt to switch locally to PlainTextPurist; QuickShelf fails to register (partial failure).
        let target = HotkeyPrefs::for_preset(HotkeyPresetId::PlainTextPurist, platform);
        let mut reg_calls: Vec<HotkeyPrefs> = Vec::new();
        let err = apply_local_hotkey_prefs_transactional(
            &prefs_lock,
            &prefs_writer,
            dir.path(),
            &hotkey_registered,
            &effective_os,
            &shutting_down,
            target.clone(),
            platform,
            |hk| {
                reg_calls.push(hk.clone());
                if hk.preset == HotkeyPresetId::PlainTextPurist {
                    Ok(HotkeyRegistrationReport {
                        registered: vec![HotkeyAction::CopiedStack, HotkeyAction::PasteNext],
                        failed: vec![(
                            HotkeyAction::QuickShelf,
                            "failed registering Quick Shelf ('Alt+Shift+S'): already in use".into(),
                        )],
                    })
                } else {
                    Ok(HotkeyRegistrationReport {
                        registered: hk.bindings().into_iter().map(|(a, _)| a).collect(),
                        failed: Vec::new(),
                    })
                }
            },
        )
        .expect_err("partial registration failure must return Err instead of claiming success");

        assert!(
            err.contains("Quick Shelf") && err.contains("Alt+Shift+S"),
            "error should describe failed shortcut: {err}"
        );
        // Must have attempted target, then rolled back to previous Standard hotkeys.
        assert_eq!(reg_calls.len(), 2);
        assert_eq!(reg_calls[0].preset, HotkeyPresetId::PlainTextPurist);
        assert_eq!(reg_calls[1], initial_hotkeys);

        // Neither in-memory prefs nor disk prefs may contain the failed preset.
        assert_eq!(
            read_unpoisoned(&prefs_lock).effective_hotkeys(),
            initial_hotkeys
        );
        assert_eq!(
            read_saved_prefs(dir.path()).effective_hotkeys(),
            initial_hotkeys
        );
        assert!(hotkey_registered.load(Ordering::Relaxed));
        assert_eq!(
            lock_unpoisoned(&effective_os).hotkey_preset,
            Some(HotkeyPresetId::Standard)
        );

        // 2. If BOTH partial registration AND rollback fail, effective_os.hotkey_preset MUST
        //    honestly become None (and failed prefs still must not persist).
        let target2 = HotkeyPrefs::for_preset(HotkeyPresetId::StackOnly, platform);
        let err2 = apply_local_hotkey_prefs_transactional(
            &prefs_lock,
            &prefs_writer,
            dir.path(),
            &hotkey_registered,
            &effective_os,
            &shutting_down,
            target2,
            platform,
            |hk| {
                if hk.preset == HotkeyPresetId::StackOnly {
                    Ok(HotkeyRegistrationReport {
                        registered: vec![HotkeyAction::PasteNext],
                        failed: vec![(
                            HotkeyAction::CopiedStack,
                            "failed registering Quick Copied Stack".into(),
                        )],
                    })
                } else {
                    // Rollback also partially fails!
                    Ok(HotkeyRegistrationReport {
                        registered: vec![HotkeyAction::CopiedStack],
                        failed: vec![(HotkeyAction::QuickShelf, "rollback conflict".into())],
                    })
                }
            },
        )
        .expect_err("partial failure must error even when rollback fails");
        assert!(err2.contains("Quick Copied Stack"));
        assert_eq!(
            read_unpoisoned(&prefs_lock).effective_hotkeys(),
            initial_hotkeys
        );
        assert_eq!(
            read_saved_prefs(dir.path()).effective_hotkeys(),
            initial_hotkeys
        );
        assert!(hotkey_registered.load(Ordering::Relaxed));
        assert_eq!(
            lock_unpoisoned(&effective_os).hotkey_preset,
            None,
            "failed rollback must surface effective_os.hotkey_preset = None"
        );

        // 3. Full registration of customized shortcuts succeeds, persists, and sets
        //    effective_os.hotkey_preset = None (never advertises customized Standard as canonical).
        let mut custom = HotkeyPrefs::for_preset(HotkeyPresetId::Standard, platform);
        custom.quick_shelf = "Ctrl+Shift+K".into();
        let saved = apply_local_hotkey_prefs_transactional(
            &prefs_lock,
            &prefs_writer,
            dir.path(),
            &hotkey_registered,
            &effective_os,
            &shutting_down,
            custom.clone(),
            platform,
            |hk| {
                Ok(HotkeyRegistrationReport {
                    registered: hk.bindings().into_iter().map(|(a, _)| a).collect(),
                    failed: Vec::new(),
                })
            },
        )
        .expect("full registration of customized shortcuts must succeed");
        assert_eq!(saved, custom);
        assert_eq!(read_saved_prefs(dir.path()).effective_hotkeys(), custom);
        assert!(hotkey_registered.load(Ordering::Relaxed));
        assert_eq!(lock_unpoisoned(&effective_os).hotkey_preset, None);
    }
}
