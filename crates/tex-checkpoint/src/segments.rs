//! Disk envelope v3 only. VM snapshot JSON, semantic fingerprints and the
//! public bundle serializer retain their frozen, inline event arrays.
use std::collections::HashMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, Serializer};
use tex_vm::SharedRenderEventPrefix;

use super::{CheckpointBundle, CheckpointPage, StoredCheckpoint, StoredSnapshotAttachment};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EventCursor {
    segment: usize,
    end: usize,
}

// The distinct entries key prevents a relabelled v3 payload from being read as
// a v2 bundle with empty sinks. There is one cursor per semantic sink, including
// empty prefixes, in checkpoint order.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Payload<C, P, E> {
    vm_semantic_epoch: u32,
    entries: Vec<C>,
    pages: P,
    event_segments: Vec<E>,
    event_cursors: Vec<EventCursor>,
}

pub(super) type ReadPayload =
    Payload<StoredCheckpoint, Vec<CheckpointPage>, SharedRenderEventPrefix>;
pub(super) type WritePayload<'a> =
    Payload<WithoutEvents<'a>, &'a [CheckpointPage], &'a SharedRenderEventPrefix>;

pub(super) struct WithoutEvents<'a>(&'a StoredCheckpoint);

impl Serialize for WithoutEvents<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Keep at most one extra VM state alive while streaming to gzip. The
        // potentially large event vector remains shared throughout the clone.
        let StoredSnapshotAttachment::Legacy(original) = &self.0.attachment else {
            return self.0.serialize(serializer);
        };
        if original.semantic_sink.is_none() {
            return self.0.serialize(serializer);
        }
        let mut snapshot = original.clone();
        if let Some(sink) = &mut snapshot.semantic_sink {
            sink.events = SharedRenderEventPrefix::default();
        }
        super::StoredCheckpointWriteWire {
            meta: &self.0.meta,
            snapshot: Some(&snapshot),
            versioned_snapshot: None,
        }
        .serialize(serializer)
    }
}

impl<'a> WritePayload<'a> {
    pub(super) fn plan(bundle: &'a CheckpointBundle) -> Option<Self> {
        let mut event_segments: Vec<&SharedRenderEventPrefix> = Vec::new();
        let mut event_cursors = Vec::new();
        let mut ids = HashMap::new();
        let mut shared = false;
        for checkpoint in &bundle.checkpoints {
            let snapshot = match &checkpoint.attachment {
                StoredSnapshotAttachment::None => continue,
                StoredSnapshotAttachment::Legacy(snapshot) => snapshot,
                // Leave the separate versioned snapshot lane on v2.
                StoredSnapshotAttachment::Versioned(_) => return None,
            };
            let Some(sink) = &snapshot.semantic_sink else {
                continue;
            };
            let prefix = &sink.events;
            // All nonempty views start at the first element of an immutable
            // vector. Its address is an in-process key only, never persisted.
            let key = (!prefix.is_empty()).then(|| prefix.as_slice().as_ptr());
            let segment = *ids
                .entry(key)
                .and_modify(|_| shared |= !prefix.is_empty())
                .or_insert_with(|| {
                    event_segments.push(prefix);
                    event_segments.len() - 1
                });
            let longest = &mut event_segments[segment];
            if prefix.len() > longest.len() {
                // Never serialize unreferenced events past a visible cursor.
                *longest = prefix;
            }
            event_cursors.push(EventCursor {
                segment,
                end: prefix.len(),
            });
        }
        shared.then(|| Self {
            vm_semantic_epoch: bundle.vm_semantic_epoch,
            entries: bundle.checkpoints.iter().map(WithoutEvents).collect(),
            pages: &bundle.pages,
            event_segments,
            event_cursors,
        })
    }
}

impl ReadPayload {
    pub(super) fn restore(mut self) -> Result<CheckpointBundle> {
        let mut cursors = self.event_cursors.into_iter();
        // Allocate from actual decoded segments, never from untrusted cursor
        // values. Each attached prefix is an Arc view, not a copy or a chain.
        let mut fully_referenced = vec![false; self.event_segments.len()];
        for checkpoint in &mut self.entries {
            let snapshot = match &mut checkpoint.attachment {
                StoredSnapshotAttachment::None => continue,
                StoredSnapshotAttachment::Legacy(snapshot) => snapshot,
                StoredSnapshotAttachment::Versioned(_) => {
                    anyhow::bail!("unexpected versioned snapshot in segmented checkpoint")
                }
            };
            let Some(sink) = &mut snapshot.semantic_sink else {
                continue;
            };
            ensure!(
                sink.events.is_empty(),
                "segmented checkpoint contains inline events"
            );
            let cursor = cursors
                .next()
                .ok_or_else(|| anyhow::anyhow!("missing event cursor"))?;
            let segment = self
                .event_segments
                .get(cursor.segment)
                .ok_or_else(|| anyhow::anyhow!("invalid event segment index"))?;
            sink.events = segment
                .prefix(cursor.end)
                .ok_or_else(|| anyhow::anyhow!("event cursor extends past its segment"))?;
            fully_referenced[cursor.segment] |= cursor.end == segment.len();
        }
        ensure!(cursors.next().is_none(), "unexpected extra event cursor");
        ensure!(
            fully_referenced.into_iter().all(|used| used),
            "unreferenced event segment or suffix"
        );
        Ok(CheckpointBundle {
            vm_semantic_epoch: self.vm_semantic_epoch,
            checkpoints: self.entries,
            pages: self.pages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SnapshotWriteMode, build_checkpoint_bundle_with_snapshots, checkpoint_is_replay_safe,
        load_checkpoint_bundle, load_checkpoint_bundle_with_limit,
        save_checkpoint_bundle_with_policy_and_limit_and_stats, save_checkpoint_bundle_with_stats,
    };
    use camino::Utf8PathBuf;
    use tex_tokens::ControlSequenceInterner;
    use tex_vm::{Vm, compile_format_snapshot};

    fn bundle() -> CheckpointBundle {
        let mut interner = ControlSequenceInterner::new();
        let preamble = compile_format_snapshot(&mut interner, r"\def\word{saved}");
        let mut source = Vm::new(&mut interner);
        source.enable_render_event_capture();
        let events: SharedRenderEventPrefix = source
            .run_plain(
                r"\begin{document}One two three four five six seven eight nine.\end{document}",
            )
            .render_events
            .into();
        assert!(events.len() > 8);
        let prefixes = [
            events.prefix(3).unwrap(),
            events.prefix(8).unwrap(),
            events.prefix(5).unwrap(),
            events.prefix(0).unwrap(),
            events[..3].to_vec().into(),
        ];
        let snapshots = prefixes
            .into_iter()
            .map(|prefix| {
                let mut vm = Vm::new(&mut interner);
                vm.enable_render_event_capture();
                vm.set_shared_render_event_prefix(prefix);
                vm.snapshot()
            })
            .collect::<Vec<_>>();
        let pages = (0..snapshots.len())
            .map(|index| CheckpointPage {
                page_id: format!("p{index}"),
                index,
                content_hash: format!("hash{index}"),
                text_start_utf8: index as u32,
                text_end_utf8: index as u32 + 1,
            })
            .collect::<Vec<_>>();
        build_checkpoint_bundle_with_snapshots(
            1,
            &preamble,
            "preamble",
            0,
            &pages,
            &snapshots,
            &[1, 2, 3, 4, 5],
            &[],
        )
        .unwrap()
    }

    fn events(checkpoint: &StoredCheckpoint) -> &SharedRenderEventPrefix {
        &checkpoint
            .snapshot_for_restore()
            .unwrap()
            .state()
            .semantic_sink
            .as_ref()
            .unwrap()
            .events
    }

    #[test]
    fn disk_segments_restore_shared_views_without_changing_vm_json_or_replay_identity() {
        let original = bundle();
        let frozen = serde_json::to_vec(&original).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = Utf8PathBuf::from_path_buf(temp.path().join("checkpoints.json")).unwrap();
        let stats = save_checkpoint_bundle_with_stats(&path, &original).unwrap();
        let mut envelope: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(envelope["schema_version"], 3);
        assert!(stats.uncompressed_bytes < frozen.len() as u64);
        assert_eq!(
            stats.uncompressed_bytes,
            envelope["uncompressed_len"].as_u64().unwrap()
        );
        let loaded = load_checkpoint_bundle_with_limit(&path, stats.uncompressed_bytes).unwrap();
        assert_eq!(loaded, original);
        assert!(loaded.checkpoints.iter().all(checkpoint_is_replay_safe));
        let longest = events(&loaded.checkpoints[2]);
        assert_eq!(longest.retained_event_count(), 8);
        assert!(events(&loaded.checkpoints[1]).shares_storage_with(longest));
        assert!(events(&loaded.checkpoints[3]).shares_storage_with(longest));
        assert!(events(&loaded.checkpoints[4]).is_empty());
        assert!(!events(&loaded.checkpoints[5]).shares_storage_with(longest));
        assert_eq!(serde_json::to_vec(&loaded).unwrap().len(), frozen.len());
        assert!(load_checkpoint_bundle_with_limit(&path, stats.uncompressed_bytes - 1).is_err());
        let error = save_checkpoint_bundle_with_policy_and_limit_and_stats(
            &path,
            &original,
            SnapshotWriteMode::LegacyOnly,
            stats.uncompressed_bytes - 1,
        )
        .unwrap_err();
        assert_eq!(
            error.reason(),
            crate::CheckpointWriteFailureReason::SizeLimit
        );
        assert_eq!(load_checkpoint_bundle(&path).unwrap(), original);
        envelope["uncompressed_blake3"] = "incorrect".into();
        std::fs::write(&path, serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert!(
            load_checkpoint_bundle(&path)
                .unwrap_err()
                .to_string()
                .contains("integrity")
        );

        // The public wire format stays inline. Independently allocated event
        // arrays are not merged merely because lengths or values are equal.
        std::fs::write(&path, frozen).unwrap();
        let independent = load_checkpoint_bundle(&path).unwrap();
        assert_eq!(independent, original);
        save_checkpoint_bundle_with_stats(&path, &independent).unwrap();
        let envelope: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(envelope["schema_version"], 2);
        assert_eq!(load_checkpoint_bundle(&path).unwrap(), original);
    }

    #[test]
    fn segmented_transport_rejects_bad_references_and_mixed_inline_arrays() {
        let original = bundle();
        let bytes = serde_json::to_vec(&WritePayload::plan(&original).unwrap()).unwrap();
        let payload = || serde_json::from_slice::<ReadPayload>(&bytes).unwrap();
        assert!(serde_json::from_slice::<CheckpointBundle>(&bytes).is_err());

        let mut bad = payload();
        bad.event_cursors[0].segment = usize::MAX;
        assert!(bad.restore().is_err());
        let mut bad = payload();
        bad.event_cursors[0].end = usize::MAX;
        assert!(bad.restore().is_err());
        let mut bad = payload();
        bad.event_cursors[1].end = 7;
        assert!(bad.restore().is_err());
        let mut bad = payload();
        bad.event_cursors.pop();
        assert!(bad.restore().is_err());
        let mut bad = payload();
        bad.event_cursors.push(EventCursor { segment: 0, end: 1 });
        assert!(bad.restore().is_err());
        let mut bad = payload();
        bad.entries[1] = original.checkpoints[1].clone();
        assert!(bad.restore().is_err());
    }
}
