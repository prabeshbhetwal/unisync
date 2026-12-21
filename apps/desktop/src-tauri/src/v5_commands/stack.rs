//! Sequential Paste Stack (`FIFO` / `LIFO`) Tauri IPC commands (`CD-04`, `CD-07`).
//!
//! Replaces the legacy `920ms` `paste_sequential` sleep loop with stateful, user-paced
//! zero-focus pasting backed by [`crate::paste_stack::PasteStackState`].

use crate::overlay_windows;
use crate::paste_stack::{
    now_unix_ms, PasteStackMode, PasteStackPopResultDto, PasteStackStateDto,
};
use crate::AppState;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tracing::warn;
use uuid::Uuid;

fn notify_stack_changed(app: &AppHandle, state: &Arc<AppState>, dto: &PasteStackStateDto) {
    overlay_windows::emit_paste_stack_changed(app, dto);
    crate::sync_ambient_hud(app, state);
}

#[tauri::command]
pub fn get_paste_stack_state(state: State<'_, Arc<AppState>>) -> PasteStackStateDto {
    state.overlays.paste_stack_state_dto()
}

#[tauri::command]
pub fn arm_paste_stack(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    armed: bool,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let now = now_unix_ms();
    let dto = state.overlays.with_paste_stack(|stack| {
        if armed {
            stack.arm(now);
        } else {
            stack.disarm();
        }
        stack.to_state_dto(now)
    });
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub fn enqueue_paste_stack(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let rec = state.record(&item_id)?;
    let origin = state.peer_name_for(rec.origin_device_id);
    let dto = overlay_windows::enqueue_record_into_paste_stack(&state.overlays, &rec, origin, false)?;
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub fn dequeue_paste_stack(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let uuid = Uuid::parse_str(item_id.trim()).map_err(|e| e.to_string())?;
    let now = now_unix_ms();
    let dto = state.overlays.with_paste_stack(|stack| {
        let _ = stack.dequeue(uuid);
        stack.to_state_dto(now)
    });
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub fn set_paste_stack_mode(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    mode: PasteStackMode,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let now = now_unix_ms();
    let dto = state.overlays.with_paste_stack(|stack| {
        stack.set_mode(mode);
        stack.to_state_dto(now)
    });
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub fn load_paste_stack(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<String>,
    mode: Option<PasteStackMode>,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let mut records = Vec::with_capacity(item_ids.len());
    for id in &item_ids {
        let rec = state.record(id)?;
        let origin = state.peer_name_for(rec.origin_device_id);
        records.push((rec, origin, false));
    }
    let dto = overlay_windows::load_records_into_paste_stack(
        &state.overlays,
        mode.unwrap_or(PasteStackMode::Fifo),
        records,
    )?;
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(dto)
}

// A queued OTP may have been consumed, locally hidden, or expired since the stack
// was armed. Resolve against the same visible set used by explicit OTP paste.
pub(crate) fn live_stack_record(
    engine: &unisync_core::UniSyncEngine,
    item_id: Uuid,
    queued_as_otp: bool,
) -> Result<Option<unisync_protocol::PasteRecord>, String> {
    // DismissOtp removes the classification. Never fall back to pasting the
    // original message as ordinary text when the entry was queued as an OTP.
    if queued_as_otp {
        return crate::find_live_otp(engine, item_id);
    }
    let Some(record) = engine.storage().get_item(item_id).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if record.otp_info.is_some() {
        return crate::find_live_otp(engine, item_id);
    }
    Ok((!record.is_deleted).then_some(record))
}

/// Core async execution of zero-focus `Paste Next` shared by the IPC command, global hotkey
/// (`Ctrl+Alt+Shift+V` / `Control+Shift+V`), Wayland `owner_ipc` trigger, and `paste_sequential`.
pub async fn paste_stack_next_inner(
    app: &AppHandle,
    state: &Arc<AppState>,
    plain_text_only: bool,
) -> Result<PasteStackPopResultDto, String> {
    state.overlays.require_visible_content()?;
    let (item_id, result_dto, is_otp, fallback_codes) = {
        let _paste = state.paste_queue.enter().await;
        state.overlays.require_visible_content()?;

        let (popped_id, result_dto) = overlay_windows::pop_next_from_paste_stack(&state.overlays)?;
        notify_stack_changed(app, state, &result_dto.state);

        let Some(item_id) = popped_id else {
            return Ok(result_dto);
        };

        let eng_lookup = Arc::clone(&state.engine);
        let queued_as_otp = result_dto.popped.as_ref().is_some_and(|entry| entry.is_otp);
        let Some(rec) = tokio::task::spawn_blocking(move || {
            live_stack_record(&eng_lookup, item_id, queued_as_otp)
        })
        .await
        .map_err(|e| e.to_string())??
        else {
            return Ok(result_dto);
        };
        state.overlays.require_visible_content()?;

        let is_otp = rec.otp_info.is_some();
        let fallback_codes = rec
            .otp_info
            .as_ref()
            .map(|o| vec![o.code.clone(), o.normalized_code.clone()])
            .unwrap_or_default();

        if is_otp {
            let _ = crate::write_ephemeral_otp_clipboard(state, &rec).await?;
        } else {
            state.write_to_os_clipboard(rec, plain_text_only).await?;
        }

        // Dismiss quick-overlay if it was open when Paste Next was triggered.
        overlay_windows::hide_quick_overlay(app, &state.overlays);
        if let Some(main_win) = app.get_webview_window(overlay_windows::MAIN_WINDOW_LABEL) {
            if main_win.is_focused().unwrap_or(false) {
                let _ = main_win.hide();
            }
        }

        // Prefer live external foreground window (zero-focus paste from ambient HUD or global hotkey),
        // falling back to OverlayRuntimeState::last_target() / last_external_hwnd.
        #[cfg(windows)]
        {
            let live_fg = unisync_platform_windows::get_foreground_hwnd().unwrap_or(0);
            if live_fg != 0 && !overlay_windows::is_own_window_hwnd(app, live_fg) {
                let mut target = state.overlays.last_target();
                target.win_hwnd = live_fg;
                state.overlays.set_last_target(target);
            } else if state.overlays.last_target().win_hwnd == 0 {
                let fallback_hwnd = state.last_external_hwnd.load(std::sync::atomic::Ordering::Relaxed);
                if fallback_hwnd != 0 {
                    let mut target = state.overlays.last_target();
                    target.win_hwnd = fallback_hwnd;
                    state.overlays.set_last_target(target);
                }
            }
        }

        let paste = overlay_windows::restore_target_and_paste(&state.overlays);
        let result = if is_otp {
            crate::paste_with_otp_grace(
                &state.otp_paste_grace_until,
                item_id,
                crate::OTP_PASTE_GRACE_PERIOD,
                paste,
            )
            .await
        } else {
            paste.await
        };
        if let Err(err) = result {
            warn!(item_id = %item_id, error = %err, "paste_stack_next auto-paste fallback to clipboard only");
        }

        (item_id, result_dto, is_otp, fallback_codes)
    };

    if is_otp {
        let otp_cfg = state.engine.otp_config();
        let _ = state.engine.consume_otp(item_id, false).await;
        if otp_cfg.burn_after_paste {
            let st_clear = state.clone();
            let app_clear = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::clear_tracked_otp_clipboard(&st_clear, item_id, fallback_codes).await;
                let _ = app_clear.emit(
                    "otp-expired",
                    crate::OtpExpiredEventDto {
                        item_id: item_id.to_string(),
                        is_otp: true,
                    },
                );
                crate::sync_ambient_hud(&app_clear, &st_clear);
                st_clear.request_tray_refresh();
            });
        }
        crate::sync_ambient_hud(app, state);
        state.request_tray_refresh();
        let _ = app.emit("unisync://changed", ());
    }

    Ok(result_dto)
}

#[tauri::command]
pub async fn paste_stack_next(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    plain_text_only: Option<bool>,
) -> Result<PasteStackPopResultDto, String> {
    paste_stack_next_inner(&app, state.inner(), plain_text_only.unwrap_or(false)).await
}

#[tauri::command]
pub fn clear_paste_stack(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let now = now_unix_ms();
    let dto = state.overlays.with_paste_stack(|stack| {
        stack.clear();
        stack.to_state_dto(now)
    });
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub fn undo_paste_stack_pop(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let now = now_unix_ms();
    let dto = state.overlays.with_paste_stack(|stack| {
        let _ = stack.undo_last_pop(now);
        stack.to_state_dto(now)
    });
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(dto)
}

/// Replaces legacy `920ms` `paste_sequential` sleep loop (`CD-07`):
/// loads all items into [`crate::paste_stack::PasteStackState`] in FIFO order, arms the stack,
/// shows the Ambient HUD Paste Stack pill, and triggers the first item paste cleanly.
pub async fn paste_sequential_via_stack(
    app: &AppHandle,
    state: &Arc<AppState>,
    item_ids: Vec<String>,
    plain_text_only: bool,
) -> Result<(), String> {
    state.overlays.require_visible_content()?;
    let mut records = Vec::with_capacity(item_ids.len());
    for id in &item_ids {
        let rec = state.record(id)?;
        let origin = state.peer_name_for(rec.origin_device_id);
        records.push((rec, origin, false));
    }
    if records.is_empty() {
        return Ok(());
    }

    let loaded_dto = overlay_windows::load_records_into_paste_stack(
        &state.overlays,
        PasteStackMode::Fifo,
        records,
    )?;
    notify_stack_changed(app, state, &loaded_dto);

    // Pop and paste the first item immediately; subsequent items are user-paced via Paste Next (`CD-07`).
    let _ = paste_stack_next_inner(app, state, plain_text_only).await?;
    Ok(())
}
