//! Bind staged mobile exports to the original clips whose sharing rules we checked.

use super::*;
use crate::transfer::CollectedTransfer;

impl UniSyncEngine {
    /// Staging can flatten folders and rename colliding files. Compare the full
    /// multiset of contents, including repeated files, independently of paths.
    /// Run on a blocking thread. The journal tracks file identity after staging.
    pub(super) fn verify_clip_export(
        &self,
        item_ids: &[Uuid],
        manifest: &CollectedTransfer,
    ) -> Result<(), EngineError> {
        let incomplete = || {
            EngineError::State(
                "Could not verify every original. Prepare the selection again.".into(),
            )
        };
        let mut expected = Vec::new();
        let mut rich = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if manifest.skipped_count != 0 {
            return Err(incomplete());
        }
        for &id in item_ids {
            if !seen.insert(id) {
                return Err(incomplete());
            }
            let (record, _) = self.storage.visible_item(id)?.ok_or_else(incomplete)?;
            if record.primary_type == PasteType::File {
                let entries = self.cached_file_entries(&record).ok_or_else(incomplete)?;
                if entries.is_empty() {
                    expected.push(self.file_component(&record, 0).ok_or_else(incomplete)?);
                } else {
                    expected.extend(
                        entries
                            .iter()
                            .filter(|e| !e.is_dir)
                            .map(|e| (e.blake3, e.size_bytes)),
                    );
                }
                continue;
            }
            let find = |kind| record.representations.iter().find(|r| r.rep_type == kind);
            if record.primary_type == PasteType::Image {
                expected.push(
                    find(PasteType::Image)
                        .and_then(original)
                        .ok_or_else(incomplete)?,
                );
            } else if let Some(plain) = [PasteType::Text, PasteType::Url, PasteType::Color]
                .into_iter()
                .find_map(find)
            {
                expected.push(original(plain).ok_or_else(incomplete)?);
            } else {
                // item_text may hydrate HTML from a local file or a peer, or
                // fall back to RTF. Verify what was actually staged, independently
                // of which blobs happen to be cached now.
                match (
                    find(PasteType::Html).and_then(original),
                    find(PasteType::Rtf).and_then(original),
                ) {
                    (Some(html), Some(rtf)) if html != rtf => rich.push([html, rtf]),
                    (Some(content), _) | (None, Some(content)) => expected.push(content),
                    (None, None) => return Err(incomplete()),
                }
            }
        }
        if expected.len() + rich.len() != manifest.sources.len() {
            return Err(incomplete());
        }
        let mut staged = HashMap::<Original, usize>::new();
        for source in manifest.sources.values() {
            *staged
                .entry(BlobStore::hash_local_file(source)?)
                .or_default() += 1;
        }
        for required in expected {
            let count = staged.get_mut(&required).ok_or_else(incomplete)?;
            *count = count.checked_sub(1).ok_or_else(incomplete)?;
        }
        if !match_rich_exports(staged, &rich) {
            return Err(incomplete());
        }
        Ok(())
    }
}

type Original = ([u8; 32], u64);

fn original(rep: &PasteRepresentation) -> Option<Original> {
    if let Some(blob) = &rep.blob_ref {
        return Some((blob.blob_hash, blob.total_size_bytes));
    }
    let bytes = rep.inline_data.as_deref()?;
    Some((*blake3::hash(bytes).as_bytes(), bytes.len() as u64))
}

/// Assign one staged original to each rich-only clip. Two clips can have
/// identical HTML but different RTF, so a greedy choice can strand the next
/// clip. Each assignment remembers the other format it could use instead.
fn match_rich_exports(mut available: HashMap<Original, usize>, choices: &[[Original; 2]]) -> bool {
    let mut alternatives = HashMap::<Original, Vec<Original>>::new();
    for &[html, rtf] in choices {
        alternatives.entry(html).or_default().push(rtf);
        let mut stack = vec![html];
        let mut parent = HashMap::from([(html, None)]);
        loop {
            let Some(mut key) = stack.pop() else {
                return false;
            };
            if let Some(count) = available.get_mut(&key).filter(|n| **n > 0) {
                *count -= 1;
                // Reassign prior choices along the path to the available file.
                while let Some(prev) = parent[&key] {
                    let options = alternatives.get_mut(&prev).expect("recorded choice");
                    let pos = options
                        .iter()
                        .position(|k| *k == key)
                        .expect("recorded format");
                    options.swap_remove(pos);
                    alternatives.entry(key).or_default().push(prev);
                    key = prev;
                }
                break;
            }
            for &other in alternatives.get(&key).into_iter().flatten() {
                if let std::collections::hash_map::Entry::Vacant(slot) = parent.entry(other) {
                    slot.insert(Some(key));
                    stack.push(other);
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::transfer_recovery_tests::config;
    use tempfile::tempdir;

    #[test]
    fn rich_exports_use_each_original_once_even_with_shared_contents() {
        let a = ([1; 32], 42);
        let b = ([2; 32], 42);
        let c = ([3; 32], 42);
        let d = ([4; 32], 42);
        let choices = [[a, b], [b, c], [a, d]];
        assert!(match_rich_exports(
            HashMap::from([(a, 1), (b, 1), (c, 1)]),
            &choices
        ));
        assert!(match_rich_exports(
            HashMap::from([(a, 2), (c, 1)]),
            &choices
        ));
        assert!(!match_rich_exports(
            HashMap::from([(a, 1), (c, 2)]),
            &choices
        ));
    }

    #[tokio::test]
    async fn unavailable_optional_html_allows_only_the_original_rtf_fallback() {
        let root = tempdir().unwrap();
        let engine = UniSyncEngine::start(config(root.path(), "Phone"))
            .await
            .unwrap();
        let rtf = br"{\rtf1 original contents}";
        let mut record = engine
            .capture_local_text(
                "Plain".into(),
                Some("H".repeat(130_000)),
                Some(rtf.to_vec()),
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        record.id = Uuid::now_v7();
        record
            .representations
            .retain(|rep| rep.rep_type != PasteType::Text);
        let html = record
            .representations
            .iter_mut()
            .find(|r| r.rep_type == PasteType::Html)
            .unwrap();
        html.blob_ref.as_mut().unwrap().blob_hash = [0x52; 32];
        engine
            .storage
            .insert_or_merge_paste(&record, &[], false)
            .unwrap();
        let file = root.path().join("clip.rtf");
        std::fs::write(&file, rtf).unwrap();
        let manifest = collect_transfer_manifest(std::slice::from_ref(&file)).unwrap();
        engine.verify_clip_export(&[record.id], &manifest).unwrap();
        std::fs::write(&file, b"another document").unwrap();
        assert!(engine.verify_clip_export(&[record.id], &manifest).is_err());
        engine.shutdown();
    }

    #[tokio::test]
    async fn validates_mixed_export_as_a_multiset_and_rejects_stale_text() {
        let root = tempdir().unwrap();
        let engine = UniSyncEngine::start(config(root.path(), "Phone"))
            .await
            .unwrap();
        let first = root.path().join("one.bin");
        let second = root.path().join("two.bin");
        std::fs::write(&first, b"same bytes").unwrap();
        std::fs::write(&second, b"same bytes").unwrap();
        let bundle = engine
            .capture_manual_files(
                vec![first.clone(), second.clone()],
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let text = "Text saved with a note";
        let clip = engine
            .capture_private_text(text.into(), &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        let staged = root.path().join("Clip-2.txt");
        std::fs::write(&staged, text).unwrap();
        let ids = [bundle.id, clip.id];
        let manifest =
            collect_transfer_manifest(&[staged.clone(), second.clone(), first.clone()]).unwrap();
        engine.verify_clip_export(&ids, &manifest).unwrap();
        assert!(engine
            .verify_clip_export(&[bundle.id, bundle.id], &manifest)
            .is_err());
        let partial = collect_transfer_manifest(&[staged.clone(), first]).unwrap();
        assert!(engine.verify_clip_export(&ids, &partial).is_err());
        std::fs::write(&second, b"same count").unwrap();
        assert!(engine.verify_clip_export(&ids, &manifest).is_err());
        std::fs::write(&second, b"same bytes").unwrap();
        assert!(engine
            .edit_text(clip.id, "An edit".into(), None)
            .await
            .unwrap());
        assert!(engine.verify_clip_export(&ids, &manifest).is_err());
        std::fs::write(&staged, b"An edit").unwrap();
        let updated =
            collect_transfer_manifest(&[second, staged, root.path().join("one.bin")]).unwrap();
        engine.verify_clip_export(&ids, &updated).unwrap();
        engine.shutdown();
    }
}
