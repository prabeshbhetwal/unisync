//! Lean 4-Label Window Orchestration (`CD-12`), Multi-Action Global Hotkeys (`CD-01`–`CD-05`),
//! and `15m` Drag-Out Staging (`CD-15`) Tauri IPC commands.

use crate::hotkeys::{self, HotkeyPrefs};
use crate::overlay_windows::{
    self, DragStageItem, OverlayMode, OverlayOpenPartialPayload, OverlayOpenPayload,
    ShelfPopoverAnchorRect, ShelfPopoverMode, StagedDragResult,
};
use crate::paste_stack::now_unix_ms;
use crate::{
    lock_unpoisoned, read_unpoisoned, remote_host, write_desktop_prefs_to_dir, write_unpoisoned,
    AppState,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use unisync_protocol::PasteType;
use uuid::Uuid;

#[tauri::command]
pub fn get_content_hidden(state: State<'_, Arc<AppState>>) -> bool {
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
pub fn open_quick_overlay(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    mut payload: OverlayOpenPayload,
) -> Result<(), String> {
    if payload.work_safe.is_none() {
        payload.work_safe = Some(state.engine.get_spaces_state().work_safe);
    }
    let _ = overlay_windows::open_quick_overlay(&app, &state.overlays, payload)?;
    Ok(())
}

#[tauri::command]
pub fn hide_quick_overlay(app: AppHandle, state: State<'_, Arc<AppState>>) {
    overlay_windows::hide_quick_overlay(&app, &state.overlays);
}

#[tauri::command]
pub fn switch_quick_overlay_mode(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    mode: OverlayMode,
    payload: Option<OverlayOpenPartialPayload>,
) -> Result<(), String> {
    let mut partial = payload.unwrap_or_default();
    if partial.work_safe.is_none() {
        partial.work_safe = Some(state.engine.get_spaces_state().work_safe);
    }
    let _ = overlay_windows::switch_quick_overlay_mode(&app, &state.overlays, mode, Some(partial))?;
    Ok(())
}

#[tauri::command]
pub fn open_shelf_popover(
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
    hotkeys::migrate_from_legacy_hotkey(&prefs.hotkey, prefs.hotkeys.clone())
}

#[tauri::command]
pub async fn set_hotkey_prefs(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    prefs: HotkeyPrefs,
) -> Result<HotkeyPrefs, String> {
    hotkeys::validate_hotkey_prefs(&prefs)?;

    let st = state.inner().clone();
    let app_for_reg = app.clone();
    let next_hotkeys = prefs.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let _writer = lock_unpoisoned(&st.prefs_writer);
        if st.shutting_down.load(Ordering::Acquire) {
            return Err("Desktop host is shutting down.".into());
        }
        let prev_prefs = read_unpoisoned(&st.prefs).clone();
        let prev_hotkeys = prev_prefs.effective_hotkeys();

        let report = hotkeys::register_hotkey_prefs_with_shutdown(
            &app_for_reg,
            &next_hotkeys,
            &st.shutting_down,
            |app_handle, action| {
                crate::handle_hotkey_action(app_handle, action);
            },
        )?;
        let (any_registered, effective_preset) =
            remote_host::evaluate_hotkey_registration(&next_hotkeys, &Ok(report));

        let mut candidate = prev_prefs;
        candidate.hotkey = next_hotkeys.legacy_hotkey();
        candidate.hotkeys = Some(next_hotkeys);

        if let Err(err) = write_desktop_prefs_to_dir(&st.data_dir, &candidate) {
            if st.shutting_down.load(Ordering::Acquire) {
                lock_unpoisoned(&st.effective_os).hotkey_preset = None;
                return Err("Desktop host is shutting down.".into());
            }
            let rb_result = hotkeys::register_hotkey_prefs_with_shutdown(
                &app_for_reg,
                &prev_hotkeys,
                &st.shutting_down,
                |app_handle, action| {
                    crate::handle_hotkey_action(app_handle, action);
                },
            );
            let (rb_any, rb_preset) =
                remote_host::evaluate_hotkey_registration(&prev_hotkeys, &rb_result);
            st.hotkey_registered.store(rb_any, Ordering::Relaxed);
            lock_unpoisoned(&st.effective_os).hotkey_preset = rb_preset;
            return Err(err);
        }

        *write_unpoisoned(&st.prefs) = candidate;
        st.hotkey_registered
            .store(any_registered, Ordering::Relaxed);
        lock_unpoisoned(&st.effective_os).hotkey_preset = effective_preset;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;

    if !prefs.experimental_auto_pop {
        let now = now_unix_ms();
        let stack_dto = state.overlays.with_paste_stack(|stack| {
            let _ = stack.set_auto_pop_experimental(false, now);
            stack.to_state_dto(now)
        });
        overlay_windows::emit_paste_stack_changed(&app, &stack_dto);
    }

    let _ = app.emit("unisync://changed", ());
    Ok(prefs)
}

fn extension_for_mime(mime: Option<&str>) -> &'static str {
    match mime.unwrap_or("") {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        _ => "png",
    }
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
                for path in paths {
                    if path.is_file() {
                        stage_items.push(DragStageItem::ExistingFile {
                            source_path: path,
                            display_name: None,
                        });
                    } else if path.exists() {
                        direct_staged_dirs.push(path.to_string_lossy().to_string());
                    }
                }
            }
            PasteType::Image => {
                let image_rep = rec
                    .representations
                    .iter()
                    .find(|r| r.rep_type == PasteType::Image);
                let ext = extension_for_mime(image_rep.map(|r| r.mime_type.as_str()));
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
