//! Sequential Paste Stack (`FIFO` / `LIFO`) Tauri IPC commands (`CD-04`, `CD-07`).
//!
//! Replaces the legacy `920ms` `paste_sequential` sleep loop with stateful, user-paced
//! zero-focus pasting backed by [`crate::paste_stack::PasteStackState`].

use crate::overlay_windows;
use crate::paste_stack::{
    now_unix_ms, PasteStackItemDto, PasteStackMode, PasteStackPasteOutcome, PasteStackPopResultDto,
    PasteStackState, PasteStackStateDto,
};
use crate::AppState;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use unisync_protocol::PasteType;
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
pub async fn enqueue_paste_stack(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
) -> Result<PasteStackStateDto, String> {
    state.overlays.require_visible_content()?;
    let rec = state.record(&item_id)?;
    let origin = state.peer_name_for(rec.origin_device_id);
    let concealed = crate::is_password_manager_record(&rec);
    let dto =
        overlay_windows::enqueue_record_into_paste_stack(&state.overlays, &rec, origin, concealed)?;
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
pub async fn load_paste_stack(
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
        let concealed = crate::is_password_manager_record(&rec);
        records.push((rec, origin, concealed));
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
    let result = paste_next_from(app, state, plain_text_only, None).await;
    if let Err(message) = &result {
        let _ = app.emit(
            "unisync://paste-stack-result",
            serde_json::json!({ "outcome": "failed", "message": message }),
        );
    }
    result
}

async fn paste_next_from(
    app: &AppHandle,
    state: &Arc<AppState>,
    plain_text_only: bool,
    source: Option<&str>,
) -> Result<PasteStackPopResultDto, String> {
    state.overlays.require_visible_content()?;
    let target = crate::paste_target::select(app, state, source);
    let unchanged = |outcome, message: Option<String>| {
        if let Some(message) = message.as_ref() {
            let _ = app.emit(
                "unisync://paste-stack-result",
                serde_json::json!({ "outcome": outcome, "message": message }),
            );
        }
        PasteStackPopResultDto {
            popped: None,
            state: state.overlays.paste_stack_state_dto(),
            outcome,
            message,
        }
    };
    let (item_id, result_dto, is_otp, burn, fallback_codes) = {
        let paste_guard = state.paste_lock.lock().await;
        state.overlays.require_visible_content()?;
        let now = now_unix_ms();
        let (next, pruned) = state.overlays.with_paste_stack(|stack| {
            let pruned = stack.prune_expired(now).then(|| stack.to_state_dto(now));
            (stack.next_unexpired(now), pruned)
        });
        if let Some(dto) = pruned {
            notify_stack_changed(app, state, &dto);
        }
        let Some(entry) = next else {
            return Ok(unchanged(PasteStackPasteOutcome::Empty, None));
        };
        let item_id = entry.item_id;
        let queued_as_otp = entry.is_otp;
        let engine = Arc::clone(&state.engine);
        let Some(rec) = tokio::task::spawn_blocking(move || {
            crate::load_stack_candidate(&engine, item_id, queued_as_otp)
        })
        .await
        .map_err(|err| err.to_string())??
        else {
            return Ok(unchanged(
                PasteStackPasteOutcome::Missing,
                Some(
                    "This item is no longer available. Remove it from the stack to continue."
                        .into(),
                ),
            ));
        };
        state.overlays.require_visible_content()?;

        let is_otp = rec.otp_info.is_some();
        let fallback_codes = if is_otp {
            crate::write_ephemeral_otp_clipboard(state, &rec).await?;
            let otp = rec
                .otp_info
                .as_ref()
                .expect("record was classified as an OTP");
            vec![otp.code.clone(), otp.normalized_code.clone()]
        } else {
            state.write_to_os_clipboard(rec, plain_text_only).await?;
            Vec::new()
        };

        state.overlays.require_visible_content()?;
        let paste = crate::paste_target::send(app, state, source, target);
        let result = if is_otp {
            crate::send_otp_paste_with_grace(
                &paste_guard,
                &state.otp_paste_grace_until,
                crate::OTP_PASTE_GRACE_PERIOD,
                item_id,
                paste,
            )
            .await
        } else {
            paste.await
        };
        if let Err(message) = result {
            return Ok(unchanged(PasteStackPasteOutcome::CopiedOnly, Some(message)));
        }

        let mut result = state
            .overlays
            .with_paste_stack(|stack| stack.finish_paste(&entry, now_unix_ms()));
        notify_stack_changed(app, state, &result.state);
        let burn = if is_otp {
            match crate::consume_pasted_otp(&state.engine, &paste_guard, item_id).await {
                Ok(burn) => burn,
                Err(_) => {
                    let message = "Pasted. UniSync could not mark the one-time code as used.";
                    result.message = Some(message.into());
                    let _ = app.emit(
                        "unisync://paste-stack-result",
                        serde_json::json!({ "outcome": "pasted", "message": message }),
                    );
                    false
                }
            }
        } else {
            false
        };
        (item_id, result, is_otp, burn, fallback_codes)
    };

    if is_otp {
        if burn {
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
    window: WebviewWindow,
    state: State<'_, Arc<AppState>>,
    plain_text_only: Option<bool>,
) -> Result<PasteStackPopResultDto, String> {
    paste_next_from(
        &app,
        state.inner(),
        plain_text_only.unwrap_or(false),
        Some(window.label()),
    )
    .await
}

/// Only text can be joined. Codes keep their own, shorter-lived way to the clipboard.
fn can_join(primary_type: PasteType, is_code: bool) -> bool {
    !is_code && !matches!(primary_type, PasteType::Image | PasteType::File)
}

/// What a joined copy did. `copied` counts the clips in the text, whatever the queue holds now.
#[derive(Debug, Clone, serde::Serialize)]
pub struct JoinedCopyDto {
    pub copied: usize,
    pub state: PasteStackStateDto,
}

/// Takes the copied entries out of the queue. Entries queued again meanwhile stay, and an emptied
/// queue is turned off but keeps its undo entry.
fn remove_copied(
    stack: &mut PasteStackState,
    copied: &[PasteStackItemDto],
    now_ms: i64,
) -> PasteStackStateDto {
    let current = stack.to_state_dto(now_ms);
    for item in copied {
        if current.items.iter().any(|queued| {
            queued.item_id == item.item_id && queued.enqueued_at_ms == item.enqueued_at_ms
        }) {
            if let Ok(id) = Uuid::parse_str(&item.item_id) {
                stack.dequeue(id);
            }
        }
    }
    if stack.is_empty() {
        stack.disarm();
    }
    stack.to_state_dto(now_ms)
}

#[tauri::command]
pub async fn copy_paste_stack_joined(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    separator: String,
) -> Result<JoinedCopyDto, String> {
    if !matches!(separator.as_str(), "\n" | "\t" | ", ") {
        return Err("Choose a newline, tab, or comma separator.".into());
    }
    let _paste_guard = state.paste_lock.lock().await;
    state.overlays.require_visible_content()?;
    let mut snapshot = state.overlays.paste_stack_state_dto();
    if snapshot.items.is_empty() {
        return Ok(JoinedCopyDto {
            copied: 0,
            state: snapshot,
        });
    }
    if snapshot.mode == PasteStackMode::Lifo {
        snapshot.items.reverse();
    }
    let mut texts = Vec::new();
    let mut copied = Vec::new();
    for item in snapshot.items {
        if item.is_otp {
            continue;
        }
        let id = Uuid::parse_str(&item.item_id).map_err(|err| err.to_string())?;
        let record = crate::load_stack_candidate(&state.engine, id, false)?
            .ok_or("An item in the stack is unavailable. Remove it and try again.")?;
        if !can_join(record.primary_type, record.otp_info.is_some()) {
            continue;
        }
        let text = crate::build_plugin_input(&state.engine, record)
            .await?
            .text
            .ok_or("The text of a queued clip is unavailable. Remove it and try again.")?;
        texts.push(text);
        copied.push(item);
    }
    if texts.is_empty() {
        return Err("Only text clips can be joined.".into());
    }
    state.overlays.require_visible_content()?;
    let record = crate::plain_clipboard_record(state.engine.device_id(), texts.join(&separator));
    state.write_to_os_clipboard(record, true).await?;
    let now = now_unix_ms();
    let dto = state
        .overlays
        .with_paste_stack(|stack| remove_copied(stack, &copied, now));
    notify_stack_changed(&app, state.inner(), &dto);
    Ok(JoinedCopyDto {
        copied: copied.len(),
        state: dto,
    })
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
    source: &str,
) -> Result<(), String> {
    state.overlays.require_visible_content()?;
    let mut records = Vec::with_capacity(item_ids.len());
    for id in &item_ids {
        let rec = state.record(id)?;
        let origin = state.peer_name_for(rec.origin_device_id);
        let concealed = crate::is_password_manager_record(&rec);
        records.push((rec, origin, concealed));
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

    // Attempt the first paste immediately. Paste Next handles the remaining entries.
    let first = paste_next_from(app, state, plain_text_only, Some(source)).await?;
    if matches!(
        first.outcome,
        PasteStackPasteOutcome::CopiedOnly | PasteStackPasteOutcome::Missing
    ) {
        Err(first.message.unwrap_or_else(|| "The first item could not be pasted.".into()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paste_stack::{PasteStackEntry, UndoOutcome};

    fn entry(label: &str) -> PasteStackEntry {
        PasteStackEntry {
            item_id: Uuid::now_v7(),
            preview_label: label.into(),
            is_otp: false,
            expires_at_ms: None,
            is_concealed: false,
        }
    }

    #[test]
    fn joining_the_last_entry_turns_the_queue_off_and_keeps_undo() {
        let mut stack = PasteStackState::new();
        let first = entry("first");
        stack.enqueue(first.clone(), 1_000);
        stack.enqueue(entry("second"), 1_000);
        stack.pop_next(2_000);
        let copied = stack.to_state_dto(2_500).items;
        assert_eq!(copied.len(), 1);

        let state = remove_copied(&mut stack, &copied, 3_000);

        assert!(state.items.is_empty());
        assert!(!state.armed);
        assert!(state.can_undo_last_pop);
        assert!(matches!(
            stack.undo_last_pop(3_500),
            UndoOutcome::Restored { entry, .. } if entry.item_id == first.item_id
        ));
    }

    #[test]
    fn an_entry_queued_again_during_the_copy_stays() {
        let mut stack = PasteStackState::new();
        let clip = entry("clip");
        stack.enqueue(clip.clone(), 1_000);
        let copied = stack.to_state_dto(1_000).items;
        stack.dequeue(clip.item_id);
        stack.enqueue(clip, 2_000);

        let state = remove_copied(&mut stack, &copied, 2_500);

        assert_eq!(state.items.len(), 1);
        assert!(state.armed);
    }

    #[test]
    fn only_text_that_is_not_a_code_can_be_joined() {
        assert!(can_join(PasteType::Text, false));
        assert!(can_join(PasteType::Url, false));
        assert!(!can_join(PasteType::Text, true));
        assert!(!can_join(PasteType::Image, false));
        assert!(!can_join(PasteType::File, false));
    }
}
