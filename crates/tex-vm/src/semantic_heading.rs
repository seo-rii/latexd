use std::{
    collections::{HashMap, HashSet, VecDeque},
    mem,
};

use tex_render_model::{
    EventBuildContext, EventOrigin, EventProducer, EventSequence, HeadingEvent, ProvenanceSpan,
    RenderEvent, RenderEventEnvelope, SourceProvenance, SourceSpan, SourceSpanRole,
};
use tex_tokens::{ControlSequenceId, Token};

use crate::{
    Vm,
    input::QueueItem,
    semantic_reconciliation::{call_invocation_primary_anchor, source_locations_overlap},
    semantic_text::event_origin_for_executed_producer,
    semantic_transaction::ExecutedSemanticEventMark,
    semantic_verbatim::restore_verbatim_text,
    snapshot::{VmActiveHeadingCaptureSnapshot, VmSemanticHeadingSnapshot},
};

#[derive(Debug, Default)]
pub(super) struct SemanticHeadingState {
    scanner_event_ids: HashSet<EventSequence>,
    executed_events: Vec<RenderEventEnvelope>,
    marker_actions: HashMap<ControlSequenceId, ExecutedHeadingCapture>,
    next_marker_id: u64,
}

#[derive(Debug)]
struct ExecutedHeadingCapture {
    marker_id: u64,
    level: u8,
    numbered: bool,
    source: SourceProvenance,
    producer: EventProducer,
    text_prefix: String,
    output_start: usize,
    lossy_prefix: bool,
    diagnostic_mark: usize,
    event_mark: ExecutedSemanticEventMark,
    heading_event_mark: usize,
}

impl Vm<'_> {
    pub(super) fn semantic_heading_snapshot(&self) -> VmSemanticHeadingSnapshot {
        let mut scanner_event_ids = self
            .semantic_heading
            .scanner_event_ids
            .iter()
            .copied()
            .collect::<Vec<_>>();
        scanner_event_ids.sort_unstable();
        let mut active_heading_actions = self
            .semantic_heading
            .marker_actions
            .iter()
            .map(|(name, capture)| {
                let mut visible_output_prefix = capture.text_prefix.clone();
                visible_output_prefix
                    .push_str(&self.output_without_footnotes(capture.output_start));
                VmActiveHeadingCaptureSnapshot {
                    control_sequence: self.interner.resolve(*name).unwrap_or("").to_string(),
                    marker_id: capture.marker_id,
                    level: capture.level,
                    numbered: capture.numbered,
                    source: capture.source.clone(),
                    producer: capture.producer,
                    visible_output_prefix,
                    lossy_before_restore: capture.lossy_prefix
                        || self.diagnostics.len() > capture.diagnostic_mark,
                    text_event_mark: capture
                        .event_mark
                        .text_event_mark()
                        .try_into()
                        .unwrap_or(u64::MAX),
                    inline_event_mark: capture.event_mark.inline_event_mark().snapshot(),
                    math_event_mark: capture
                        .event_mark
                        .math_event_mark()
                        .try_into()
                        .unwrap_or(u64::MAX),
                    heading_event_mark: capture.heading_event_mark.try_into().unwrap_or(u64::MAX),
                }
            })
            .collect::<Vec<_>>();
        active_heading_actions
            .sort_by(|left, right| left.control_sequence.cmp(&right.control_sequence));
        VmSemanticHeadingSnapshot {
            scanner_event_ids,
            executed_events: self.semantic_heading.executed_events.clone(),
            active_heading_actions,
            next_marker_id: self.semantic_heading.next_marker_id,
        }
    }

    pub(super) fn restore_semantic_heading_snapshot(
        &mut self,
        snapshot: &VmSemanticHeadingSnapshot,
    ) {
        self.semantic_heading.scanner_event_ids =
            snapshot.scanner_event_ids.iter().copied().collect();
        self.semantic_heading.executed_events = snapshot.executed_events.clone();
        self.semantic_heading.marker_actions.clear();
        for capture in &snapshot.active_heading_actions {
            let name = self.interner.intern(&capture.control_sequence);
            self.semantic_heading.marker_actions.insert(
                name,
                ExecutedHeadingCapture {
                    marker_id: capture.marker_id,
                    level: capture.level,
                    numbered: capture.numbered,
                    source: capture.source.clone(),
                    producer: capture.producer,
                    text_prefix: capture.visible_output_prefix.clone(),
                    output_start: self.output.len(),
                    lossy_prefix: capture.lossy_before_restore,
                    diagnostic_mark: self.diagnostics.len(),
                    event_mark: ExecutedSemanticEventMark::from_parts(
                        capture
                            .text_event_mark
                            .try_into()
                            .expect("validated text event mark"),
                        crate::semantic_inline::ExecutedInlineEventMark::restore(
                            &capture.inline_event_mark,
                        ),
                        capture
                            .math_event_mark
                            .try_into()
                            .expect("validated math event mark"),
                    ),
                    heading_event_mark: capture
                        .heading_event_mark
                        .try_into()
                        .expect("validated heading event mark"),
                },
            );
        }
        self.semantic_heading.next_marker_id = snapshot.next_marker_id;
    }

    pub(super) fn mark_scanner_heading_event(&mut self, event_id: EventSequence) {
        self.semantic_heading.scanner_event_ids.insert(event_id);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_executed_heading(
        &mut self,
        level: u8,
        numbered: bool,
        invocation_start_utf8: u32,
        invocation_end_utf8: u32,
        title_start_utf8: u32,
        title_end_utf8: u32,
        title_tokens: Vec<Token>,
        queue: &mut VecDeque<QueueItem>,
    ) {
        if !self.render_event_capture || !self.execution_in_document {
            for token in title_tokens.into_iter().rev() {
                self.push_token_front(queue, token);
            }
            return;
        }

        self.finish_executed_block_content();
        let (mut source, producer) =
            self.executed_semantic_source(title_start_utf8, title_end_utf8);
        let path = self.current_execution_source_path();
        if producer == EventProducer::Primitive {
            source = source
                .with_related(
                    SourceSpanRole::ArgumentContent,
                    ProvenanceSpan::File(SourceSpan {
                        path: path.clone(),
                        start_utf8: title_start_utf8,
                        end_utf8: title_end_utf8,
                    }),
                )
                .with_related(
                    SourceSpanRole::Invocation,
                    ProvenanceSpan::File(SourceSpan {
                        path,
                        start_utf8: invocation_start_utf8,
                        end_utf8: invocation_end_utf8,
                    }),
                );
        }

        let marker_id = self.semantic_heading.next_marker_id;
        self.semantic_heading.next_marker_id += 1;
        let marker_name = self
            .interner
            .intern(&format!("latexd@semantic@heading@end@{marker_id}"));
        let capture = ExecutedHeadingCapture {
            marker_id,
            level,
            numbered,
            source,
            producer,
            text_prefix: String::new(),
            output_start: self.output.len(),
            lossy_prefix: false,
            diagnostic_mark: self.diagnostics.len(),
            event_mark: self.mark_executed_semantic_events(),
            heading_event_mark: self.semantic_heading.executed_events.len(),
        };
        self.semantic_heading
            .marker_actions
            .insert(marker_name, capture);

        self.push_token_front(
            queue,
            Token::control_sequence(
                marker_name,
                invocation_start_utf8 as usize,
                invocation_end_utf8 as usize,
            ),
        );
        for token in title_tokens.into_iter().rev() {
            self.push_token_front(queue, token);
        }
    }

    pub(super) fn execute_semantic_heading_marker(&mut self, name: ControlSequenceId) -> bool {
        let Some(capture) = self.semantic_heading.marker_actions.remove(&name) else {
            return false;
        };
        self.flush_executed_text_capture();
        let mut raw_text = capture.text_prefix.clone();
        raw_text.push_str(&self.output_without_footnotes(capture.output_start));
        let raw_text = raw_text.replace("[?]", "\u{e000}");
        let text = crate::normalize_executed_text_with_inline_placeholders(&raw_text)
            .replace('\u{e000}', "[?]");
        let text = restore_verbatim_text(text);
        self.rollback_executed_semantic_events(capture.event_mark);
        self.semantic_heading
            .executed_events
            .truncate(capture.heading_event_mark);
        self.finish_executed_block_content();

        let event_id = self.render_events.allocate_event_sequence();
        let lossy = capture.lossy_prefix || self.diagnostics.len() > capture.diagnostic_mark;
        let origin = if lossy {
            EventOrigin::lossy()
        } else {
            event_origin_for_executed_producer(capture.producer)
        };
        let envelope = RenderEventEnvelope::try_from_origin(
            RenderEvent::Heading(HeadingEvent {
                level: capture.level,
                text,
                number: capture.numbered.then(String::new),
            }),
            EventBuildContext::new(event_id, capture.source),
            origin,
        )
        .expect("executed headings use an origin valid for ordinary events");
        self.semantic_heading.executed_events.push(envelope);
        true
    }

    pub(super) fn reconcile_executed_heading_events(&mut self) {
        let scanner_ids = mem::take(&mut self.semantic_heading.scanner_event_ids);
        let mut executed = mem::take(&mut self.semantic_heading.executed_events);
        if scanner_ids.is_empty() && executed.is_empty() {
            return;
        }

        let scanner_events = self.render_events.take_events();
        let mut reconciled = Vec::with_capacity(scanner_events.len() + executed.len());
        for scanner_event in scanner_events {
            if !scanner_ids.contains(&scanner_event.meta.sequence) {
                reconciled.push(scanner_event);
                continue;
            }
            let matching = executed
                .iter()
                .position(|candidate| {
                    candidate.meta.producer != EventProducer::Fallback
                        && heading_payloads_match(candidate, &scanner_event)
                        && source_locations_overlap(
                            &candidate.meta.source,
                            &scanner_event.meta.source,
                        )
                })
                .or_else(|| {
                    executed.iter().position(|candidate| {
                        candidate.meta.producer != EventProducer::Fallback
                            && heading_levels_match(candidate, &scanner_event)
                            && source_locations_overlap(
                                &candidate.meta.source,
                                &scanner_event.meta.source,
                            )
                    })
                });
            if let Some(index) = matching {
                let mut executed_event = executed.remove(index);
                let payloads_match = heading_payloads_match(&executed_event, &scanner_event);
                let executed_source = executed_event.meta.source;
                let mut source = if payloads_match {
                    scanner_event.meta.source
                } else {
                    executed_source.clone()
                };
                if source.expansion_stack.is_empty() {
                    source.expansion_stack = executed_source.expansion_stack;
                    source.expansion_stack_truncated = executed_source.expansion_stack_truncated;
                }
                executed_event.meta.source = source;
                reconciled.push(executed_event);
            } else if !self.semantic_source_is_suppressed(&scanner_event.meta.source) {
                reconciled.push(scanner_event);
            }
        }

        executed.retain(|event| !self.semantic_source_is_suppressed(&event.meta.source));
        executed.retain(|event| {
            event.meta.producer != EventProducer::Fallback
                || !reconciled.iter().any(|existing| {
                    heading_levels_match(event, existing)
                        && source_locations_overlap(&event.meta.source, &existing.meta.source)
                })
        });
        for heading in &executed {
            remove_scanned_heading_argument(&mut reconciled, heading);
        }
        insert_unmatched_heading_events(&mut reconciled, executed);
        renumber_heading_events(&mut reconciled);
        self.render_events.replace_events(reconciled);
    }
}

fn heading_payloads_match(left: &RenderEventEnvelope, right: &RenderEventEnvelope) -> bool {
    matches!(
        (&left.event, &right.event),
        (RenderEvent::Heading(left), RenderEvent::Heading(right))
            if left.level == right.level && left.text == right.text
    )
}

fn heading_levels_match(left: &RenderEventEnvelope, right: &RenderEventEnvelope) -> bool {
    matches!(
        (&left.event, &right.event),
        (RenderEvent::Heading(left), RenderEvent::Heading(right)) if left.level == right.level
    )
}

/// The scanner does not know a heading macro that was defined in an earlier run
/// (the preamble checkpoint), so it reports the macro's argument as plain text.
/// The executed heading already shows that text.
fn remove_scanned_heading_argument(
    events: &mut Vec<RenderEventEnvelope>,
    heading: &RenderEventEnvelope,
) {
    let RenderEvent::Heading(HeadingEvent { text: title, .. }) = &heading.event else {
        return;
    };
    let ProvenanceSpan::File(call) = &heading.meta.source.primary else {
        return;
    };
    if heading.meta.source.expansion_stack.is_empty() || title.is_empty() {
        return;
    }
    let scanned_text = |event: &RenderEventEnvelope| {
        let ProvenanceSpan::File(span) = &event.meta.source.primary else {
            return None;
        };
        if event.meta.producer != EventProducer::ScannerRecovery
            || !event.meta.source.expansion_stack.is_empty()
            || span.path != call.path
            || span.start_utf8 < call.start_utf8
            || span.end_utf8 > call.end_utf8
        {
            return None;
        }
        match &event.event {
            RenderEvent::Text(text) => Some(text.text.clone()),
            RenderEvent::Space(_) => Some(" ".to_string()),
            _ => None,
        }
    };
    for start in 0..events.len() {
        let mut argument = String::new();
        for end in start..events.len() {
            let Some(text) = scanned_text(&events[end]) else {
                break;
            };
            argument.push_str(&text);
            if argument.trim() == title.trim() {
                events.drain(start..=end);
                return;
            }
            if argument.len() > title.len() + 1 {
                break;
            }
        }
    }
}

fn insert_unmatched_heading_events(
    events: &mut Vec<RenderEventEnvelope>,
    executed: Vec<RenderEventEnvelope>,
) {
    for event in executed {
        let Some((path, start_utf8, end_utf8)) = call_invocation_primary_anchor(&event.meta.source)
        else {
            continue;
        };
        let insertion = events
            .iter()
            .position(|existing| {
                call_invocation_primary_anchor(&existing.meta.source).is_some_and(
                    |(existing_path, existing_start, existing_end)| {
                        existing_path == path
                            && (existing_start > start_utf8
                                || (existing_start == start_utf8
                                    && (existing_end > end_utf8
                                        || (existing_end == end_utf8
                                            && existing.meta.sequence > event.meta.sequence))))
                    },
                )
            })
            .unwrap_or(events.len());
        events.insert(insertion, event);
    }
}

fn renumber_heading_events(events: &mut [RenderEventEnvelope]) {
    let mut counters = [0u32; 6];
    for event in events {
        let RenderEvent::Heading(heading) = &mut event.event else {
            continue;
        };
        if heading.number.is_none() {
            continue;
        }
        let level = usize::from(heading.level).min(counters.len() - 1);
        counters[level] += 1;
        counters[level + 1..].fill(0);
        heading.number = Some(
            counters[..=level]
                .iter()
                .skip_while(|counter| **counter == 0)
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join("."),
        );
    }
}

#[cfg(test)]
mod tests {
    use tex_render_model::{ExpansionFrame, SemanticConfidence};
    use tex_tokens::ControlSequenceInterner;

    use super::*;

    #[test]
    fn unmatched_heading_insertion_uses_source_geometry_independent_of_legacy_producer() {
        let macro_order = reconciled_heading_text(EventProducer::Macro);
        let primitive_order = reconciled_heading_text(EventProducer::Primitive);

        assert_eq!(macro_order, vec!["legacy", "neighbor"]);
        assert_eq!(primitive_order, macro_order);
    }

    fn reconciled_heading_text(producer: EventProducer) -> Vec<String> {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.render_events.push(heading_envelope(
            1,
            "neighbor",
            SourceProvenance::file("main.tex", 30, 40),
            EventOrigin::primitive(),
        ));
        let legacy = legacy_heading_envelope(producer);
        vm.semantic_heading.executed_events.push(legacy.clone());

        vm.reconcile_executed_heading_events();

        assert!(vm.render_events.iter().any(|event| event == &legacy));

        vm.render_events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::Heading(heading) => Some(heading.text.clone()),
                _ => None,
            })
            .collect()
    }

    fn legacy_heading_envelope(producer: EventProducer) -> RenderEventEnvelope {
        let source = SourceProvenance::file("main.tex", 70, 80)
            .with_related(
                SourceSpanRole::Invocation,
                ProvenanceSpan::File(SourceSpan {
                    path: "main.tex".into(),
                    start_utf8: 50,
                    end_utf8: 60,
                }),
            )
            .with_expansion_frame(ExpansionFrame {
                call_span: ProvenanceSpan::File(SourceSpan {
                    path: "main.tex".into(),
                    start_utf8: 10,
                    end_utf8: 20,
                }),
                definition_span: None,
                command_name: Some("legacy-heading".to_string()),
            });
        let envelope = heading_envelope(2, "legacy", source, EventOrigin::macro_expansion());
        let mut encoded = serde_json::to_value(envelope).expect("serialize heading envelope");
        encoded["meta"]["producer"] =
            serde_json::to_value(producer).expect("serialize legacy producer");
        let envelope: RenderEventEnvelope =
            serde_json::from_value(encoded).expect("deserialize legacy heading envelope");

        assert_eq!(envelope.meta.producer, producer);
        assert_eq!(envelope.meta.confidence, SemanticConfidence::High);
        envelope
    }

    fn heading_envelope(
        sequence: EventSequence,
        text: &str,
        source: SourceProvenance,
        origin: EventOrigin,
    ) -> RenderEventEnvelope {
        RenderEventEnvelope::try_from_origin(
            RenderEvent::Heading(HeadingEvent {
                level: 1,
                text: text.to_string(),
                number: None,
            }),
            EventBuildContext::new(sequence, source),
            origin,
        )
        .expect("heading fixture must use a valid event origin")
    }
}
