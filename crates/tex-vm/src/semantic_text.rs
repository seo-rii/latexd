use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    mem,
};

use camino::{Utf8Path, Utf8PathBuf};
use tex_render_model::{
    EventBuildContext, EventOrigin, EventProducer, EventSequence, ExpansionFrame, LineBreakEvent,
    LineBreakReason, PageBreakEvent, PageBreakKind, ParagraphBreakEvent, ParagraphBreakReason,
    ProvenanceSpan, RecoveryConfidence, RenderEvent, RenderEventEnvelope, SourceProvenance,
    SourceSpan, SourceSpanRole, SpaceEvent, SpaceKind, TextEvent,
};
use tex_tokens::{ControlSequenceId, Token, TokenKind};

use crate::{
    Vm, VmReplayFrame,
    input::QueueItem,
    semantic_math::is_math,
    snapshot::{
        VmEventExecutionAnchorSnapshot, VmExecutedTextCaptureSnapshot,
        VmExecutedTextFlowMarkSnapshot, VmExecutionAnchor, VmExecutionAuthorityRangeSnapshot,
        VmExpansionContextSnapshot, VmExpansionMarkerActionSnapshot, VmExpansionMarkerSnapshot,
        VmScannerTextSlotSnapshot, VmSemanticTextSnapshot, VmSuppressedSourceRangeSnapshot,
    },
};

#[derive(Debug, Default)]
pub(super) struct SemanticTextState {
    scanner_slots: Vec<ScannerTextSlot>,
    suppressed_ranges: Vec<SuppressedSourceRange>,
    forced_execution_ranges: Vec<ExecutionAuthorityRange>,
    executed_events: Vec<RenderEventEnvelope>,
    executed_event_anchors: HashMap<EventSequence, VmExecutionAnchor>,
    capture: Option<ExecutedTextCapture>,
    paragraph_has_content: bool,
    space_run_active: bool,
    marker_actions: HashMap<ControlSequenceId, ExpansionMarkerAction>,
    expansion_stack: Vec<ExpansionContext>,
    deferred_expansion_ends: Vec<Token>,
    next_marker_id: u64,
}

pub(super) fn event_origin_for_executed_producer(producer: EventProducer) -> EventOrigin {
    match producer {
        EventProducer::Primitive => EventOrigin::primitive(),
        EventProducer::Macro => EventOrigin::macro_expansion(),
        _ => panic!("executed semantic source must be primitive- or macro-produced"),
    }
}

#[derive(Debug)]
pub(super) struct ScannerTextSlot {
    pub(super) path: Utf8PathBuf,
    pub(super) start_utf8: u32,
    pub(super) end_utf8: u32,
    pub(super) event_ids: Vec<EventSequence>,
    pub(super) execution_anchor: VmExecutionAnchor,
    preserve_leading_space: bool,
}

#[derive(Debug, Clone)]
struct SuppressedSourceRange {
    path: Utf8PathBuf,
    start_utf8: u32,
    end_utf8: u32,
    execution_anchor: VmExecutionAnchor,
}

#[derive(Debug, Clone)]
struct ExecutionAuthorityRange {
    path: Utf8PathBuf,
    start_utf8: u32,
    end_utf8: u32,
    execution_anchor: VmExecutionAnchor,
}

#[derive(Debug)]
struct ExecutedTextCapture {
    text: String,
    source: SourceProvenance,
    producer: EventProducer,
    literal_path: Option<Utf8PathBuf>,
    end_utf8: u32,
    execution_anchor: VmExecutionAnchor,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ExecutedTextFlowMark {
    event_mark: usize,
    paragraph_has_content: bool,
    space_run_active: bool,
}

impl ExecutedTextFlowMark {
    pub(super) fn snapshot(self) -> VmExecutedTextFlowMarkSnapshot {
        VmExecutedTextFlowMarkSnapshot {
            event_mark: self.event_mark.try_into().unwrap_or(u64::MAX),
            paragraph_has_content: self.paragraph_has_content,
            space_run_active: self.space_run_active,
        }
    }

    pub(super) fn restore(snapshot: &VmExecutedTextFlowMarkSnapshot) -> Self {
        Self {
            event_mark: snapshot
                .event_mark
                .try_into()
                .expect("validated text flow event mark"),
            paragraph_has_content: snapshot.paragraph_has_content,
            space_run_active: snapshot.space_run_active,
        }
    }
}

#[derive(Debug, Clone)]
struct ExpansionContext {
    id: u64,
    source: SourceProvenance,
}

#[derive(Debug)]
enum ExpansionMarkerAction {
    Begin(ExpansionContext),
    End(u64),
}

impl Vm<'_> {
    pub(super) fn text_checkpoint_entries(&self) -> usize {
        self.semantic_text
            .scanner_slots
            .len()
            .saturating_add(self.semantic_text.executed_events.len())
            .saturating_add(self.semantic_text.executed_event_anchors.len())
    }

    pub(super) fn semantic_text_snapshot(&self) -> VmSemanticTextSnapshot {
        let mut marker_actions = self
            .semantic_text
            .marker_actions
            .iter()
            .map(|(name, action)| VmExpansionMarkerSnapshot {
                control_sequence: self.interner.resolve(*name).unwrap_or("").to_string(),
                action: match action {
                    ExpansionMarkerAction::Begin(context) => {
                        VmExpansionMarkerActionSnapshot::Begin {
                            context: VmExpansionContextSnapshot {
                                marker_id: context.id,
                                source: context.source.clone(),
                            },
                        }
                    }
                    ExpansionMarkerAction::End(marker_id) => VmExpansionMarkerActionSnapshot::End {
                        marker_id: *marker_id,
                    },
                },
            })
            .collect::<Vec<_>>();
        marker_actions.sort_by(|left, right| left.control_sequence.cmp(&right.control_sequence));
        VmSemanticTextSnapshot {
            scanner_slots: self
                .semantic_text
                .scanner_slots
                .iter()
                .map(|slot| VmScannerTextSlotSnapshot {
                    path: slot.path.clone(),
                    start_utf8: slot.start_utf8,
                    end_utf8: slot.end_utf8,
                    event_ids: slot.event_ids.clone(),
                    execution_anchor: slot.execution_anchor.clone(),
                    preserve_leading_space: slot.preserve_leading_space,
                })
                .collect(),
            suppressed_ranges: self
                .semantic_text
                .suppressed_ranges
                .iter()
                .map(|range| VmSuppressedSourceRangeSnapshot {
                    path: range.path.clone(),
                    start_utf8: range.start_utf8,
                    end_utf8: range.end_utf8,
                    execution_anchor: range.execution_anchor.clone(),
                })
                .collect(),
            forced_execution_ranges: self
                .semantic_text
                .forced_execution_ranges
                .iter()
                .map(|range| VmExecutionAuthorityRangeSnapshot {
                    path: range.path.clone(),
                    start_utf8: range.start_utf8,
                    end_utf8: range.end_utf8,
                    execution_anchor: range.execution_anchor.clone(),
                })
                .collect(),
            executed_events: self.semantic_text.executed_events.clone(),
            executed_event_anchors: {
                let mut anchors = self
                    .semantic_text
                    .executed_event_anchors
                    .iter()
                    .map(
                        |(event_id, execution_anchor)| VmEventExecutionAnchorSnapshot {
                            event_sequence: *event_id,
                            execution_anchor: execution_anchor.clone(),
                        },
                    )
                    .collect::<Vec<_>>();
                anchors.sort_by_key(|anchor| anchor.event_sequence);
                anchors
            },
            active_capture: self.semantic_text.capture.as_ref().map(|capture| {
                VmExecutedTextCaptureSnapshot {
                    text: capture.text.clone(),
                    source: capture.source.clone(),
                    producer: capture.producer,
                    literal_path: capture.literal_path.clone(),
                    end_utf8: capture.end_utf8,
                    execution_anchor: capture.execution_anchor.clone(),
                }
            }),
            paragraph_has_content: self.semantic_text.paragraph_has_content,
            space_run_active: self.semantic_text.space_run_active,
            marker_actions,
            expansion_stack: self
                .semantic_text
                .expansion_stack
                .iter()
                .map(|context| VmExpansionContextSnapshot {
                    marker_id: context.id,
                    source: context.source.clone(),
                })
                .collect(),
            next_marker_id: self.semantic_text.next_marker_id,
        }
    }

    pub(super) fn restore_semantic_text_snapshot(&mut self, snapshot: &VmSemanticTextSnapshot) {
        self.semantic_text.scanner_slots = snapshot
            .scanner_slots
            .iter()
            .map(|slot| ScannerTextSlot {
                path: slot.path.clone(),
                start_utf8: slot.start_utf8,
                end_utf8: slot.end_utf8,
                event_ids: slot.event_ids.clone(),
                execution_anchor: slot.execution_anchor.clone(),
                preserve_leading_space: slot.preserve_leading_space,
            })
            .collect();
        self.semantic_text.suppressed_ranges = snapshot
            .suppressed_ranges
            .iter()
            .map(|range| SuppressedSourceRange {
                path: range.path.clone(),
                start_utf8: range.start_utf8,
                end_utf8: range.end_utf8,
                execution_anchor: range.execution_anchor.clone(),
            })
            .collect();
        self.semantic_text.forced_execution_ranges = snapshot
            .forced_execution_ranges
            .iter()
            .map(|range| ExecutionAuthorityRange {
                path: range.path.clone(),
                start_utf8: range.start_utf8,
                end_utf8: range.end_utf8,
                execution_anchor: range.execution_anchor.clone(),
            })
            .collect();
        self.semantic_text.executed_events = snapshot.executed_events.clone();
        self.semantic_text.executed_event_anchors = snapshot
            .executed_event_anchors
            .iter()
            .map(|anchor| (anchor.event_sequence, anchor.execution_anchor.clone()))
            .collect();
        self.semantic_text.capture =
            snapshot
                .active_capture
                .as_ref()
                .map(|capture| ExecutedTextCapture {
                    text: capture.text.clone(),
                    source: capture.source.clone(),
                    producer: capture.producer,
                    literal_path: capture.literal_path.clone(),
                    end_utf8: capture.end_utf8,
                    execution_anchor: capture.execution_anchor.clone(),
                });
        self.semantic_text.paragraph_has_content = snapshot.paragraph_has_content;
        self.semantic_text.space_run_active = snapshot.space_run_active;
        self.semantic_text.marker_actions.clear();
        for marker in &snapshot.marker_actions {
            let name = self.interner.intern(&marker.control_sequence);
            let action = match &marker.action {
                VmExpansionMarkerActionSnapshot::Begin { context } => {
                    ExpansionMarkerAction::Begin(ExpansionContext {
                        id: context.marker_id,
                        source: context.source.clone(),
                    })
                }
                VmExpansionMarkerActionSnapshot::End { marker_id } => {
                    ExpansionMarkerAction::End(*marker_id)
                }
            };
            self.semantic_text.marker_actions.insert(name, action);
        }
        self.semantic_text.expansion_stack = snapshot
            .expansion_stack
            .iter()
            .map(|context| ExpansionContext {
                id: context.marker_id,
                source: context.source.clone(),
            })
            .collect();
        self.semantic_text.next_marker_id = snapshot.next_marker_id;
    }

    pub(super) fn record_scanner_text_slot(
        &mut self,
        path: &Utf8Path,
        start_utf8: u32,
        end_utf8: u32,
        first_event_id: EventSequence,
    ) {
        let event_ids =
            (first_event_id..self.render_events.next_event_sequence()).collect::<Vec<_>>();
        if event_ids.is_empty() {
            return;
        }
        self.semantic_text.scanner_slots.push(ScannerTextSlot {
            path: path.to_owned(),
            start_utf8,
            end_utf8,
            event_ids,
            execution_anchor: self.current_scanner_execution_anchor(),
            preserve_leading_space: start_utf8 == 0 && self.semantic_text.paragraph_has_content,
        });
    }

    pub(super) fn record_scanner_boundary_event(
        &mut self,
        path: &Utf8Path,
        start_utf8: u32,
        end_utf8: u32,
        event_id: EventSequence,
    ) {
        self.semantic_text.scanner_slots.push(ScannerTextSlot {
            path: path.to_owned(),
            start_utf8,
            end_utf8,
            event_ids: vec![event_id],
            execution_anchor: self.current_scanner_execution_anchor(),
            preserve_leading_space: false,
        });
    }

    pub(super) fn record_suppressed_source_range(&mut self, start_utf8: u32, end_utf8: u32) {
        if !self.render_event_capture || end_utf8 <= start_utf8 {
            return;
        }
        let current_path = self.current_execution_source_path();
        let expansion_call_range =
            self.semantic_text
                .expansion_stack
                .last()
                .and_then(|expansion| match &expansion.source.primary {
                    ProvenanceSpan::File(span) if span.path == current_path => {
                        Some((span.path.clone(), span.start_utf8, span.end_utf8))
                    }
                    ProvenanceSpan::File(_) | ProvenanceSpan::Generated(_) => None,
                });
        self.record_suppressed_source_range_for_path(current_path, start_utf8, end_utf8);
        if let Some((path, start_utf8, end_utf8)) = expansion_call_range {
            self.record_suppressed_source_range_for_path(path, start_utf8, end_utf8);
        }
    }

    pub(super) fn record_suppressed_source_range_for_path(
        &mut self,
        path: Utf8PathBuf,
        start_utf8: u32,
        end_utf8: u32,
    ) {
        if !self.render_event_capture || end_utf8 <= start_utf8 {
            return;
        }
        let execution_anchor = self.current_execution_anchor();
        self.semantic_text
            .suppressed_ranges
            .push(SuppressedSourceRange {
                path,
                start_utf8,
                end_utf8,
                execution_anchor,
            });
    }

    pub(super) fn record_scanner_suppressed_source_range_for_path(
        &mut self,
        path: Utf8PathBuf,
        start_utf8: u32,
        end_utf8: u32,
    ) {
        if !self.render_event_capture || end_utf8 <= start_utf8 {
            return;
        }
        let execution_anchor = self.current_scanner_execution_anchor();
        self.semantic_text
            .suppressed_ranges
            .push(SuppressedSourceRange {
                path,
                start_utf8,
                end_utf8,
                execution_anchor,
            });
    }

    pub(super) fn force_executed_text_after(&mut self, start_utf8: u32) {
        if !self.render_event_capture {
            return;
        }
        let path = self.current_execution_source_path();
        let end_utf8 = self
            .render_event_sources
            .get(&path)
            .and_then(|source| source.len().try_into().ok())
            .unwrap_or(u32::MAX);
        if end_utf8 <= start_utf8 {
            return;
        }
        let execution_anchor = self.current_execution_anchor();
        self.semantic_text
            .forced_execution_ranges
            .push(ExecutionAuthorityRange {
                path,
                start_utf8,
                end_utf8,
                execution_anchor,
            });
    }

    pub(super) fn discard_suppression_containing_current_invocation(
        &mut self,
        fallback_start_utf8: u32,
    ) {
        let (current_path, start_utf8) = self.current_invocation_end(fallback_start_utf8);
        let execution_anchor = self.current_execution_anchor();
        self.semantic_text.suppressed_ranges.retain(|range| {
            range.execution_anchor != execution_anchor
                || range.path != current_path
                || range.end_utf8 <= start_utf8
                || range.start_utf8 > start_utf8
        });
    }

    fn current_invocation_end(&self, fallback_start_utf8: u32) -> (Utf8PathBuf, u32) {
        let current_path = self.current_execution_source_path();
        let start_utf8 = self
            .semantic_text
            .expansion_stack
            .last()
            .and_then(|expansion| match &expansion.source.primary {
                ProvenanceSpan::File(span) if span.path == current_path => Some(span.end_utf8),
                ProvenanceSpan::File(_) | ProvenanceSpan::Generated(_) => None,
            })
            .unwrap_or(fallback_start_utf8);
        (current_path, start_utf8)
    }

    pub(super) fn record_executed_text_authority_range(
        &mut self,
        path: Utf8PathBuf,
        start_utf8: u32,
        end_utf8: u32,
        execution_anchor: VmExecutionAnchor,
    ) {
        if !self.render_event_capture || end_utf8 <= start_utf8 {
            return;
        }
        self.semantic_text
            .forced_execution_ranges
            .push(ExecutionAuthorityRange {
                path,
                start_utf8,
                end_utf8,
                execution_anchor,
            });
    }

    /// Lets the executed text of an inline command replace the scanner text
    /// at its source.
    pub(super) fn record_executed_inline_text_range(&mut self, start_utf8: u32, end_utf8: u32) {
        if self.is_inside_executed_table() {
            // The cell text already belongs to the table.
            return;
        }
        self.record_suppressed_source_range(start_utf8, end_utf8);
        self.record_executed_text_authority_range(
            self.current_execution_source_path(),
            start_utf8,
            end_utf8,
            self.current_execution_anchor(),
        );
    }

    /// Releases the executed ranges inside an event that holds its whole text: an
    /// environment that has only a fallback, or a heading. The text of one inline
    /// command cannot replace such an event.
    pub(super) fn keep_containers_of_inline_text(&mut self) {
        if self.semantic_text.forced_execution_ranges.is_empty() {
            return;
        }
        let mut containers = HashMap::<&Utf8Path, Vec<(u32, u32)>>::new();
        for event in self.render_events.iter() {
            let holds_its_text = match &event.event {
                RenderEvent::RawFallback(fallback) => fallback.environment.is_some(),
                RenderEvent::Heading(_) => true,
                _ => false,
            };
            if holds_its_text && let Some((path, start_utf8, end_utf8)) = event_anchor(event) {
                containers
                    .entry(path)
                    .or_default()
                    .push((start_utf8, end_utf8));
            }
        }
        for spans in containers.values_mut() {
            spans.sort_unstable();
            // The end of the longest container that starts no later.
            let mut last_end = 0;
            for (_, end_utf8) in spans {
                last_end = last_end.max(*end_utf8);
                *end_utf8 = last_end;
            }
        }
        let mut released = HashSet::new();
        self.semantic_text.forced_execution_ranges.retain(|range| {
            let is_inside = containers.get(range.path.as_path()).is_some_and(|spans| {
                let before =
                    spans.partition_point(|(start_utf8, _)| *start_utf8 <= range.start_utf8);
                before > 0 && range.end_utf8 <= spans[before - 1].1
            });
            if is_inside {
                released.insert((
                    range.path.clone(),
                    range.start_utf8,
                    range.end_utf8,
                    range.execution_anchor.clone(),
                ));
            }
            !is_inside
        });
        if !released.is_empty() {
            self.semantic_text.suppressed_ranges.retain(|range| {
                !released.contains(&(
                    range.path.clone(),
                    range.start_utf8,
                    range.end_utf8,
                    range.execution_anchor.clone(),
                ))
            });
        }
    }

    pub(super) fn close_executed_text_authority(&mut self, end_utf8: u32) {
        if !self.render_event_capture {
            return;
        }
        let execution_anchor = self.current_execution_anchor();
        for range in self
            .semantic_text
            .forced_execution_ranges
            .iter_mut()
            .filter(|range| range.execution_anchor == execution_anchor)
        {
            if range.start_utf8 < end_utf8 && end_utf8 < range.end_utf8 {
                range.end_utf8 = end_utf8;
            }
        }
    }

    pub(super) fn record_overridden_page_break_invocation(
        &mut self,
        command_name: &str,
        start_utf8: u32,
        end_utf8: u32,
    ) {
        if !matches!(command_name, "newpage" | "clearpage" | "cleardoublepage") {
            return;
        }
        self.record_suppressed_source_range(start_utf8, end_utf8);
    }

    pub(super) fn queue_macro_expansion(
        &mut self,
        command_name: &str,
        call_start_utf8: u32,
        call_end_utf8: u32,
        expanded: Vec<Token>,
        queue: &mut VecDeque<QueueItem>,
    ) {
        // Expansion markers must not split a register alias from assignment
        // syntax that follows its replacement text, such as `\globaldefs=1`.
        let expands_to_register_alias = expanded.split_first().is_some_and(|(first, rest)| {
            let TokenKind::ControlSequence { name } = first.kind else {
                return false;
            };
            matches!(
                self.interner.resolve(name).unwrap_or(""),
                "count" | "dimen" | "skip" | "muskip" | "toks"
            ) && rest.iter().all(|token| {
                matches!(
                    token.kind,
                    TokenKind::Character { ch, .. } if ch.is_ascii_digit()
                )
            })
        });
        if !self.render_event_capture || expands_to_register_alias {
            for token in expanded.into_iter().rev() {
                self.push_token_front(queue, token);
            }
            return;
        }

        self.separate_executed_inline_content();
        let path = self.current_execution_source_path();
        let call_span = ProvenanceSpan::File(SourceSpan {
            path: path.clone(),
            start_utf8: call_start_utf8,
            end_utf8: call_end_utf8,
        });
        let expansion_frame = ExpansionFrame {
            call_span,
            definition_span: None,
            command_name: Some(command_name.to_string()),
        };
        let source = self
            .semantic_text
            .expansion_stack
            .last()
            .map(|context| context.source.clone())
            .unwrap_or_else(|| SourceProvenance::file(path, call_start_utf8, call_end_utf8))
            .with_expansion_frame(expansion_frame);
        let marker_id = self.semantic_text.next_marker_id;
        self.semantic_text.next_marker_id += 1;
        let begin_name = self
            .interner
            .intern(&format!("latexd@semantic@begin@{marker_id}"));
        let end_name = self
            .interner
            .intern(&format!("latexd@semantic@end@{marker_id}"));
        self.semantic_text.marker_actions.insert(
            begin_name,
            ExpansionMarkerAction::Begin(ExpansionContext {
                id: marker_id,
                source,
            }),
        );
        self.semantic_text
            .marker_actions
            .insert(end_name, ExpansionMarkerAction::End(marker_id));

        self.push_token_front(
            queue,
            Token::control_sequence(end_name, call_start_utf8 as usize, call_end_utf8 as usize),
        );
        for token in expanded.into_iter().rev() {
            self.push_token_front(queue, token);
        }
        self.push_token_front(
            queue,
            Token::control_sequence(begin_name, call_start_utf8 as usize, call_end_utf8 as usize),
        );
    }

    // A wrapper can end just before the argument of its last command. These
    // private markers are not TeX tokens and must be invisible to argument
    // scanners. Keep the current provenance until that command finishes.
    pub(super) fn defer_semantic_expansion_end(&mut self, token: &Token) -> bool {
        let TokenKind::ControlSequence { name } = token.kind else {
            return false;
        };
        if !matches!(
            self.semantic_text.marker_actions.get(&name),
            Some(ExpansionMarkerAction::End(_))
        ) {
            return false;
        }
        self.semantic_text
            .deferred_expansion_ends
            .push(token.clone());
        true
    }

    pub(super) fn requeue_semantic_expansion_ends(&mut self, queue: &mut VecDeque<QueueItem>) {
        while let Some(token) = self.semantic_text.deferred_expansion_ends.pop() {
            // Failed keyword probes discard a cloned queue. Its marker may
            // still be in the live queue, or deferred by another probe.
            if !queue
                .iter()
                .any(|item| matches!(item, QueueItem::Token(queued) if queued == &token))
            {
                self.push_token_front(queue, token);
            }
        }
    }

    pub(super) fn execute_semantic_expansion_marker(&mut self, name: ControlSequenceId) -> bool {
        let Some(action) = self.semantic_text.marker_actions.remove(&name) else {
            return false;
        };
        self.separate_executed_inline_content();
        match action {
            ExpansionMarkerAction::Begin(context) => {
                self.semantic_text.expansion_stack.push(context);
            }
            ExpansionMarkerAction::End(id) => {
                if self
                    .semantic_text
                    .expansion_stack
                    .last()
                    .is_some_and(|context| context.id == id)
                {
                    self.semantic_text.expansion_stack.pop();
                }
            }
        }
        true
    }

    pub(super) fn capture_executed_text_character(
        &mut self,
        ch: char,
        start_utf8: u32,
        end_utf8: u32,
    ) {
        if self.capture_executed_table_character(ch, start_utf8, end_utf8) {
            return;
        }
        if !self.can_capture_executed_text()
            || (start_utf8 == 0 && end_utf8 == 0 && self.semantic_text.expansion_stack.is_empty())
        {
            return;
        }
        let (source, producer, literal_path) = self.executed_text_source(start_utf8, end_utf8);
        let execution_anchor = self.current_execution_anchor();
        let can_extend = self.semantic_text.capture.as_ref().is_some_and(|capture| {
            capture.producer == producer
                && capture.execution_anchor == execution_anchor
                && if let Some(path) = &literal_path {
                    capture.literal_path.as_ref() == Some(path) && start_utf8 >= capture.end_utf8
                } else {
                    capture.source == source
                }
        });
        if !can_extend {
            self.flush_executed_text_capture();
            self.semantic_text.capture = Some(ExecutedTextCapture {
                text: String::new(),
                source,
                producer,
                literal_path,
                end_utf8,
                execution_anchor,
            });
        }
        let capture = self
            .semantic_text
            .capture
            .as_mut()
            .expect("text capture was initialized");
        capture.text.push(ch);
        capture.end_utf8 = end_utf8;
        if let Some(literal_path) = &capture.literal_path {
            if let ProvenanceSpan::File(span) = &mut capture.source.primary
                && &span.path == literal_path
            {
                span.end_utf8 = end_utf8;
            } else if let Some(span) = capture.source.related.iter_mut().find_map(|related| {
                if related.role != SourceSpanRole::EmitSite {
                    return None;
                }
                match &mut related.span {
                    ProvenanceSpan::File(span) if &span.path == literal_path => Some(span),
                    ProvenanceSpan::File(_) | ProvenanceSpan::Generated(_) => None,
                }
            }) {
                span.end_utf8 = end_utf8;
            }
        }
        self.semantic_text.paragraph_has_content = true;
        self.semantic_text.space_run_active = false;
    }

    pub(super) fn capture_executed_space(&mut self, start_utf8: u32, end_utf8: u32) {
        if self.capture_executed_table_space() {
            return;
        }
        self.flush_executed_text_capture();
        if !self.can_capture_executed_text()
            || !self.semantic_text.paragraph_has_content
            || self.semantic_text.space_run_active
        {
            return;
        }
        self.push_executed_text_event(
            RenderEvent::Space(SpaceEvent {
                kind: SpaceKind::Interword,
            }),
            start_utf8,
            end_utf8,
        );
        self.semantic_text.space_run_active = true;
    }

    /// Captures `~`, which TeX prints as a space without a line break.
    pub(super) fn capture_executed_tie(&mut self, start_utf8: u32, end_utf8: u32) {
        if self.capture_executed_table_character('~', start_utf8, end_utf8) {
            return;
        }
        self.capture_executed_space(start_utf8, end_utf8);
        if self.semantic_text.space_run_active
            && let Some(RenderEvent::Space(space)) = self
                .semantic_text
                .executed_events
                .last_mut()
                .map(|event| &mut event.event)
        {
            space.kind = SpaceKind::Explicit;
        }
    }

    pub(super) fn remove_last_executed_space(&mut self) {
        if self.remove_last_executed_table_space() {
            return;
        }
        self.flush_executed_text_capture();
        if self
            .semantic_text
            .executed_events
            .last()
            .is_some_and(|event| matches!(event.event, RenderEvent::Space(_)))
        {
            self.pop_executed_text_event();
        }
        self.semantic_text.space_run_active = false;
    }

    pub(super) fn capture_executed_paragraph_break(&mut self, start_utf8: u32, end_utf8: u32) {
        self.flush_executed_text_capture();
        if !self.can_capture_executed_text() || !self.semantic_text.paragraph_has_content {
            return;
        }
        if self
            .semantic_text
            .executed_events
            .last()
            .is_some_and(|event| matches!(event.event, RenderEvent::Space(_)))
        {
            self.pop_executed_text_event();
        }
        self.semantic_text.space_run_active = false;
        let path = self.current_execution_source_path();
        let reason = if self
            .render_event_sources
            .get(&path)
            .and_then(|source| source.as_bytes().get(start_utf8 as usize))
            == Some(&b'\\')
        {
            ParagraphBreakReason::ParCommand
        } else {
            ParagraphBreakReason::BlankLine
        };
        self.push_executed_text_event(
            RenderEvent::ParagraphBreak(ParagraphBreakEvent { reason }),
            start_utf8,
            end_utf8,
        );
        self.semantic_text.paragraph_has_content = false;
    }

    pub(super) fn capture_executed_line_break(&mut self, start_utf8: u32, end_utf8: u32) {
        self.flush_executed_text_capture();
        if !self.can_capture_executed_text() {
            return;
        }
        if self
            .semantic_text
            .executed_events
            .last()
            .is_some_and(|event| matches!(event.event, RenderEvent::Space(_)))
        {
            self.pop_executed_text_event();
        }
        self.push_executed_text_event(
            RenderEvent::LineBreak(LineBreakEvent {
                reason: LineBreakReason::Explicit,
            }),
            start_utf8,
            end_utf8,
        );
        self.semantic_text.paragraph_has_content = true;
        self.semantic_text.space_run_active = false;
    }

    pub(super) fn capture_executed_page_break(
        &mut self,
        kind: PageBreakKind,
        start_utf8: u32,
        end_utf8: u32,
    ) {
        self.flush_executed_text_capture();
        if !self.can_capture_executed_text() {
            return;
        }
        if self
            .semantic_text
            .executed_events
            .last()
            .is_some_and(|event| matches!(event.event, RenderEvent::Space(_)))
        {
            self.pop_executed_text_event();
        }
        self.push_executed_text_event(
            RenderEvent::PageBreak(PageBreakEvent { kind }),
            start_utf8,
            end_utf8,
        );
        self.semantic_text.paragraph_has_content = false;
        self.semantic_text.space_run_active = false;
    }

    pub(super) fn flush_executed_text_capture(&mut self) {
        let Some(capture) = self.semantic_text.capture.take() else {
            return;
        };
        if capture.text.is_empty() {
            return;
        }
        let event_id = self.render_events.allocate_event_sequence();
        let envelope = RenderEventEnvelope::try_from_origin(
            RenderEvent::Text(TextEvent { text: capture.text }),
            EventBuildContext::new(event_id, capture.source),
            event_origin_for_executed_producer(capture.producer),
        )
        .expect("executed text uses an origin valid for ordinary events");
        self.semantic_text.executed_events.push(envelope);
        self.semantic_text
            .executed_event_anchors
            .insert(event_id, capture.execution_anchor);
    }

    pub(super) fn executed_text_event_mark(&mut self) -> usize {
        self.flush_executed_text_capture();
        self.semantic_text.executed_events.len()
    }

    pub(super) fn executed_text_flow_mark(&mut self) -> ExecutedTextFlowMark {
        self.flush_executed_text_capture();
        ExecutedTextFlowMark {
            event_mark: self.semantic_text.executed_events.len(),
            paragraph_has_content: self.semantic_text.paragraph_has_content,
            space_run_active: self.semantic_text.space_run_active,
        }
    }

    pub(super) fn take_executed_text_events_since(
        &mut self,
        mark: ExecutedTextFlowMark,
    ) -> Vec<RenderEventEnvelope> {
        self.flush_executed_text_capture();
        let events = self
            .semantic_text
            .executed_events
            .split_off(mark.event_mark);
        for event in &events {
            self.semantic_text
                .executed_event_anchors
                .remove(&event.meta.sequence);
        }
        self.semantic_text.paragraph_has_content = mark.paragraph_has_content;
        self.semantic_text.space_run_active = mark.space_run_active;
        events
    }

    pub(super) fn rollback_executed_text_events(&mut self, mark: usize) {
        self.flush_executed_text_capture();
        for event in self.semantic_text.executed_events.iter().skip(mark) {
            self.semantic_text
                .executed_event_anchors
                .remove(&event.meta.sequence);
        }
        self.semantic_text.executed_events.truncate(mark);
    }

    fn pop_executed_text_event(&mut self) {
        if let Some(event) = self.semantic_text.executed_events.pop() {
            self.semantic_text
                .executed_event_anchors
                .remove(&event.meta.sequence);
        }
    }

    pub(super) fn mark_executed_inline_content(&mut self) {
        if self.render_event_capture && self.execution_in_document {
            self.flush_executed_text_capture();
            self.semantic_text.paragraph_has_content = true;
            self.semantic_text.space_run_active = false;
        }
    }

    pub(super) fn separate_executed_inline_content(&mut self) {
        self.flush_executed_text_capture();
        self.semantic_text.space_run_active = false;
    }

    pub(super) fn finish_executed_block_content(&mut self) {
        self.flush_executed_text_capture();
        self.semantic_text.paragraph_has_content = false;
        self.semantic_text.space_run_active = false;
    }

    pub(super) fn executed_semantic_source(
        &self,
        start_utf8: u32,
        end_utf8: u32,
    ) -> (SourceProvenance, EventProducer) {
        let (source, producer, _) = self.executed_text_source(start_utf8, end_utf8);
        (source, producer)
    }

    pub(super) fn semantic_source_is_suppressed(&self, source: &SourceProvenance) -> bool {
        self.semantic_source_is_suppressed_in_execution(source, None)
    }

    pub(super) fn semantic_source_is_suppressed_in_execution(
        &self,
        source: &SourceProvenance,
        execution_anchor: Option<&VmExecutionAnchor>,
    ) -> bool {
        self.semantic_text.suppressed_ranges.iter().any(|range| {
            if self.bibliography_suppression_range_is_executed(
                source,
                &range.path,
                range.start_utf8,
                range.end_utf8,
            ) {
                return false;
            }
            let source_overlaps = execution_anchor
                .is_none_or(|anchor| anchor == &range.execution_anchor)
                && provenance_spans(source).any(|span| {
                    span.path == range.path
                        && span.start_utf8 < range.end_utf8
                        && range.start_utf8 < span.end_utf8
                });
            let nested_invocation_is_suppressed = execution_anchor.is_some_and(|anchor| {
                anchor
                    .continuation_stack
                    .iter()
                    .enumerate()
                    .any(|(index, frame)| {
                        frame.path == range.path
                            && range.execution_anchor.path == frame.path
                            && range.execution_anchor.continuation_stack.as_slice()
                                == &anchor.continuation_stack[index + 1..]
                            && range.start_utf8 < frame.source_offset_utf8
                            && frame.source_offset_utf8 <= range.end_utf8
                    })
            });
            source_overlaps || nested_invocation_is_suppressed
        })
    }

    pub(super) fn reconcile_executed_text_events(&mut self) {
        self.flush_executed_text_capture();
        let mut slots = mem::take(&mut self.semantic_text.scanner_slots);
        let mut executed = mem::take(&mut self.semantic_text.executed_events);
        let mut executed_event_anchors = mem::take(&mut self.semantic_text.executed_event_anchors);
        self.merge_unscanned_math(&mut executed, &mut executed_event_anchors);
        self.replace_dirty_scanner_text_transactions(&mut slots, &mut executed);
        let retained_scanner_event_ids = self
            .render_events
            .iter()
            .map(|event| event.meta.sequence)
            .collect::<HashSet<_>>();
        for slot in &mut slots {
            slot.event_ids
                .retain(|event_id| retained_scanner_event_ids.contains(event_id));
        }
        slots.retain(|slot| !slot.event_ids.is_empty());
        attach_trailing_scanner_spaces_to_eof_slots(
            &mut slots,
            &self.render_events,
            &self.render_event_sources,
        );
        let math_placement = self.replace_scanner_text_of_unscanned_math(
            &slots,
            &mut executed,
            &executed_event_anchors,
        );
        let suppressed_ranges = self.semantic_text.suppressed_ranges.clone();
        let forced_execution_ranges = self.semantic_text.forced_execution_ranges.clone();
        if slots.is_empty() {
            insert_unmatched_execution_events(
                &mut self.render_events.to_mut(),
                executed,
                &forced_execution_ranges,
                &executed_event_anchors,
                &self.scanner_event_anchors,
                &math_placement.kept_math,
            );
            return;
        }

        let mut events_by_slot = vec![Vec::<RenderEventEnvelope>::new(); slots.len()];
        let mut unmatched = Vec::new();
        let mut slot_ranges =
            HashMap::<VmExecutionAnchor, HashMap<Utf8PathBuf, Vec<(usize, u32)>>>::new();
        for (index, slot) in slots.iter().enumerate() {
            slot_ranges
                .entry(slot.execution_anchor.clone())
                .or_default()
                .entry(slot.path.clone())
                .or_default()
                .push((index, 0));
        }
        for ranges_by_path in slot_ranges.values_mut() {
            for ranges in ranges_by_path.values_mut() {
                ranges.sort_unstable_by_key(|(index, _)| {
                    (slots[*index].start_utf8, slots[*index].end_utf8, *index)
                });
                let mut prefix_max_end = 0;
                for (index, max_end) in ranges {
                    prefix_max_end = prefix_max_end.max(slots[*index].end_utf8);
                    *max_end = prefix_max_end;
                }
            }
        }
        for event in executed {
            // The slot keeps the scanner text, so this math stands outside it.
            if math_placement.kept_math.contains(&event.meta.sequence) {
                unmatched.push(event);
                continue;
            }
            let matching_slot =
                executed_event_anchors
                    .get(&event.meta.sequence)
                    .and_then(|execution_anchor| {
                        let ProvenanceSpan::File(span) = &event.meta.source.primary else {
                            return None;
                        };
                        let ranges = slot_ranges.get(execution_anchor)?.get(&span.path)?;
                        let upper = ranges.partition_point(|(index, _)| {
                            slots[*index].start_utf8 <= span.start_utf8
                        });
                        let source_len = self
                            .render_event_sources
                            .get(&span.path)
                            .map(|source| source.len() as u32);
                        let required_end = if source_len == Some(span.start_utf8)
                            && span.end_utf8 == span.start_utf8.saturating_add(1)
                            && matches!(
                                event.event,
                                RenderEvent::Space(SpaceEvent {
                                    kind: SpaceKind::Interword,
                                })
                            ) {
                            span.start_utf8
                        } else {
                            span.end_utf8
                        };
                        let mut matching = None;
                        for (index, prefix_max_end) in ranges[..upper].iter().rev() {
                            if *prefix_max_end < required_end {
                                break;
                            }
                            if event_belongs_to_slot(
                                &event,
                                Some(execution_anchor),
                                &slots[*index],
                                source_len,
                            ) {
                                matching = Some(
                                    matching.map_or(*index, |current: usize| current.min(*index)),
                                );
                            }
                        }
                        matching
                    });
            if let Some(index) = matching_slot {
                events_by_slot[index].push(event);
            } else {
                unmatched.push(event);
            }
        }
        let render_event_positions = self
            .render_events
            .iter()
            .enumerate()
            .map(|(index, event)| (event.meta.sequence, index))
            .collect::<HashMap<_, _>>();
        for (index, (slot, replacements)) in slots.iter().zip(events_by_slot.iter_mut()).enumerate()
        {
            if self.executed_environment_covers_source_range(
                &slot.path,
                slot.start_utf8,
                slot.end_utf8,
            ) {
                continue;
            }
            let mut original_positions = slot
                .event_ids
                .iter()
                .filter_map(|event_id| render_event_positions.get(event_id).copied())
                .collect::<Vec<_>>();
            original_positions.sort_unstable();
            original_positions.dedup();
            let originals = original_positions
                .into_iter()
                .map(|index| self.render_events[index].clone())
                .collect::<Vec<_>>();
            let leading_space = originals.first().filter(|event| {
                matches!(
                    event.event,
                    RenderEvent::Space(SpaceEvent {
                        kind: SpaceKind::Interword,
                    })
                ) && matches!(
                    &event.meta.source.primary,
                    ProvenanceSpan::File(span) if span.path == slot.path
                )
            });
            let trailing_eof_space = originals.last().filter(|event| {
                event.meta.producer == EventProducer::ScannerRecovery
                    && matches!(
                        event.event,
                        RenderEvent::Space(SpaceEvent {
                            kind: SpaceKind::Interword,
                        })
                    )
                    && matches!(
                        &event.meta.source.primary,
                        ProvenanceSpan::File(SourceSpan {
                            path,
                            start_utf8,
                            end_utf8,
                        }) if path == &slot.path
                            && *start_utf8 == slot.end_utf8
                            && *end_utf8 == slot.end_utf8
                    )
            });
            let matching_originals = event_payloads_match(&originals, replacements).then_some((
                originals.as_slice(),
                false,
                false,
            ));
            let matching_originals = matching_originals.or_else(|| {
                [(false, true), (true, false), (true, true)]
                    .into_iter()
                    .find_map(|(strip_leading, strip_trailing)| {
                        if (strip_leading && leading_space.is_none())
                            || (strip_trailing && trailing_eof_space.is_none())
                        {
                            return None;
                        }
                        let payload_start = usize::from(strip_leading);
                        let payload_end =
                            originals.len().saturating_sub(usize::from(strip_trailing));
                        originals
                            .get(payload_start..payload_end)
                            .filter(|originals| event_payloads_match(originals, replacements))
                            .map(|originals| (originals, strip_leading, strip_trailing))
                    })
            });
            if let Some((matching_originals, stripped_leading, stripped_trailing)) =
                matching_originals
            {
                for (original, replacement) in
                    matching_originals.iter().zip(replacements.iter_mut())
                {
                    replacement.meta.sequence = original.meta.sequence;
                    let original_has_extent = provenance_spans(&original.meta.source)
                        .any(|span| span.start_utf8 < span.end_utf8);
                    if original_has_extent {
                        replacement.meta.source = original.meta.source.clone();
                    }
                }
                if stripped_leading
                    && slot.preserve_leading_space
                    && let Some(leading_space) = leading_space
                {
                    let leading_space = leading_space.clone();
                    let sequence = leading_space.meta.sequence;
                    let source = leading_space.meta.source.clone();
                    let mode_hint = leading_space.meta.mode_hint;
                    let leading_space = RenderEventEnvelope::try_from_origin(
                        leading_space.event,
                        EventBuildContext::new(sequence, source),
                        EventOrigin::primitive(),
                    )
                    .expect("leading-space reconciliation must produce a valid event origin")
                    .with_mode_hint(mode_hint);
                    replacements.insert(0, leading_space);
                }
                if stripped_trailing && let Some(trailing_eof_space) = trailing_eof_space {
                    replacements.push(trailing_eof_space.clone());
                }
            } else if !math_placement.replaced_slots.contains(&index)
                && !suppressed_ranges
                    .iter()
                    .any(|range| slot_overlaps_suppressed_range(slot, range))
            {
                *replacements = originals;
            }
        }

        let scanner_event_ids = slots
            .iter()
            .flat_map(|slot| slot.event_ids.iter().copied())
            .collect::<HashSet<_>>();
        let replacement_by_first_id = slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                slot.event_ids
                    .first()
                    .copied()
                    .map(|event_id| (event_id, index))
            })
            .collect::<HashMap<_, _>>();
        let mut reconciled = Vec::with_capacity(self.render_events.len());
        for event in self.render_events.drain(..) {
            if let Some(index) = replacement_by_first_id.get(&event.meta.sequence) {
                reconciled.append(&mut events_by_slot[*index]);
            }
            if !scanner_event_ids.contains(&event.meta.sequence) {
                reconciled.push(event);
            }
        }
        insert_unmatched_execution_events(
            &mut reconciled,
            unmatched,
            &forced_execution_ranges,
            &executed_event_anchors,
            &self.scanner_event_anchors,
            &math_placement.kept_math,
        );
        self.render_events.replace_events(reconciled);
    }

    fn replace_dirty_scanner_text_transactions(
        &mut self,
        slots: &mut Vec<ScannerTextSlot>,
        executed: &mut Vec<RenderEventEnvelope>,
    ) {
        let scanner_event_primary_paths = self
            .render_events
            .iter()
            .filter_map(|event| match &event.meta.source.primary {
                ProvenanceSpan::File(span) => Some((event.meta.sequence, span.path.clone())),
                ProvenanceSpan::Generated(_) => None,
            })
            .collect::<HashMap<_, _>>();
        let cross_source_owned_event_ids = slots
            .iter()
            .flat_map(|slot| {
                slot.event_ids.iter().filter_map(|event_id| {
                    scanner_event_primary_paths
                        .get(event_id)
                        .is_some_and(|primary_path| primary_path != &slot.path)
                        .then_some(*event_id)
                })
            })
            .collect::<HashSet<_>>();
        for path in self
            .semantic_recovery_dirty_paths
            .iter()
            .cloned()
            .collect::<Vec<_>>()
        {
            let mut removed_event_ids = slots
                .iter()
                .filter(|slot| slot.path == path)
                .flat_map(|slot| slot.event_ids.iter().copied())
                .filter(|event_id| !cross_source_owned_event_ids.contains(event_id))
                .collect::<BTreeSet<_>>();
            removed_event_ids.extend(self.render_events.iter().filter_map(|event| {
                let is_dirty_scanner_text = event.meta.producer == EventProducer::ScannerRecovery
                    && matches!(event.event, RenderEvent::Text(_) | RenderEvent::Space(_))
                    && matches!(
                        &event.meta.source.primary,
                        ProvenanceSpan::File(span) if span.path == path
                    )
                    && !cross_source_owned_event_ids.contains(&event.meta.sequence);
                is_dirty_scanner_text.then_some(event.meta.sequence)
            }));
            if removed_event_ids.is_empty() {
                continue;
            }

            let mut replacements = Vec::new();
            let mut retained = Vec::with_capacity(executed.len());
            for event in mem::take(executed) {
                let belongs_to_dirty_source = matches!(
                    &event.meta.source.primary,
                    ProvenanceSpan::File(span) if span.path == path
                );
                if belongs_to_dirty_source {
                    replacements.push(event);
                } else {
                    retained.push(event);
                }
            }
            *executed = retained;

            if let Some(source) = self.render_event_sources.get(&path)
                && source.chars().last().is_some_and(|ch| !ch.is_whitespace())
            {
                let last_line_start = source
                    .rfind(['\n', '\r'])
                    .map(|index| index + 1)
                    .unwrap_or_default();
                let last_line_has_comment =
                    source[last_line_start..]
                        .match_indices('%')
                        .any(|(offset, _)| {
                            !crate::is_escaped_percent(source, last_line_start + offset)
                        });
                if !last_line_has_comment {
                    let event_id = self.render_events.allocate_event_sequence();
                    let source_end = source.len().try_into().unwrap_or(u32::MAX);
                    let trailing_space = RenderEventEnvelope::try_from_origin(
                        RenderEvent::Space(SpaceEvent {
                            kind: SpaceKind::Interword,
                        }),
                        EventBuildContext::new(
                            event_id,
                            SourceProvenance::file(path.clone(), source_end, source_end),
                        ),
                        EventOrigin::scanner_recovery(RecoveryConfidence::Medium),
                    )
                    .expect("scanner-recovered spaces use an origin valid for ordinary events");
                    replacements.push(trailing_space);
                }
            }

            if self
                .render_events
                .replace_transaction(&removed_event_ids, replacements)
                .is_some()
            {
                slots.retain(|slot| slot.path != path);
            }
        }
    }

    pub(super) fn clear_semantic_suppression_ranges(&mut self) {
        self.semantic_text.suppressed_ranges.clear();
        self.semantic_text.forced_execution_ranges.clear();
    }

    fn push_executed_text_event(&mut self, event: RenderEvent, start_utf8: u32, end_utf8: u32) {
        let event_id = self.render_events.allocate_event_sequence();
        let (source, producer, _) = self.executed_text_source(start_utf8, end_utf8);
        let execution_anchor = self.current_execution_anchor();
        let envelope = RenderEventEnvelope::try_from_origin(
            event,
            EventBuildContext::new(event_id, source),
            event_origin_for_executed_producer(producer),
        )
        .expect("executed text flow uses an origin valid for ordinary events");
        self.semantic_text.executed_events.push(envelope);
        self.semantic_text
            .executed_event_anchors
            .insert(event_id, execution_anchor);
    }

    fn executed_text_source(
        &self,
        start_utf8: u32,
        end_utf8: u32,
    ) -> (SourceProvenance, EventProducer, Option<Utf8PathBuf>) {
        if let Some(expansion) = self.semantic_text.expansion_stack.last() {
            let mut source = expansion.source.clone();
            let path = self.current_execution_source_path();
            let expansion_path = match &source.primary {
                ProvenanceSpan::File(span) => Some(&span.path),
                ProvenanceSpan::Generated(_) => None,
            };
            let mut literal_path = None;
            if expansion_path != Some(&path) {
                source = source.with_related(
                    SourceSpanRole::EmitSite,
                    ProvenanceSpan::File(SourceSpan {
                        path: path.clone(),
                        start_utf8,
                        end_utf8,
                    }),
                );
                literal_path = Some(path);
            }
            return (source, EventProducer::Macro, literal_path);
        }
        let path = self.current_execution_source_path();
        (
            SourceProvenance::file(path.clone(), start_utf8, end_utf8),
            EventProducer::Primitive,
            Some(path),
        )
    }

    fn can_capture_executed_text(&self) -> bool {
        self.render_event_capture
            && self.execution_in_document
            && self.executed_math_capture.is_none()
    }

    pub(super) fn is_in_macro_expansion(&self) -> bool {
        !self.semantic_text.expansion_stack.is_empty()
    }

    pub(super) fn current_execution_source_path(&self) -> Utf8PathBuf {
        self.source_stack
            .last()
            .map(|frame| frame.path.clone())
            .or_else(|| self.entry_source_path.clone())
            .unwrap_or_else(|| Utf8PathBuf::from("texput.tex"))
    }
}

fn event_belongs_to_slot(
    event: &RenderEventEnvelope,
    execution_anchor: Option<&VmExecutionAnchor>,
    slot: &ScannerTextSlot,
    saved_source_len: Option<u32>,
) -> bool {
    let ProvenanceSpan::File(SourceSpan {
        path,
        start_utf8,
        end_utf8,
    }) = &event.meta.source.primary
    else {
        return false;
    };
    execution_anchor == Some(&slot.execution_anchor)
        && path == &slot.path
        && ((*start_utf8 >= slot.start_utf8 && *end_utf8 <= slot.end_utf8)
            || (matches!(
                event.event,
                RenderEvent::Space(SpaceEvent {
                    kind: SpaceKind::Interword,
                })
            ) && *start_utf8 == slot.end_utf8
                && *end_utf8 == start_utf8.saturating_add(1)))
        && (end_utf8 <= &slot.end_utf8 || saved_source_len == Some(slot.end_utf8))
}

fn attach_trailing_scanner_spaces_to_eof_slots(
    slots: &mut [ScannerTextSlot],
    events: &[RenderEventEnvelope],
    sources: &HashMap<Utf8PathBuf, String>,
) {
    let mut assigned_event_ids = slots
        .iter()
        .flat_map(|slot| slot.event_ids.iter().copied())
        .collect::<HashSet<_>>();
    for slot in slots {
        if sources.get(&slot.path).map(|source| source.len() as u32) != Some(slot.end_utf8) {
            continue;
        }
        let Some(candidate_id) = slot
            .event_ids
            .last()
            .copied()
            .and_then(|event_id| event_id.checked_add(1))
        else {
            continue;
        };
        if assigned_event_ids.contains(&candidate_id) {
            continue;
        }
        let is_trailing_scanner_space = events.iter().any(|event| {
            event.meta.sequence == candidate_id
                && event.meta.producer == EventProducer::ScannerRecovery
                && matches!(
                    event.event,
                    RenderEvent::Space(SpaceEvent {
                        kind: SpaceKind::Interword,
                    })
                )
                && matches!(
                    &event.meta.source.primary,
                    ProvenanceSpan::File(SourceSpan {
                        path,
                        start_utf8,
                        end_utf8,
                    }) if path == &slot.path
                        && *start_utf8 == slot.end_utf8
                        && *end_utf8 == slot.end_utf8
                )
        });
        if is_trailing_scanner_space {
            slot.event_ids.push(candidate_id);
            assigned_event_ids.insert(candidate_id);
        }
    }
}

fn slot_overlaps_suppressed_range(slot: &ScannerTextSlot, range: &SuppressedSourceRange) -> bool {
    slot.execution_anchor == range.execution_anchor
        && slot.path == range.path
        && slot.start_utf8 < range.end_utf8
        && range.start_utf8 < slot.end_utf8
}

fn event_payloads_match(
    originals: &[RenderEventEnvelope],
    replacements: &[RenderEventEnvelope],
) -> bool {
    originals.len() == replacements.len()
        && originals
            .iter()
            .zip(replacements)
            .all(|(original, replacement)| original.event == replacement.event)
}

/// A place in one execution of a source file. A file that is input twice has
/// equal offsets in both executions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InsertionPoint<'a> {
    path: &'a Utf8Path,
    start_utf8: u32,
    execution: Option<(&'a [VmReplayFrame], Option<u64>)>,
}

impl InsertionPoint<'_> {
    fn is_reached_by(
        &self,
        event: &RenderEventEnvelope,
        execution_anchor: Option<&VmExecutionAnchor>,
    ) -> bool {
        event_anchor(event)
            .is_some_and(|(path, start, _)| path == self.path && start >= self.start_utf8)
            && match (self.execution, execution_anchor) {
                (Some((stack, occurrence)), Some(anchor)) => {
                    anchor.continuation_stack == stack
                        && occurrence.is_none_or(|occurrence| occurrence == anchor.occurrence)
                }
                _ => true,
            }
    }
}

/// The last start offset of the events in every execution of a source file.
#[derive(Debug, Default)]
struct ExecutionExtents<'a> {
    last_start: HashMap<(&'a Utf8Path, Option<(&'a [VmReplayFrame], Option<u64>)>), u32>,
}

impl<'a> ExecutionExtents<'a> {
    fn new(
        events: &'a [RenderEventEnvelope],
        execution_anchor: impl Fn(&RenderEventEnvelope) -> Option<&'a VmExecutionAnchor>,
    ) -> Self {
        let mut extents = Self::default();
        for event in events {
            let Some((path, start, _)) = event_anchor(event) else {
                continue;
            };
            let mut extend = |execution| {
                let last_start = extents.last_start.entry((path, execution)).or_default();
                *last_start = (*last_start).max(start);
            };
            extend(None);
            if let Some(anchor) = execution_anchor(event) {
                let stack = anchor.continuation_stack.as_slice();
                extend(Some((stack, None)));
                extend(Some((stack, Some(anchor.occurrence))));
            }
        }
        extents
    }

    /// Finds the place of an offset. Without a later event in the same
    /// execution, that is where the file that input this one continues.
    fn insertion_point(
        &self,
        path: &'a Utf8Path,
        start_utf8: u32,
        execution_anchor: Option<&'a VmExecutionAnchor>,
    ) -> InsertionPoint<'a> {
        let anywhere = InsertionPoint {
            path,
            start_utf8,
            execution: None,
        };
        let Some(anchor) = execution_anchor.filter(|anchor| anchor.path == path) else {
            return anywhere;
        };
        let stack = anchor.continuation_stack.as_slice();
        let own = InsertionPoint {
            execution: Some((stack, Some(anchor.occurrence))),
            ..anywhere
        };
        if !self.last_start.contains_key(&(path, own.execution))
            && self.last_start.contains_key(&(path, None))
        {
            return anywhere;
        }
        std::iter::once(own)
            .chain(
                stack
                    .iter()
                    .enumerate()
                    .map(|(depth, frame)| InsertionPoint {
                        path: &frame.path,
                        start_utf8: frame.source_offset_utf8,
                        execution: Some((&stack[depth + 1..], None)),
                    }),
            )
            .find(|point| {
                self.last_start
                    .get(&(point.path, point.execution))
                    .is_some_and(|last_start| *last_start >= point.start_utf8)
            })
            .unwrap_or(own)
    }
}

fn insert_unmatched_execution_events(
    events: &mut Vec<RenderEventEnvelope>,
    unmatched: Vec<RenderEventEnvelope>,
    forced_execution_ranges: &[ExecutionAuthorityRange],
    executed_event_anchors: &HashMap<EventSequence, VmExecutionAnchor>,
    scanner_event_anchors: &HashMap<EventSequence, VmExecutionAnchor>,
    kept_math: &HashSet<EventSequence>,
) {
    if unmatched.is_empty() {
        return;
    }
    let execution_anchor = |event: &RenderEventEnvelope| {
        executed_event_anchors
            .get(&event.meta.sequence)
            .or_else(|| scanner_event_anchors.get(&event.meta.sequence))
    };
    let extents = ExecutionExtents::new(events, execution_anchor);
    // Keep both buffers immutable while planning insertions. The first n IDs
    // name original events, the remaining IDs refer to unmatched events.
    let n = events.len();
    let mut fallbacks = HashMap::<&Utf8Path, Vec<(u32, u32, usize)>>::new();
    for (id, event) in events.iter().chain(&unmatched).enumerate() {
        if matches!(event.event, RenderEvent::RawFallback(_)) {
            for span in provenance_spans(&event.meta.source) {
                fallbacks.entry(span.path.as_path()).or_default().push((
                    span.start_utf8,
                    span.end_utf8,
                    id,
                ));
            }
        }
    }
    for spans in fallbacks.values_mut() {
        spans.sort_unstable();
    }
    let mut scanner_semantic_ranges = HashMap::<Utf8PathBuf, Vec<(u32, u32)>>::new();
    for event in events.iter().filter(|event| {
        !matches!(event.event, RenderEvent::RawFallback(_))
            && matches!(
                event.meta.producer,
                EventProducer::ScannerRecovery | EventProducer::Fallback
            )
    }) {
        for span in provenance_spans(&event.meta.source) {
            if span.start_utf8 < span.end_utf8 {
                scanner_semantic_ranges
                    .entry(span.path.clone())
                    .or_default()
                    .push((span.start_utf8, span.end_utf8));
            }
        }
    }
    for ranges in scanner_semantic_ranges.values_mut() {
        ranges.sort_unstable();
        let mut merged = Vec::<(u32, u32)>::with_capacity(ranges.len());
        for (start, end) in ranges.drain(..) {
            if let Some((_, previous_end)) = merged.last_mut()
                && start <= *previous_end
            {
                *previous_end = (*previous_end).max(end);
            } else {
                merged.push((start, end));
            }
        }
        *ranges = merged;
    }

    // right.last() is the next candidate. Advancing or rewinding this cursor
    // only moves IDs, even when thousands of groups precede a large tail.
    let mut left = Vec::new();
    let mut right = (0..n).rev().collect::<Vec<_>>();
    let mut removed = vec![false; n + unmatched.len()];
    let mut cursor: Option<InsertionPoint> = None;
    let mut index = 0;
    while index < unmatched.len() {
        let Some(anchor) = event_anchor(&unmatched[index]) else {
            index += 1;
            continue;
        };
        if !is_insertable_unmatched_event(
            &unmatched[index],
            forced_execution_ranges,
            executed_event_anchors.get(&unmatched[index].meta.sequence),
        ) {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < unmatched.len()
            && is_insertable_unmatched_event(
                &unmatched[end],
                forced_execution_ranges,
                executed_event_anchors.get(&unmatched[end].meta.sequence),
            )
            && executed_event_anchors.get(&unmatched[end].meta.sequence)
                == executed_event_anchors.get(&unmatched[index].meta.sequence)
            && event_anchor(&unmatched[end]).as_ref() == Some(&anchor)
        {
            end += 1;
        }
        let has_scanner_semantics = scanner_semantic_ranges.get(anchor.0).is_some_and(|ranges| {
            let upper = ranges.partition_point(|(start, _)| *start < anchor.2);
            upper > 0 && ranges[upper - 1].1 > anchor.1
        });
        let forced_execution = unmatched[index..end].iter().any(|event| {
            event_is_in_forced_execution_range(
                event,
                forced_execution_ranges,
                executed_event_anchors.get(&event.meta.sequence),
            )
        });
        if let Some(spans) = fallbacks.get(anchor.0) {
            let first = if forced_execution {
                0
            } else {
                spans.partition_point(|s| s.0 < anchor.1)
            };
            for &(start, stop, id) in &spans[first..] {
                if start > anchor.1 && (!forced_execution || start >= anchor.2) {
                    break;
                }
                if id < n + index
                    && ((!has_scanner_semantics && start == anchor.1)
                        || (forced_execution && start < anchor.2 && anchor.1 < stop))
                {
                    removed[id] = true;
                }
            }
        }
        // The scanner events of this source stay, and only math that they do not
        // hold joins them.
        let inserted = (index..end)
            .filter(|index| {
                !has_scanner_semantics || kept_math.contains(&unmatched[*index].meta.sequence)
            })
            .map(|index| n + index)
            .collect::<Vec<_>>();
        if inserted.is_empty() {
            index = end;
            continue;
        }
        // Before the previous insertion no event on this path had a start
        // at or beyond the old anchor. For a later anchor the same prefix
        // still cannot match. Equal offsets must include the previous insert.
        let point = extents.insertion_point(
            anchor.0,
            anchor.1,
            executed_event_anchors.get(&unmatched[index].meta.sequence),
        );
        if cursor.is_some_and(|previous| {
            previous.path != point.path
                || previous.execution != point.execution
                || previous.start_utf8 > point.start_utf8
        }) {
            right.extend(left.drain(..).rev());
        }
        while let Some(&id) = right.last() {
            let candidate = if id < n {
                &events[id]
            } else {
                &unmatched[id - n]
            };
            if !removed[id] && point.is_reached_by(candidate, execution_anchor(candidate)) {
                break;
            }
            right.pop();
            left.push(id);
        }
        right.extend(inserted.into_iter().rev());
        cursor = Some(point);
        index = end;
    }
    let mut destinations = vec![usize::MAX; removed.len()];
    for (position, id) in left
        .into_iter()
        .chain(right.into_iter().rev())
        .filter(|&id| !removed[id])
        .enumerate()
    {
        destinations[id] = position;
    }
    apply_event_order(events, unmatched, destinations);
}

pub(super) fn apply_event_order(
    events: &mut Vec<RenderEventEnvelope>,
    unmatched: Vec<RenderEventEnvelope>,
    mut destinations: Vec<usize>,
) {
    // Compact both buffers in input order, then resolve permutation cycles
    // in place without cloning the provenance and payload of every insert.
    let n = events.len();
    let mut original = destinations[..n].iter();
    events.retain(|_| original.next() != Some(&usize::MAX));
    let additions = destinations[n..]
        .iter()
        .filter(|&&d| d != usize::MAX)
        .count();
    events.reserve_exact(additions);
    events.extend(
        unmatched
            .into_iter()
            .zip(&destinations[n..])
            .filter_map(|(event, &dest)| (dest != usize::MAX).then_some(event)),
    );
    destinations.retain(|&d| d != usize::MAX);
    debug_assert_eq!(events.len(), destinations.len());
    for i in 0..destinations.len() {
        while destinations[i] != i {
            let target = destinations[i];
            destinations.swap(i, target);
            events.swap(i, target);
        }
    }
}

fn is_insertable_unmatched_event(
    event: &RenderEventEnvelope,
    forced_execution_ranges: &[ExecutionAuthorityRange],
    execution_anchor: Option<&VmExecutionAnchor>,
) -> bool {
    event.meta.producer == EventProducer::Macro
        || (event.meta.producer == EventProducer::Primitive
            && (matches!(event.event, RenderEvent::PageBreak(_))
                || is_math(&event.event)
                || (matches!(
                    event.event,
                    RenderEvent::Text(_)
                        | RenderEvent::Space(_)
                        | RenderEvent::LineBreak(_)
                        | RenderEvent::ParagraphBreak(_)
                ) && event_is_in_forced_execution_range(
                    event,
                    forced_execution_ranges,
                    execution_anchor,
                ))))
}

fn event_is_in_forced_execution_range(
    event: &RenderEventEnvelope,
    forced_execution_ranges: &[ExecutionAuthorityRange],
    execution_anchor: Option<&VmExecutionAnchor>,
) -> bool {
    forced_execution_ranges.iter().any(|range| {
        execution_anchor == Some(&range.execution_anchor)
            && provenance_spans(&event.meta.source).any(|span| {
                span.path == range.path
                    && span.start_utf8 < range.end_utf8
                    && range.start_utf8 < span.end_utf8
            })
    })
}

fn event_anchor(event: &RenderEventEnvelope) -> Option<(&Utf8Path, u32, u32)> {
    match &event.meta.source.primary {
        ProvenanceSpan::File(span) => Some((span.path.as_path(), span.start_utf8, span.end_utf8)),
        ProvenanceSpan::Generated(_) => None,
    }
}

fn provenance_spans(source: &SourceProvenance) -> impl Iterator<Item = &SourceSpan> {
    std::iter::once(&source.primary)
        .chain(source.related.iter().map(|related| &related.span))
        .filter_map(|span| match span {
            ProvenanceSpan::File(span) => Some(span),
            ProvenanceSpan::Generated(_) => None,
        })
}

#[cfg(test)]
mod tests {
    use tex_tokens::ControlSequenceInterner;

    use super::*;

    #[test]
    fn discarded_argument_lookahead_does_not_duplicate_expansion_ends() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        let mut queue = VecDeque::new();
        vm.queue_macro_expansion("wrapper", 0, 8, Vec::new(), &mut queue);
        let begin = vm.pop_next_token(&mut queue).unwrap();
        vm.execute_token(begin, &mut queue);
        vm.token_execution_active = true;
        assert!(!vm.consume_text_keyword(&mut queue, "plus"));
        vm.token_execution_active = false;
        vm.requeue_semantic_expansion_ends(&mut queue);
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn nested_wrapper_markers_are_transparent_to_argument_scanning() {
        let source = r"\def\outerwrap{\innerwrap}\def\innerwrap{\accept}\def\accept#1{X#1Y}\begin{document}\outerwrap{A}Tail\end{document}";
        for capture in [false, true] {
            let mut interner = ControlSequenceInterner::new();
            let mut vm = Vm::new(&mut interner);
            vm.set_entry_source_path("main.tex");
            if capture {
                vm.enable_render_event_capture();
            }
            let outcome = vm.run_plain(source);
            assert_eq!(outcome.output, "XAYTail");
            assert!(vm.semantic_text.expansion_stack.is_empty());
            assert!(vm.semantic_text.marker_actions.is_empty());
            assert!(vm.semantic_text.deferred_expansion_ends.is_empty());
        }
    }

    #[test]
    fn consumed_expansion_end_does_not_own_the_next_batch() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("preamble.sty");
        vm.enable_render_event_capture();
        // The inner macro reads a token beyond its wrapper's replacement.
        vm.run_plain(r"\def\consume#1{}\def\wrapper{\consume}\wrapper\relax");
        let snapshot = vm.snapshot();
        let text = &snapshot.semantic_capture.as_ref().unwrap().text;
        assert!(text.expansion_stack.is_empty());
        assert!(text.marker_actions.is_empty());
        drop(vm);

        let mut vm = Vm::try_restore(&mut interner, &snapshot).unwrap();
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        let outcome = vm.run_plain(r"\begin{document}Alpha \def\word{Beta}\word\end{document}");
        let words = outcome
            .render_events
            .iter()
            .filter_map(|event| {
                let RenderEvent::Text(text) = &event.event else {
                    return None;
                };
                let ProvenanceSpan::File(span) = &event.meta.source.primary else {
                    panic!("expected file provenance")
                };
                assert_eq!(span.path.as_str(), "main.tex");
                Some((text.text.as_str(), event.meta.source.expansion_stack.len()))
            })
            .collect::<Vec<_>>();
        assert_eq!(words, [("Alpha", 0), ("Beta", 1)]);
    }

    #[test]
    fn eof_text_slot_claims_adjacent_zero_width_scanner_space() {
        let path = Utf8PathBuf::from("body.tex");
        let mut slots = vec![ScannerTextSlot {
            path: path.clone(),
            start_utf8: 0,
            end_utf8: 4,
            event_ids: vec![1],
            execution_anchor: VmExecutionAnchor {
                path: path.clone(),
                continuation_stack: Vec::new(),
                occurrence: 0,
            },
            preserve_leading_space: false,
        }];
        let trailing_space = RenderEventEnvelope::try_from_origin(
            RenderEvent::Space(SpaceEvent {
                kind: SpaceKind::Interword,
            }),
            EventBuildContext::new(2, SourceProvenance::file(path.clone(), 4, 4)),
            EventOrigin::scanner_recovery(RecoveryConfidence::Medium),
        )
        .expect("scanner-space fixture must use a valid event origin");
        assert_eq!(
            trailing_space.meta.confidence,
            tex_render_model::SemanticConfidence::Medium
        );
        let sources = HashMap::from([(path, "word".to_string())]);

        attach_trailing_scanner_spaces_to_eof_slots(&mut slots, &[trailing_space], &sources);

        assert_eq!(slots[0].event_ids, vec![1, 2]);
    }

    #[test]
    fn batch_order_matches_sequential_splicing_across_files_and_tied_groups() {
        let text = |sequence, position: u32| {
            let path = if position < 3 { "a.tex" } else { "b.tex" };
            let start = position % 3;
            RenderEventEnvelope::try_from_origin(
                RenderEvent::Text(TextEvent { text: "x".into() }),
                EventBuildContext::new(sequence, SourceProvenance::file(path, start, start + 1)),
                EventOrigin::macro_expansion(),
            )
            .unwrap()
        };
        // Every four-event stream over three offsets in each of two files.
        for mut pattern in 0..6_u32.pow(4) {
            let mut actual = vec![text(1, 4), text(2, 1), text(3, 0)];
            let mut expected = actual.clone();
            let unmatched = (4..8)
                .map(|sequence| {
                    let event = text(sequence, pattern % 6);
                    pattern /= 6;
                    event
                })
                .collect::<Vec<_>>();
            for group in unmatched.chunk_by(|a, b| event_anchor(a) == event_anchor(b)) {
                let (path, start, _) = event_anchor(&group[0]).unwrap();
                let index = expected
                    .iter()
                    .position(|event| {
                        event_anchor(event).is_some_and(|(p, s, _)| p == path && s >= start)
                    })
                    .unwrap_or(expected.len());
                expected.splice(index..index, group.iter().cloned());
            }
            insert_unmatched_execution_events(
                &mut actual,
                unmatched,
                &[],
                &HashMap::new(),
                &HashMap::new(),
                &HashSet::new(),
            );
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn unmatched_insertion_handles_removals_file_changes_and_backtracking() {
        use tex_render_model::{FallbackReason, RawFallbackEvent};

        let context = |sequence, path: &str, start, end| {
            EventBuildContext::new(
                sequence,
                SourceProvenance::file(Utf8PathBuf::from(path), start, end),
            )
        };
        let text = |sequence, path: &str, start, end| {
            RenderEventEnvelope::try_from_origin(
                RenderEvent::Text(TextEvent { text: "x".into() }),
                context(sequence, path, start, end),
                EventOrigin::macro_expansion(),
            )
            .unwrap()
        };
        let fallback = |sequence, start| {
            RenderEventEnvelope::try_from_origin(
                RenderEvent::RawFallback(RawFallbackEvent {
                    source_excerpt: "x".into(),
                    expanded_text: None,
                    normalized_visible_text: None,
                    environment: None,
                    reason: FallbackReason::UnsupportedEnvironment,
                    source_hash: None,
                    full_source_artifact: None,
                    table_rules: Vec::new(),
                    table_cell_spans: Vec::new(),
                    table_columns: Vec::new(),
                    table_width_spec: None,
                    truncated: false,
                }),
                context(sequence, "a.tex", start, 15),
                EventOrigin::raw_fallback(),
            )
            .unwrap()
        };
        let anchor = VmExecutionAnchor {
            path: "a.tex".into(),
            continuation_stack: Vec::new(),
            occurrence: 0,
        };
        let range = ExecutionAuthorityRange {
            path: anchor.path.clone(),
            start_utf8: 9,
            end_utf8: 10,
            execution_anchor: anchor.clone(),
        };
        let mut events = vec![
            text(1, "b.tex", 7, 8),
            fallback(2, 1),
            fallback(3, 2),
            text(4, "a.tex", 20, 21),
            text(5, "a.tex", 12, 13),
        ];
        let unmatched = vec![
            text(6, "a.tex", 5, 6),
            text(7, "a.tex", 9, 10), // Removing both fallbacks shifts the insertion point.
            text(8, "a.tex", 9, 11),
            text(9, "a.tex", 3, 4),
            text(10, "b.tex", 6, 7),
        ];
        insert_unmatched_execution_events(
            &mut events,
            unmatched,
            &[range],
            &HashMap::from([(7, anchor)]),
            &HashMap::new(),
            &HashSet::new(),
        );

        assert_eq!(
            events
                .iter()
                .map(|event| event.meta.sequence)
                .collect::<Vec<_>>(),
            vec![10, 1, 9, 6, 8, 7, 4, 5]
        );
    }

    #[test]
    fn unmatched_macro_events_only_fill_scanner_semantic_gaps() {
        let path = Utf8PathBuf::from("main.tex");
        let scanner_event = |sequence, start_utf8, end_utf8, text: &str| {
            RenderEventEnvelope::try_from_origin(
                RenderEvent::Text(TextEvent {
                    text: text.to_string(),
                }),
                EventBuildContext::new(
                    sequence,
                    SourceProvenance::file(path.clone(), start_utf8, end_utf8),
                ),
                EventOrigin::scanner_recovery(RecoveryConfidence::Medium),
            )
            .expect("scanner-text fixture must use a valid event origin")
        };
        let macro_event = |sequence, start_utf8, end_utf8, text: &str| {
            RenderEventEnvelope::try_from_origin(
                RenderEvent::Text(TextEvent {
                    text: text.to_string(),
                }),
                EventBuildContext::new(
                    sequence,
                    SourceProvenance::file(path.clone(), start_utf8, end_utf8),
                ),
                EventOrigin::macro_expansion(),
            )
            .expect("macro-text fixture must use a valid event origin")
        };
        let anchor = VmExecutionAnchor {
            path: path.clone(),
            continuation_stack: Vec::new(),
            occurrence: 0,
        };
        let mut events = vec![
            scanner_event(1, 0, 5, "left"),
            scanner_event(2, 10, 15, "right"),
        ];
        let unmatched = vec![
            macro_event(3, 6, 9, "gap"),
            macro_event(4, 12, 14, "overlap"),
        ];
        assert!(events.iter().all(|event| {
            event.meta.producer == EventProducer::ScannerRecovery
                && event.meta.confidence == tex_render_model::SemanticConfidence::Medium
        }));
        assert!(unmatched.iter().all(|event| {
            event.meta.producer == EventProducer::Macro
                && event.meta.confidence == tex_render_model::SemanticConfidence::High
        }));
        let executed_event_anchors = HashMap::from([(3, anchor.clone()), (4, anchor)]);

        insert_unmatched_execution_events(
            &mut events,
            unmatched,
            &[],
            &executed_event_anchors,
            &HashMap::new(),
            &HashSet::new(),
        );

        assert_eq!(
            events
                .iter()
                .map(|event| event.meta.sequence)
                .collect::<Vec<_>>(),
            vec![1, 3, 2]
        );
    }

    #[test]
    fn restored_preamble_reconciles_a_leading_body_fragment_space() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        let preamble = vm.run_plain(r"\documentclass{article}\begin{document}");
        vm.set_render_event_prefix(preamble.render_events);
        let snapshot = vm.snapshot();

        let mut restored = Vm::restore(&mut interner, &snapshot);
        restored.set_entry_source_path("main.tex");
        restored.enable_render_event_capture();
        let outcome = restored.run_plain_fragment("\nAlpha Beta", true);
        let visible = outcome
            .render_events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::Text(text) => Some(text.text.as_str()),
                RenderEvent::Space(_) => Some(" "),
                _ => None,
            })
            .collect::<String>();

        assert_eq!(visible, "Alpha Beta", "{:#?}", outcome.render_events);
        assert!(outcome.render_events.iter().all(|event| {
            !matches!(event.event, RenderEvent::Text(_) | RenderEvent::Space(_))
                || event.meta.producer != EventProducer::ScannerRecovery
        }));
    }
}
