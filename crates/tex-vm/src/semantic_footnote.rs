use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    mem,
    ops::Range,
};

use camino::{Utf8Path, Utf8PathBuf};
use tex_render_model::{
    BeginBlockEvent, BeginFootnoteEvent, BlockKind, EndBlockEvent, EndFootnoteEvent,
    EventBuildContext, EventProducer, EventSequence, FootnoteCommandKind, FootnoteId,
    FootnoteMarkEvent, ProvenanceSpan, RenderEvent, RenderEventEnvelope, SourceProvenance,
    SourceSpan, SourceSpanRole,
};
use tex_tokens::{ControlSequenceId, Token};

use crate::{
    Vm,
    input::QueueItem,
    semantic_text::event_origin_for_executed_producer,
    semantic_transaction::ExecutedSemanticFlowMark,
    snapshot::{
        VmActiveFootnoteCaptureSnapshot, VmPendingFootnoteMarkSnapshot,
        VmScannerFootnoteSlotSnapshot, VmSemanticFootnoteSnapshot,
    },
};

#[derive(Debug)]
pub(super) struct SemanticFootnoteState {
    scanner_slots: Vec<ScannerFootnoteSlot>,
    completed_transactions: Vec<Vec<RenderEventEnvelope>>,
    marker_actions: HashMap<ControlSequenceId, ActiveFootnoteCapture>,
    next_marker_id: u64,
    next_note_id: FootnoteId,
    pending_mark: Option<PendingFootnoteMark>,
    /// Where the output holds the text of footnotes.
    output_ranges: Vec<Range<usize>>,
}

impl Default for SemanticFootnoteState {
    fn default() -> Self {
        Self {
            scanner_slots: Vec::new(),
            completed_transactions: Vec::new(),
            marker_actions: HashMap::new(),
            next_marker_id: 0,
            next_note_id: 1,
            pending_mark: None,
            output_ranges: Vec::new(),
        }
    }
}

#[derive(Debug)]
struct ScannerFootnoteSlot {
    path: Utf8PathBuf,
    start_utf8: u32,
    end_utf8: u32,
    event_ids: Vec<EventSequence>,
}

#[derive(Debug)]
struct ActiveFootnoteCapture {
    marker_id: u64,
    begin_event: RenderEventEnvelope,
    event_mark: ExecutedSemanticFlowMark,
    transaction_mark: usize,
    output_start: usize,
}

#[derive(Debug, Clone)]
struct PendingFootnoteMark {
    note_id: FootnoteId,
    marker: Option<String>,
}

impl Vm<'_> {
    pub(super) fn semantic_footnote_snapshot(&self) -> VmSemanticFootnoteSnapshot {
        let mut scanner_slots = self
            .semantic_footnote
            .scanner_slots
            .iter()
            .map(|slot| VmScannerFootnoteSlotSnapshot {
                path: slot.path.clone(),
                start_utf8: slot.start_utf8,
                end_utf8: slot.end_utf8,
                event_ids: slot.event_ids.clone(),
            })
            .collect::<Vec<_>>();
        scanner_slots.sort_by(|left, right| {
            (&left.path, left.start_utf8, left.end_utf8).cmp(&(
                &right.path,
                right.start_utf8,
                right.end_utf8,
            ))
        });
        let mut active_actions = self
            .semantic_footnote
            .marker_actions
            .iter()
            .map(|(name, capture)| VmActiveFootnoteCaptureSnapshot {
                control_sequence: self.interner.resolve(*name).unwrap_or("").to_string(),
                marker_id: capture.marker_id,
                begin_event: capture.begin_event.clone(),
                text_flow_mark: capture.event_mark.text_flow_mark().snapshot(),
                inline_event_mark: capture.event_mark.inline_event_mark().snapshot(),
                math_event_mark: capture
                    .event_mark
                    .math_event_mark()
                    .try_into()
                    .unwrap_or(u64::MAX),
                transaction_mark: capture.transaction_mark.try_into().unwrap_or(u64::MAX),
            })
            .collect::<Vec<_>>();
        active_actions.sort_by(|left, right| left.control_sequence.cmp(&right.control_sequence));
        VmSemanticFootnoteSnapshot {
            scanner_slots,
            completed_transactions: self.semantic_footnote.completed_transactions.clone(),
            active_actions,
            next_marker_id: self.semantic_footnote.next_marker_id,
            next_note_id: self.semantic_footnote.next_note_id,
            pending_mark: self.semantic_footnote.pending_mark.as_ref().map(|pending| {
                VmPendingFootnoteMarkSnapshot {
                    note_id: pending.note_id,
                    marker: pending.marker.clone(),
                }
            }),
        }
    }

    pub(super) fn restore_semantic_footnote_snapshot(
        &mut self,
        snapshot: &VmSemanticFootnoteSnapshot,
    ) {
        self.semantic_footnote.scanner_slots = snapshot
            .scanner_slots
            .iter()
            .map(|slot| ScannerFootnoteSlot {
                path: slot.path.clone(),
                start_utf8: slot.start_utf8,
                end_utf8: slot.end_utf8,
                event_ids: slot.event_ids.clone(),
            })
            .collect();
        self.semantic_footnote.completed_transactions = snapshot.completed_transactions.clone();
        self.semantic_footnote.marker_actions.clear();
        for capture in &snapshot.active_actions {
            let name = self.interner.intern(&capture.control_sequence);
            self.semantic_footnote.marker_actions.insert(
                name,
                ActiveFootnoteCapture {
                    marker_id: capture.marker_id,
                    begin_event: capture.begin_event.clone(),
                    event_mark: ExecutedSemanticFlowMark::from_parts(
                        crate::semantic_text::ExecutedTextFlowMark::restore(
                            &capture.text_flow_mark,
                        ),
                        crate::semantic_inline::ExecutedInlineEventMark::restore(
                            &capture.inline_event_mark,
                        ),
                        capture
                            .math_event_mark
                            .try_into()
                            .expect("validated footnote math event mark"),
                    ),
                    output_start: self.output.len(),
                    transaction_mark: capture
                        .transaction_mark
                        .try_into()
                        .expect("validated footnote transaction mark"),
                },
            );
        }
        self.semantic_footnote.next_marker_id = snapshot.next_marker_id;
        self.semantic_footnote.next_note_id = snapshot.next_note_id;
        self.semantic_footnote.pending_mark =
            snapshot
                .pending_mark
                .as_ref()
                .map(|pending| PendingFootnoteMark {
                    note_id: pending.note_id,
                    marker: pending.marker.clone(),
                });
    }

    pub(super) fn allocate_footnote_id(&mut self) -> FootnoteId {
        let note_id = self.semantic_footnote.next_note_id;
        self.semantic_footnote.next_note_id = note_id
            .checked_add(1)
            .expect("semantic footnote identity exhausted");
        note_id
    }

    pub(super) fn record_scanner_footnote_slot(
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
        self.semantic_footnote
            .scanner_slots
            .push(ScannerFootnoteSlot {
                path: path.to_owned(),
                start_utf8,
                end_utf8,
                event_ids,
            });
    }

    pub(super) fn record_overridden_footnote_invocation(
        &mut self,
        command_name: &str,
        start_utf8: u32,
        end_utf8: u32,
    ) {
        if matches!(
            command_name,
            "footnote" | "footnotemark" | "footnotetext" | "tablefootnote"
        ) {
            self.record_suppressed_source_range(start_utf8, end_utf8);
        }
    }

    pub(super) fn emit_executed_footnote_mark(
        &mut self,
        marker: Option<String>,
        invocation_start_utf8: u32,
        invocation_end_utf8: u32,
    ) {
        if !self.render_event_capture || !self.execution_in_document {
            return;
        }

        self.separate_executed_inline_content();
        let (mut source, producer) =
            self.executed_semantic_source(invocation_start_utf8, invocation_end_utf8);
        if producer == EventProducer::Primitive {
            source = SourceProvenance::file(
                self.current_execution_source_path(),
                invocation_start_utf8,
                invocation_end_utf8,
            );
        }
        let note_id = self.allocate_footnote_id();
        let event_id = self.render_events.allocate_event_sequence();
        let event = RenderEventEnvelope::try_from_origin(
            RenderEvent::FootnoteMark(FootnoteMarkEvent {
                note_id,
                marker: marker.clone(),
            }),
            EventBuildContext::new(event_id, source),
            event_origin_for_executed_producer(producer),
        )
        .expect("executed footnote marks use an origin valid for ordinary events");
        self.semantic_footnote
            .completed_transactions
            .push(vec![event]);
        self.semantic_footnote.pending_mark = Some(PendingFootnoteMark { note_id, marker });
        self.mark_executed_inline_content();
    }

    /// The output since `start` that is not the text of a footnote. Verbatim text is
    /// protected as in [`Self::captured_output_since`].
    pub(super) fn output_without_footnotes(&self, start: usize) -> String {
        let mut text = String::new();
        let mut cursor = start;
        let ranges = &self.semantic_footnote.output_ranges;
        for range in &ranges[ranges.partition_point(|range| range.start < start)..] {
            text.push_str(&self.captured_output_between(cursor..range.start));
            cursor = range.end;
        }
        text.push_str(&self.captured_output_since(cursor));
        text
    }

    pub(super) fn take_output(&mut self) -> String {
        self.semantic_footnote.output_ranges.clear();
        mem::take(&mut self.output)
    }

    pub(super) fn finish_semantic_footnote_document(&mut self) {
        self.semantic_footnote.pending_mark = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_executed_footnote(
        &mut self,
        command: FootnoteCommandKind,
        mut marker: Option<String>,
        invocation_start_utf8: u32,
        invocation_end_utf8: u32,
        content_start_utf8: u32,
        content_end_utf8: u32,
        content_tokens: Vec<Token>,
        queue: &mut VecDeque<QueueItem>,
    ) {
        if !self.render_event_capture || !self.execution_in_document {
            for token in content_tokens.into_iter().rev() {
                self.push_token_front(queue, token);
            }
            return;
        }

        self.separate_executed_inline_content();
        let (mut source, producer) =
            self.executed_semantic_source(content_start_utf8, content_end_utf8);
        if producer == EventProducer::Primitive {
            let path = self.current_execution_source_path();
            source =
                SourceProvenance::file(path.clone(), invocation_start_utf8, invocation_end_utf8)
                    .with_related(
                        SourceSpanRole::ArgumentContent,
                        ProvenanceSpan::File(SourceSpan {
                            path,
                            start_utf8: content_start_utf8,
                            end_utf8: content_end_utf8,
                        }),
                    );
        }

        let marker_conflicts_with_pending = marker
            .as_ref()
            .zip(
                self.semantic_footnote
                    .pending_mark
                    .as_ref()
                    .and_then(|pending| pending.marker.as_ref()),
            )
            .is_some_and(|(explicit, pending)| explicit != pending);
        let pending_mark =
            if command == FootnoteCommandKind::FootnoteText && !marker_conflicts_with_pending {
                self.semantic_footnote.pending_mark.take()
            } else {
                None
            };
        if marker.is_none() {
            marker = pending_mark
                .as_ref()
                .and_then(|pending| pending.marker.clone());
        }
        let note_id =
            pending_mark.map_or_else(|| self.allocate_footnote_id(), |pending| pending.note_id);
        let event_id = self.render_events.allocate_event_sequence();
        let begin_event = RenderEventEnvelope::try_from_origin(
            RenderEvent::BeginFootnote(BeginFootnoteEvent {
                note_id,
                marker,
                command,
                draw_reference: command != FootnoteCommandKind::FootnoteText,
            }),
            EventBuildContext::new(event_id, source),
            event_origin_for_executed_producer(producer),
        )
        .expect("executed footnote starts use an origin valid for ordinary events");

        let marker_id = self.semantic_footnote.next_marker_id;
        self.semantic_footnote.next_marker_id += 1;
        let marker_name = self
            .interner
            .intern(&format!("latexd@semantic@footnote@end@{marker_id}"));
        let event_mark = self.mark_executed_semantic_flow();
        let transaction_mark = self.semantic_footnote.completed_transactions.len();
        let output_start = self.output.len();
        self.semantic_footnote.marker_actions.insert(
            marker_name,
            ActiveFootnoteCapture {
                marker_id,
                begin_event,
                event_mark,
                transaction_mark,
                output_start,
            },
        );
        self.output.push(' ');
        self.legacy_output_last_char = Some(' ');

        self.push_token_front(
            queue,
            Token::control_sequence(
                marker_name,
                invocation_start_utf8 as usize,
                invocation_end_utf8 as usize,
            ),
        );
        for token in content_tokens.into_iter().rev() {
            self.push_token_front(queue, token);
        }
    }

    pub(super) fn is_in_executed_footnote(&self) -> bool {
        !self.semantic_footnote.marker_actions.is_empty()
    }

    pub(super) fn execute_semantic_footnote_marker(&mut self, name: ControlSequenceId) -> bool {
        let Some(capture) = self.semantic_footnote.marker_actions.remove(&name) else {
            return false;
        };

        let mut body_events = self.take_executed_semantic_events_since(capture.event_mark);
        for transaction in self
            .semantic_footnote
            .completed_transactions
            .split_off(capture.transaction_mark)
        {
            body_events.extend(transaction);
        }
        body_events.sort_by_key(|event| event.meta.sequence);

        let note_id = match capture.begin_event.event {
            RenderEvent::BeginFootnote(ref begin) => begin.note_id,
            _ => unreachable!("footnote capture must begin with a footnote event"),
        };
        let event_id = self.render_events.allocate_event_sequence();
        let end_event = RenderEventEnvelope::try_from_origin(
            RenderEvent::EndFootnote(EndFootnoteEvent { note_id }),
            EventBuildContext::new(event_id, capture.begin_event.meta.source.clone()),
            event_origin_for_executed_producer(capture.begin_event.meta.producer),
        )
        .expect("executed footnote ends use an origin valid for ordinary events");

        let mut transaction = Vec::with_capacity(body_events.len() + 2);
        transaction.push(capture.begin_event);
        transaction.extend(body_events);
        transaction.push(end_event);
        self.semantic_footnote
            .completed_transactions
            .push(transaction);
        self.output.push(' ');
        self.legacy_output_last_char = Some(' ');
        let ranges = &mut self.semantic_footnote.output_ranges;
        while ranges
            .last()
            .is_some_and(|range| range.start >= capture.output_start)
        {
            ranges.pop();
        }
        ranges.push(capture.output_start..self.output.len());
        self.mark_executed_inline_content();
        true
    }

    /// Lists are found apart from the other contents of a footnote.
    fn move_lists_into_footnotes(&mut self, transactions: &mut [Vec<RenderEventEnvelope>]) {
        if !self
            .render_events
            .iter()
            .any(|event| list_event_place(event).is_some())
        {
            return;
        }
        let mut events = self.render_events.take_events();
        events.retain(|event| {
            let Some(place) = list_event_place(event) else {
                return true;
            };
            let sequence = event.meta.sequence;
            let transaction = transactions.iter_mut().find(|transaction| {
                let (Some(begin), Some(end)) = (transaction.first(), transaction.last()) else {
                    return false;
                };
                let (RenderEvent::BeginFootnote(_), ProvenanceSpan::File(note)) =
                    (&begin.event, &begin.meta.source.primary)
                else {
                    return false;
                };
                if place == note {
                    // Both are from the same call of a macro.
                    return (begin.meta.sequence..end.meta.sequence).contains(&sequence);
                }
                place.path == note.path
                    && place.start_utf8 >= note.start_utf8
                    && place.end_utf8 <= note.end_utf8
            });
            let Some(transaction) = transaction else {
                return true;
            };
            let end = transaction.len() - 1;
            let at = transaction[1..end]
                .iter()
                .position(|other| match &other.meta.source.primary {
                    ProvenanceSpan::File(span) if span == place => other.meta.sequence > sequence,
                    ProvenanceSpan::File(span) => {
                        span.path == place.path && span.start_utf8 >= place.end_utf8
                    }
                    ProvenanceSpan::Generated(_) => false,
                })
                .map_or(end, |at| at + 1);
            transaction.insert(at, event.clone());
            false
        });
        self.render_events.replace_events(events);
    }

    pub(super) fn reconcile_executed_footnote_events(&mut self) {
        let slots = mem::take(&mut self.semantic_footnote.scanner_slots);
        let mut transactions = mem::take(&mut self.semantic_footnote.completed_transactions);
        self.move_lists_into_footnotes(&mut transactions);
        let mut deferred_removed_event_ids = BTreeSet::new();

        for slot in slots {
            let original_events = self
                .render_events
                .iter()
                .filter(|event| slot.event_ids.contains(&event.meta.sequence))
                .cloned()
                .collect::<Vec<_>>();
            let scanner_mark = original_events.iter().find_map(|event| match &event.event {
                RenderEvent::FootnoteMark(mark) => Some((mark.note_id, event.meta.source.clone())),
                _ => None,
            });
            let scanner_begin = original_events.iter().find_map(|event| match &event.event {
                RenderEvent::BeginFootnote(begin) => {
                    Some((begin.note_id, begin.command, event.meta.source.clone()))
                }
                _ => None,
            });
            let scanner_end_source = original_events.iter().find_map(|event| {
                matches!(event.event, RenderEvent::EndFootnote(_))
                    .then(|| event.meta.source.clone())
            });
            let matching = transactions.iter().position(|transaction| {
                let Some(root) = transaction.first() else {
                    return false;
                };
                let same_kind = if scanner_mark.is_some() {
                    matches!(root.event, RenderEvent::FootnoteMark(_))
                } else if let Some((_, scanner_command, _)) = scanner_begin.as_ref() {
                    matches!(
                        &root.event,
                        RenderEvent::BeginFootnote(begin) if begin.command == *scanner_command
                    )
                } else {
                    false
                };
                same_kind
                    && event_anchor(root).is_some_and(|(path, start_utf8, end_utf8)| {
                        path == slot.path
                            && start_utf8 == slot.start_utf8
                            && end_utf8 <= slot.end_utf8
                    })
            });

            if let Some(index) = matching {
                let mut transaction = transactions.remove(index);
                let scanner_note_id = scanner_mark
                    .as_ref()
                    .map(|(note_id, _)| *note_id)
                    .or_else(|| scanner_begin.as_ref().map(|(note_id, _, _)| *note_id))
                    .expect("matching transaction requires scanner footnote");
                let executed_note_id = transaction
                    .iter()
                    .find_map(|event| match &event.event {
                        RenderEvent::FootnoteMark(mark) => Some(mark.note_id),
                        RenderEvent::BeginFootnote(begin) => Some(begin.note_id),
                        _ => None,
                    })
                    .expect("executed footnote transaction identity");
                for event in transaction
                    .iter_mut()
                    .chain(transactions.iter_mut().flatten())
                {
                    match &mut event.event {
                        RenderEvent::BeginFootnote(begin) if begin.note_id == executed_note_id => {
                            begin.note_id = scanner_note_id;
                        }
                        RenderEvent::EndFootnote(end) if end.note_id == executed_note_id => {
                            end.note_id = scanner_note_id;
                        }
                        RenderEvent::FootnoteMark(mark) if mark.note_id == executed_note_id => {
                            mark.note_id = scanner_note_id;
                        }
                        _ => {}
                    }
                }
                for event in self.render_events.iter_mut() {
                    match &mut event.event {
                        RenderEvent::BeginFootnote(begin) if begin.note_id == executed_note_id => {
                            begin.note_id = scanner_note_id;
                        }
                        RenderEvent::EndFootnote(end) if end.note_id == executed_note_id => {
                            end.note_id = scanner_note_id;
                        }
                        RenderEvent::FootnoteMark(mark) if mark.note_id == executed_note_id => {
                            mark.note_id = scanner_note_id;
                        }
                        _ => {}
                    }
                }
                for capture in self.semantic_footnote.marker_actions.values_mut() {
                    match &mut capture.begin_event.event {
                        RenderEvent::BeginFootnote(begin) if begin.note_id == executed_note_id => {
                            begin.note_id = scanner_note_id;
                        }
                        _ => {}
                    }
                }
                if self
                    .semantic_footnote
                    .pending_mark
                    .as_ref()
                    .is_some_and(|pending| pending.note_id == executed_note_id)
                    && let Some(pending) = &mut self.semantic_footnote.pending_mark
                {
                    pending.note_id = scanner_note_id;
                }
                for event in &mut transaction {
                    match &mut event.event {
                        RenderEvent::FootnoteMark(mark) if mark.note_id == scanner_note_id => {
                            event.meta.source = scanner_mark
                                .as_ref()
                                .expect("matching mark transaction")
                                .1
                                .clone();
                        }
                        RenderEvent::BeginFootnote(begin) if begin.note_id == scanner_note_id => {
                            event.meta.source = scanner_begin
                                .as_ref()
                                .expect("matching body transaction")
                                .2
                                .clone();
                        }
                        RenderEvent::EndFootnote(end) if end.note_id == scanner_note_id => {
                            if let Some(source) = &scanner_end_source {
                                event.meta.source = source.clone();
                            }
                        }
                        _ => {}
                    }
                }
                let removed_event_ids = original_events
                    .iter()
                    .map(|event| event.meta.sequence)
                    .collect::<BTreeSet<_>>();
                if self
                    .render_events
                    .replace_transaction(&removed_event_ids, transaction.clone())
                    .is_none()
                {
                    deferred_removed_event_ids.extend(&removed_event_ids);
                    transactions.push(transaction);
                }
            } else if original_events
                .iter()
                .any(|event| self.semantic_source_is_suppressed(&event.meta.source))
            {
                let removed_event_ids = original_events
                    .iter()
                    .map(|event| event.meta.sequence)
                    .collect::<BTreeSet<_>>();
                if self
                    .render_events
                    .replace_transaction(&removed_event_ids, Vec::new())
                    .is_none()
                {
                    deferred_removed_event_ids.extend(removed_event_ids);
                }
            }
        }

        let mut events = self.render_events.take_events();
        events.retain(|event| !deferred_removed_event_ids.contains(&event.meta.sequence));
        for transaction in transactions {
            let Some((path, start_utf8, end_utf8)) = transaction.first().and_then(event_anchor)
            else {
                continue;
            };
            events.retain(|event| {
                !matches!(event.event, RenderEvent::RawFallback(_))
                    || !provenance_spans(&event.meta.source)
                        .any(|span| span.path == path && span.start_utf8 == start_utf8)
            });
            let insertion = events
                .iter()
                .position(|event| {
                    event_anchor(event).is_some_and(|(event_path, event_start, event_end)| {
                        event_path == path
                            && (event_start > start_utf8
                                || (event_start == start_utf8 && event_end >= end_utf8))
                    })
                })
                .unwrap_or(events.len());
            events.splice(insertion..insertion, transaction);
        }
        self.render_events.replace_events(events);
    }
}

/// Where a list event stands in the source.
fn list_event_place(event: &RenderEventEnvelope) -> Option<&SourceSpan> {
    let is_of_list = match &event.event {
        RenderEvent::ListItem(_) => true,
        RenderEvent::BeginBlock(BeginBlockEvent { block })
        | RenderEvent::EndBlock(EndBlockEvent { block }) => {
            matches!(block, BlockKind::List { .. })
        }
        _ => false,
    };
    match &event.meta.source.primary {
        ProvenanceSpan::File(span) if is_of_list => Some(span),
        _ => None,
    }
}

fn event_anchor(event: &RenderEventEnvelope) -> Option<(Utf8PathBuf, u32, u32)> {
    if event.meta.producer == EventProducer::Macro
        && let Some(ProvenanceSpan::File(span)) = event
            .meta
            .source
            .expansion_stack
            .last()
            .map(|frame| &frame.call_span)
    {
        return Some((span.path.clone(), span.start_utf8, span.end_utf8));
    }
    match &event.meta.source.primary {
        ProvenanceSpan::File(span) => Some((span.path.clone(), span.start_utf8, span.end_utf8)),
        ProvenanceSpan::Generated(_) => None,
    }
}

fn provenance_spans(source: &SourceProvenance) -> impl Iterator<Item = &SourceSpan> {
    std::iter::once(&source.primary)
        .chain(source.related.iter().map(|related| &related.span))
        .chain(source.expansion_stack.iter().map(|frame| &frame.call_span))
        .filter_map(|span| match span {
            ProvenanceSpan::File(span) => Some(span),
            ProvenanceSpan::Generated(_) => None,
        })
}
