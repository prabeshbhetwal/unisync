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
use std::time::Duration;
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

/// Core async execution of zero-focus `Paste Next` shared by the IPC command, global hotkey
/// (`Ctrl+Alt+Shift+V` / `Control+Shift+V`), Wayland `owner_ipc` trigger, and `paste_sequential`.
pub async fn paste_stack_next_inner(
    app: &AppHandle,
    state: &Arc<AppState>,
    plain_text_only: bool,
) -> Result<PasteStackPopResultDto, String> {
    state.overlays.require_visible_content()?;
    let (item_id, result_dto, is_otp, fallback_codes) = {
        let _paste = state.paste_lock.lock().await;
        state.overlays.require_visible_content()?;

        let (popped_id, result_dto) = overlay_windows::pop_next_from_paste_stack(&state.overlays)?;
        notify_stack_changed(app, state, &result_dto.state);

        let Some(item_id) = popped_id else {
            return Ok(result_dto);
        };

        let eng_lookup = Arc::clone(&state.engine);
        let rec = match tokio::task::spawn_blocking(move || eng_lookup.storage().get_item(item_id))
            .await
            .map_err(|e| e.to_string())?
        {
            Ok(Some(record)) if !record.is_deleted => record,
            Ok(_) => return Ok(result_dto),
            Err(err) => return Err(err.to_string()),
        };

        let is_otp = rec.otp_info.is_some();
        if is_otp
            && !is_paste_stack_otp_still_live(
                &rec,
                u64::try_from(now_unix_ms()).unwrap_or(0),
            )
        {
            return Ok(result_dto);
        }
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

        if let Err(err) = overlay_windows::restore_target_and_paste(&state.overlays).await {
            warn!(item_id = %item_id, error = %err, "paste_stack_next auto-paste fallback to clipboard only");
        } else if is_otp {
            // Record the shared 350ms paste grace deadline BEFORE releasing `paste_lock` so an
            // immediate burn/Delete/expiry event cannot wipe the clipboard before the target reads it.
            crate::record_otp_paste_grace(
                &state.otp_paste_grace_until,
                item_id,
                std::time::Instant::now() + crate::OTP_PASTE_GRACE_PERIOD,
            );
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
                tokio::time::sleep(Duration::from_millis(350)).await;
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

/// Returns `true` iff a queued OTP record in Paste Stack is still active, unconsumed,
/// non-deleted, and unexpired at `now_ms`.
pub(crate) fn is_paste_stack_otp_still_live(
    record: &unisync_protocol::PasteRecord,
    now_ms: u64,
) -> bool {
    crate::event_pump::is_unconsumed_active_otp(record)
        && !record.expires_at_ms.is_some_and(|exp| exp <= now_ms)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_engine;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;
    use unisync_core::{OtpCaptureInput, OtpConfig};
    use unisync_protocol::{OtpChannel, PlatformKind};

    #[tokio::test]
    async fn paste_stack_skips_consumed_otp_and_defers_immediate_burn_during_grace() {
        let (_dir, engine) = test_engine("PasteStack-M4-OtpGrace", PlatformKind::Windows).await;
        engine
            .set_otp_config(OtpConfig {
                enabled: true,
                burn_after_paste: true,
                auto_clear_clipboard_on_expiry: true,
                ..Default::default()
            })
            .expect("enable burn_after_paste");

        // 1. Consumed (but unburned) OTP must fail `is_paste_stack_otp_still_live`.
        let consumed_otp = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your GitHub verification code is 551122".into(),
                title: Some("GitHub".into()),
                sender: Some("GitHub".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp")
            .expect("otp extracted");
        assert!(is_paste_stack_otp_still_live(
            &consumed_otp,
            u64::try_from(now_unix_ms()).unwrap_or(0)
        ));
        let _ = engine.consume_otp(consumed_otp.id, false).await;
        let reloaded = engine
            .storage()
            .get_item(consumed_otp.id)
            .expect("get item")
            .expect("item still present when burn=false");
        assert!(
            !reloaded.is_deleted,
            "consumed without burn remains non-deleted"
        );
        assert!(
            !is_paste_stack_otp_still_live(
                &reloaded,
                u64::try_from(now_unix_ms()).unwrap_or(0)
            ),
            "consumed-but-unburned OTP must NOT be pasted by Paste Stack"
        );

        // 2. Live OTP pasted from Paste Stack records the shared 350ms grace deadline so an
        //    immediate Delete/burn waits until after the grace period elapses.
        let live_otp = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your Stripe verification code is 994411".into(),
                title: Some("Stripe".into()),
                sender: Some("Stripe".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture live otp")
            .expect("live otp extracted");
        let paste_lock = Arc::new(tokio::sync::Mutex::new(()));
        let tracked = Arc::new(Mutex::new(crate::otp_bridge::TrackedClipboardOtps::default()));
        let paste_grace = Arc::new(Mutex::new(HashMap::<Uuid, Instant>::new()));

        let paste_done_at = {
            let _guard = paste_lock.lock().await;
            crate::lock_unpoisoned(&tracked).track(live_otp.id, "994411", "994411");
            crate::record_otp_paste_grace(
                &paste_grace,
                live_otp.id,
                Instant::now() + crate::OTP_PASTE_GRACE_PERIOD,
            );
            Instant::now()
        };

        let cleared_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let eng_c = Arc::clone(&engine);
        let pl_c = Arc::clone(&paste_lock);
        let tr_c = Arc::clone(&tracked);
        let pg_c = Arc::clone(&paste_grace);
        let ca_c = Arc::clone(&cleared_at);
        let id = live_otp.id;
        let clear_task = tokio::spawn(async move {
            crate::clear_tracked_otp_clipboard_with(
                &eng_c,
                &pl_c,
                &tr_c,
                &pg_c,
                id,
                vec!["994411".into()],
                move |_codes| async move {
                    *crate::lock_unpoisoned(&ca_c) = Some(Instant::now());
                },
            )
            .await;
        });

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            crate::lock_unpoisoned(&cleared_at).is_none(),
            "immediate Delete/burn after Paste Stack OTP paste must NOT clear before 350ms grace"
        );
        clear_task.await.expect("clear task finished");
        let cleared_instant = crate::lock_unpoisoned(&cleared_at)
            .expect("clipboard cleared after grace period elapsed");
        assert!(
            cleared_instant.duration_since(paste_done_at) >= Duration::from_millis(300),
            "clear must honor full 350ms paste grace window"
        );

        engine.shutdown();
    }
}
