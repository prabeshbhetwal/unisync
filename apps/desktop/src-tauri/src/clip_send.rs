use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use tauri::{State, WebviewWindow};
use unisync_core::TransferStatus;
use unisync_protocol::{DeviceId, PasteRecord, PasteType, SpaceId};
use uuid::Uuid;

use super::{native_security, overlay_windows, AppState, STAGING_TTL};

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum ClipSendResult {
    TransferStarted,
    HistoryDelivered,
    HistoryPending,
    Failed { error: String },
}

#[tauri::command]
pub(crate) async fn send_clips_to_peer(
    window: WebviewWindow,
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<Uuid>,
    device_id: String,
) -> Result<Vec<ClipSendResult>, String> {
    let peer = DeviceId::from_hex(&device_id).map_err(|error| error.to_string())?;
    let work_window = window.label() == overlay_windows::WORK_OVERLAY_LABEL;
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    for id in item_ids.into_iter().filter(|id| seen.insert(*id)) {
        results.push(match send_clip(&state, id, peer, work_window).await {
            Ok(result) => result,
            Err(error) => ClipSendResult::Failed { error },
        });
    }
    Ok(results)
}

fn visible_record(state: &AppState, id: Uuid, work_window: bool) -> Result<PasteRecord, String> {
    state.overlays.require_visible_content()?;
    let work_only = work_window || state.engine.get_spaces_state().work_safe;
    state
        .engine
        .storage()
        .visible_item(id)
        .map_err(|error| error.to_string())?
        .filter(|(_, space)| !work_only || *space == SpaceId::Work)
        .map(|(record, _)| record)
        .ok_or_else(|| "Clipboard item is no longer available".into())
}

async fn send_clip(
    state: &AppState,
    id: Uuid,
    peer: DeviceId,
    work_window: bool,
) -> Result<ClipSendResult, String> {
    let record = visible_record(state, id, work_window)?;
    if !matches!(record.primary_type, PasteType::Image | PasteType::File) {
        return state
            .engine
            .sync_clip_to_peer(id, peer)
            .await
            .map(|delivered| {
                if delivered {
                    ClipSendResult::HistoryDelivered
                } else {
                    ClipSendResult::HistoryPending
                }
            })
            .map_err(|error| error.to_string());
    }

    let _staging = state.clip_send_staging.read().await;
    if let Some(pending) = state.engine.pending_clip_transfer(peer, id) {
        if pending.status == TransferStatus::Failed {
            if let Err(error) = state.engine.retry_transfer(pending.transfer_id).await {
                // A reconnect can have resumed the worker before Retry took the lock.
                if !state
                    .engine
                    .get_transfer(pending.transfer_id)
                    .is_some_and(|t| {
                        matches!(
                            t.status,
                            TransferStatus::Offered
                                | TransferStatus::Transferring
                                | TransferStatus::Completed
                        )
                    })
                {
                    return Err(error.to_string());
                }
            }
        }
        return Ok(ClipSendResult::TransferStarted);
    }
    let root = staging_root(&state.data_dir);
    let stage = tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&root)?;
        tempfile::tempdir_in(root)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;

    let paths = if record.primary_type == PasteType::File {
        state
            .engine
            .stage_file_bundle(&record, stage.path())
            .await
            .map_err(|error| error.to_string())?
    } else {
        vec![stage_image(&state.engine, &record, stage.path()).await?]
    };
    visible_record(state, id, work_window)?;

    // The offer is journaled before the await returns. Keep its sources across app shutdown
    // and until the native transfer engine no longer needs them for streaming or recovery.
    let stage_path = stage.keep();
    if let Err(error) = state
        .engine
        .send_clip_files_to_peer(peer, paths, None, vec![id])
        .await
    {
        // A failure after journaling can still have a retryable receipt.
        if state
            .engine
            .retained_transfer_stages(&staging_root(&state.data_dir))
            .is_ok_and(|retained| !retained.contains(&stage_path))
        {
            let _ = tokio::fs::remove_dir_all(stage_path).await;
        }
        return Err(error.to_string());
    }
    Ok(ClipSendResult::TransferStarted)
}

async fn stage_image(
    engine: &Arc<unisync_core::UniSyncEngine>,
    record: &PasteRecord,
    stage: &Path,
) -> Result<PathBuf, String> {
    let image = record
        .representations
        .iter()
        .find(|rep| rep.rep_type == PasteType::Image)
        .ok_or("This clip has no original image")?;
    let extension =
        super::v5_commands::overlay::extension_for_image_mime(&image.mime_type).unwrap_or("bin");
    let path = stage.join(format!(
        "image-{}.{extension}",
        record.created_hlc.physical_ms
    ));
    if let Some(blob) = &image.blob_ref {
        return engine
            .pull_remote_blob_to_path(
                record.id,
                blob.blob_hash,
                blob.total_size_bytes,
                Some(record.origin_device_id),
                &path,
            )
            .await
            .map_err(|error| error.to_string());
    }
    let bytes = image
        .inline_data
        .as_deref()
        .ok_or("This clip has no original image")?;
    tokio::fs::write(&path, bytes)
        .await
        .map_err(|error| error.to_string())?;
    Ok(path)
}

fn staging_root(data_dir: &Path) -> PathBuf {
    // Clipboard drag and preview staging have short time limits that cannot own transfer sources.
    data_dir.join("clip-send-staging")
}

pub(crate) fn prune_staging(state: &AppState) -> usize {
    let Ok(_exclusive) = state.clip_send_staging.try_write() else {
        return 0;
    };
    // One interrupted send must not pin the temporary files of every other send.
    let root = staging_root(&state.data_dir);
    let Ok(retained) = state.engine.retained_transfer_stages(&root) else {
        return 0;
    };
    native_security::prune_stale_staging_dirs_if(&root, STAGING_TTL, |path| {
        !retained.contains(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_engine;
    use unisync_core::ClipboardProbe;
    use unisync_protocol::PlatformKind;

    #[tokio::test]
    async fn stages_original_image_bytes_instead_of_thumbnail() {
        let (_dir, engine) = test_engine("Desktop clip send", PlatformKind::Windows).await;
        let original = include_bytes!("../icons/128x128.png");
        let thumbnail = include_bytes!("../icons/32x32.png");
        let clip = engine
            .capture_manual_image(
                original.to_vec(),
                "image/png".into(),
                Some(128),
                Some(128),
                Some(thumbnail.to_vec()),
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let stage = tempfile::tempdir().unwrap();
        let path = stage_image(&engine, &clip, stage.path()).await.unwrap();
        assert_eq!(path.extension().unwrap(), "png");
        assert_eq!(std::fs::read(&path).unwrap().as_slice(), original);
        engine.shutdown();
    }
}
