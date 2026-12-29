use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    mem,
};

use camino::Utf8PathBuf;
use tex_render_model::{
    EventBuildContext, EventProducer, EventSequence, ProvenanceSpan, RenderEvent,
    RenderEventEnvelope, SourceProvenance, SourceSpan, SourceSpanRole,
};
use tex_tokens::{CatCode, Token, TokenKind};

use crate::{
    Vm, VmExecutionAnchor,
    command::MathDelimiterCommand,
    input::QueueItem,
    math_source_event,
    semantic_reconciliation::SourceSpanIndex,
    semantic_text::{ScannerTextSlot, event_origin_for_executed_producer},
    snapshot::{
        VmEventExecutionAnchorSnapshot, VmExecutedMathCaptureSnapshot,
        VmSemanticMathInvocationSnapshot, VmSemanticMathSnapshot,
    },
};

#[derive(Debug)]
pub(super) struct ExecutedMathCapture {
    display: bool,
    command_delimited: bool,
    environment: Option<String>,
    raw_source: String,
    source_path: Utf8PathBuf,
    invocation_start_utf8: u32,
    content_start_utf8: u32,
    semantic_source: SourceProvenance,
    producer: EventProducer,
}

impl Vm<'_> {
    pub(super) fn semantic_math_snapshot(&self) -> VmSemanticMathSnapshot {
        let mut scanner_dollar_event_ids = self
            .scanner_dollar_math_event_ids
            .iter()
            .copied()
            .collect::<Vec<_>>();
        scanner_dollar_event_ids.sort_unstable();
        let mut scanner_command_event_ids = self
            .scanner_command_math_event_ids
            .iter()
            .copied()
            .collect::<Vec<_>>();
        scanner_command_event_ids.sort_unstable();
        let mut executed_invocations = self
            .executed_math_invocations
            .iter()
            .map(|(path, start_utf8)| VmSemanticMathInvocationSnapshot {
                path: path.clone(),
                start_utf8: *start_utf8,
            })
            .collect::<Vec<_>>();
        executed_invocations.sort();
        VmSemanticMathSnapshot {
            scanner_dollar_event_ids,
            scanner_command_event_ids,
            executed_invocations,
            executed_events: self.executed_math_events.clone(),
            executed_event_anchors: self
                .executed_math_events
                .iter()
                .filter_map(|event| {
                    self.executed_math_anchors
                        .get(&event.meta.sequence)
                        .map(|execution_anchor| VmEventExecutionAnchorSnapshot {
                            event_sequence: event.meta.sequence,
                            execution_anchor: execution_anchor.clone(),
                        })
                })
                .collect(),
            active_capture: self.executed_math_capture.as_ref().map(|capture| {
                VmExecutedMathCaptureSnapshot {
                    display: capture.display,
                    command_delimited: capture.command_delimited,
                    environment: capture.environment.clone(),
                    raw_source: capture.raw_source.clone(),
                    source_path: capture.source_path.clone(),
                    invocation_start_utf8: capture.invocation_start_utf8,
                    content_start_utf8: capture.content_start_utf8,
                    semantic_source: Some(capture.semantic_source.clone()),
                    producer: Some(capture.producer),
                }
            }),
        }
    }

    pub(super) fn restore_semantic_math_snapshot(&mut self, snapshot: &VmSemanticMathSnapshot) {
        self.scanner_dollar_math_event_ids =
            snapshot.scanner_dollar_event_ids.iter().copied().collect();
        self.scanner_command_math_event_ids =
            snapshot.scanner_command_event_ids.iter().copied().collect();
        self.executed_math_invocations = snapshot
            .executed_invocations
            .iter()
            .map(|invocation| (invocation.path.clone(), invocation.start_utf8))
            .collect();
        self.executed_math_events = snapshot.executed_events.clone();
        self.executed_math_anchors = snapshot
            .executed_event_anchors
            .iter()
            .map(|anchor| (anchor.event_sequence, anchor.execution_anchor.clone()))
            .collect();
        self.executed_math_capture =
            snapshot
                .active_capture
                .as_ref()
                .map(|capture| ExecutedMathCapture {
                    display: capture.display,
                    command_delimited: capture.command_delimited,
                    environment: capture.environment.clone(),
                    raw_source: capture.raw_source.clone(),
                    source_path: capture.source_path.clone(),
                    invocation_start_utf8: capture.invocation_start_utf8,
                    content_start_utf8: capture.content_start_utf8,
                    semantic_source: capture.semantic_source.clone().unwrap_or_else(|| {
                        SourceProvenance::file(
                            capture.source_path.clone(),
                            capture.invocation_start_utf8,
                            capture.content_start_utf8,
                        )
                    }),
                    producer: capture.producer.unwrap_or(EventProducer::Primitive),
                });
    }

    pub(super) fn execute_math_shift(
        &mut self,
        ch: char,
        start_utf8: u32,
        end_utf8: u32,
        queue: &mut VecDeque<QueueItem>,
    ) {
        if !self.render_event_capture || !self.execution_in_document {
            self.push_legacy_math_shift(ch);
            return;
        }

        if self.executed_math_capture.is_none() {
            let second_shift = self
                .peek_next_token(queue)
                .filter(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Character {
                            catcode: CatCode::MathShift,
                            ..
                        }
                    )
                })
                .and_then(|_| self.pop_next_token(queue));
            self.push_legacy_math_shift(ch);
            if let Some(second_shift) = &second_shift {
                self.push_legacy_math_shift(ch);
                self.begin_executed_math_capture(
                    true,
                    false,
                    None,
                    start_utf8,
                    second_shift.span.end,
                    second_shift.span.end,
                );
            } else {
                self.begin_executed_math_capture(
                    false, false, None, start_utf8, end_utf8, end_utf8,
                );
            }
            return;
        }

        if self
            .executed_math_capture
            .as_ref()
            .is_some_and(|capture| capture.command_delimited)
        {
            if let Some(capture) = &mut self.executed_math_capture {
                capture.raw_source.push(ch);
            }
            self.output.push(ch);
            self.legacy_output_last_char = Some(ch);
            return;
        }

        let display = self
            .executed_math_capture
            .as_ref()
            .is_some_and(|capture| capture.display);
        if display {
            let second_shift = self
                .peek_next_token(queue)
                .filter(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Character {
                            catcode: CatCode::MathShift,
                            ..
                        }
                    )
                })
                .and_then(|_| self.pop_next_token(queue));
            if second_shift.is_none() {
                if let Some(capture) = &mut self.executed_math_capture {
                    capture.raw_source.push(ch);
                }
                self.push_legacy_math_shift(ch);
                return;
            }
            let invocation_end_utf8 = second_shift
                .as_ref()
                .map_or(end_utf8, |token| token.span.end);
            self.push_legacy_math_shift(ch);
            self.push_legacy_math_shift(ch);
            self.finish_executed_math_capture(start_utf8, invocation_end_utf8);
        } else {
            self.push_legacy_math_shift(ch);
            self.finish_executed_math_capture(start_utf8, end_utf8);
        }
    }

    pub(super) fn execute_command_math_delimiter(
        &mut self,
        delimiter: MathDelimiterCommand,
        start_utf8: u32,
        end_utf8: u32,
    ) {
        if !self.render_event_capture || !self.execution_in_document {
            self.push_legacy_command_math_shift(delimiter.is_display());
            return;
        }

        if delimiter.is_open() {
            if self.executed_math_capture.is_some() {
                self.capture_executed_math_command(delimiter.source());
                return;
            }
            self.push_legacy_command_math_shift(delimiter.is_display());
            self.begin_executed_math_capture(
                delimiter.is_display(),
                true,
                None,
                start_utf8,
                end_utf8,
                end_utf8,
            );
            return;
        }

        let closes_active_capture = self.executed_math_capture.as_ref().is_some_and(|capture| {
            capture.command_delimited
                && capture.environment.is_none()
                && capture.display == delimiter.is_display()
        });
        if !closes_active_capture {
            self.capture_executed_math_command(delimiter.source());
            return;
        }

        self.push_legacy_command_math_shift(delimiter.is_display());
        self.finish_executed_math_capture(start_utf8, end_utf8);
    }

    pub(super) fn execute_ensuremath(
        &mut self,
        start_utf8: u32,
        end_utf8: u32,
        queue: &mut VecDeque<QueueItem>,
    ) {
        let Some(argument) = self.read_macro_argument(queue) else {
            return;
        };
        if self.legacy_math_output_active || self.executed_math_capture.is_some() {
            for token in argument.into_iter().rev() {
                self.push_token_front(queue, token);
            }
            return;
        }

        let invocation_end_utf8 = self.last_token_end_utf8.max(end_utf8);
        let content_start_utf8 = argument
            .first()
            .map_or(invocation_end_utf8.saturating_sub(1), |token| {
                token.span.start
            });
        let content_end_utf8 = argument
            .last()
            .map_or(content_start_utf8, |token| token.span.end);
        self.push_token_front(
            queue,
            Token::character(
                '$',
                CatCode::MathShift,
                content_end_utf8 as usize,
                invocation_end_utf8 as usize,
            ),
        );
        for token in argument.into_iter().rev() {
            self.push_token_front(queue, token);
        }
        self.push_token_front(
            queue,
            Token::character(
                '$',
                CatCode::MathShift,
                start_utf8 as usize,
                content_start_utf8 as usize,
            ),
        );
    }

    pub(super) fn execute_math_environment_boundary(
        &mut self,
        environment: &str,
        begin: bool,
        start_utf8: u32,
        end_utf8: u32,
        content_start_utf8: u32,
    ) {
        if !self.render_event_capture || !self.execution_in_document {
            return;
        }

        if begin {
            if is_display_math_environment(environment) && self.executed_math_capture.is_none() {
                self.begin_executed_math_capture(
                    true,
                    true,
                    Some(environment.to_string()),
                    start_utf8,
                    end_utf8,
                    content_start_utf8,
                );
                return;
            }
            self.capture_executed_math_environment_boundary(environment, true);
            return;
        }

        let closes_active_capture = self
            .executed_math_capture
            .as_ref()
            .and_then(|capture| capture.environment.as_deref())
            == Some(environment);
        if closes_active_capture {
            self.finish_executed_math_capture(start_utf8, end_utf8);
        } else {
            self.capture_executed_math_environment_boundary(environment, false);
        }
    }

    fn capture_executed_math_environment_boundary(&mut self, environment: &str, begin: bool) {
        let Some(capture) = &mut self.executed_math_capture else {
            return;
        };
        if begin {
            capture.raw_source.push_str(r"\begin{");
        } else {
            capture.raw_source.push_str(r"\end{");
        }
        capture.raw_source.push_str(environment);
        capture.raw_source.push('}');
    }

    fn push_legacy_command_math_shift(&mut self, display: bool) {
        self.push_legacy_math_shift('$');
        if display {
            self.push_legacy_math_shift('$');
        }
    }

    fn capture_executed_math_command(&mut self, command: &str) {
        let Some(capture) = &mut self.executed_math_capture else {
            return;
        };
        capture.raw_source.push('\\');
        capture.raw_source.push_str(command);
    }

    fn begin_executed_math_capture(
        &mut self,
        display: bool,
        command_delimited: bool,
        environment: Option<String>,
        invocation_start_utf8: u32,
        invocation_end_utf8: u32,
        content_start_utf8: u32,
    ) {
        self.mark_executed_inline_content();
        let source_path = self.current_execution_source_path();
        let (semantic_source, producer) =
            self.executed_semantic_source(invocation_start_utf8, invocation_end_utf8);
        let invocation_key = if producer == EventProducer::Macro {
            provenance_primary_key(&semantic_source)
        } else {
            Some((source_path.clone(), invocation_start_utf8))
        };
        if let Some(invocation_key) = invocation_key {
            self.executed_math_invocations.insert(invocation_key);
        }
        self.executed_math_capture = Some(ExecutedMathCapture {
            display,
            command_delimited,
            environment,
            raw_source: String::new(),
            source_path,
            invocation_start_utf8,
            content_start_utf8,
            semantic_source,
            producer,
        });
    }

    fn finish_executed_math_capture(
        &mut self,
        mut content_end_utf8: u32,
        mut invocation_end_utf8: u32,
    ) {
        let Some(capture) = self.executed_math_capture.take() else {
            return;
        };
        let (closing_start_utf8, closing_end_utf8) = (content_end_utf8, invocation_end_utf8);
        let closing_source_path = self.current_execution_source_path();
        // A macro such as `\ee` closes the formula where it is called, not where
        // its replacement text stands.
        let (closing_source, closing_producer) =
            self.executed_semantic_source(content_end_utf8, invocation_end_utf8);
        if capture.producer != EventProducer::Macro
            && closing_producer == EventProducer::Macro
            && let ProvenanceSpan::File(call) = &closing_source.primary
            && call.path == capture.source_path
        {
            content_end_utf8 = call.start_utf8;
            invocation_end_utf8 = call.end_utf8;
        }
        let argument_span = (capture.producer == EventProducer::Macro
            && closing_source_path == capture.source_path)
            .then(|| {
                let opening = self.span_in_macro_argument(
                    &capture.semantic_source,
                    capture.invocation_start_utf8,
                    capture.content_start_utf8,
                )?;
                let closing = self.span_in_macro_argument(
                    &closing_source,
                    closing_start_utf8,
                    closing_end_utf8,
                )?;
                (opening.end_utf8 <= closing.start_utf8 || opening == closing).then_some(
                    SourceSpan {
                        end_utf8: closing.end_utf8,
                        ..opening
                    },
                )
            })
            .flatten();
        let content_is_in_source = match capture.producer {
            // The delimiters themselves stand in the argument, not a macro for them.
            EventProducer::Macro => argument_span.as_ref().is_some_and(|span| {
                span.start_utf8 == capture.invocation_start_utf8
                    && span.end_utf8 == closing_end_utf8
            }),
            _ => closing_source_path == capture.source_path,
        };
        let raw_source = content_is_in_source
            .then(|| self.render_event_sources.get(&capture.source_path))
            .flatten()
            .and_then(|source| {
                source.get(capture.content_start_utf8 as usize..content_end_utf8 as usize)
            })
            .unwrap_or(&capture.raw_source);
        let event = if capture.display {
            RenderEvent::DisplayMath(math_source_event(raw_source))
        } else {
            RenderEvent::InlineMath(math_source_event(raw_source))
        };
        let event_id = self.render_events.allocate_event_sequence();
        let source_path = capture.source_path.clone();
        let invocation_span = if capture.producer == EventProducer::Macro {
            match (&capture.semantic_source.primary, &closing_source.primary) {
                (ProvenanceSpan::File(opening), ProvenanceSpan::File(closing))
                    if opening.path == closing.path && opening.end_utf8 < closing.end_utf8 =>
                {
                    ProvenanceSpan::File(SourceSpan {
                        end_utf8: closing.end_utf8,
                        ..opening.clone()
                    })
                }
                (opening, _) => opening.clone(),
            }
        } else {
            ProvenanceSpan::File(SourceSpan {
                path: source_path.clone(),
                start_utf8: capture.invocation_start_utf8,
                end_utf8: invocation_end_utf8,
            })
        };
        let mut source = if capture.producer == EventProducer::Macro {
            capture.semantic_source
        } else {
            SourceProvenance::file(
                capture.source_path,
                capture.content_start_utf8,
                content_end_utf8,
            )
        };
        source
            .related
            .retain(|related| related.role != SourceSpanRole::Invocation);
        source = source.with_related(SourceSpanRole::Invocation, invocation_span);
        if let Some(argument_span) = argument_span {
            source = source.with_related(
                SourceSpanRole::EmitSite,
                ProvenanceSpan::File(argument_span),
            );
        }
        let envelope = RenderEventEnvelope::try_from_origin(
            event,
            EventBuildContext::new(event_id, source),
            event_origin_for_executed_producer(capture.producer),
        )
        .expect("executed math uses an origin valid for ordinary events");
        self.executed_math_events.push(envelope);
        self.executed_math_anchors
            .insert(event_id, self.current_execution_anchor());
    }

    /// Finds the token of a macro expansion, or the innermost call that made it,
    /// in the arguments of the outermost call. A token of a replacement text has
    /// an offset in the definition, so the source must also show it there.
    fn span_in_macro_argument(
        &self,
        source: &SourceProvenance,
        start_utf8: u32,
        end_utf8: u32,
    ) -> Option<SourceSpan> {
        let (outermost, nested) = source.expansion_stack.split_first()?;
        let ProvenanceSpan::File(call) = &outermost.call_span else {
            return None;
        };
        if source.expansion_stack_truncated || self.current_execution_source_path() != call.path {
            return None;
        }
        let text = self.render_event_sources.get(&call.path)?;
        let argument = SourceSpan {
            path: call.path.clone(),
            start_utf8,
            end_utf8,
        };
        let is_in_call = |span: &SourceSpan| {
            span.path == call.path
                && call.start_utf8 < span.start_utf8
                && span.end_utf8 < call.end_utf8
        };
        let shows = |span: &SourceSpan, spelling: &str| {
            text.get(span.start_utf8 as usize..span.end_utf8 as usize)
                .is_some_and(|text| text.starts_with(spelling))
        };
        if is_in_call(&argument)
            && [
                "$",
                "\\(",
                "\\)",
                "\\[",
                "\\]",
                "\\begin",
                "\\end",
                "\\ensuremath",
                "}",
            ]
            .into_iter()
            .any(|spelling| shows(&argument, spelling))
        {
            return Some(argument);
        }
        nested.iter().rev().find_map(|frame| {
            let (ProvenanceSpan::File(span), Some(name)) = (&frame.call_span, &frame.command_name)
            else {
                return None;
            };
            (is_in_call(span) && shows(span, &format!("\\{name}"))).then(|| span.clone())
        })
    }

    pub(super) fn capture_executed_math_character(&mut self, ch: char) {
        if let Some(capture) = &mut self.executed_math_capture {
            capture.raw_source.push(ch);
        }
    }

    pub(super) fn capture_executed_math_control_sequence(&mut self, name: &str) {
        let Some(capture) = &mut self.executed_math_capture else {
            return;
        };
        capture.raw_source.push('\\');
        capture.raw_source.push_str(name);
        if name.chars().all(|ch| ch.is_ascii_alphabetic()) {
            capture.raw_source.push(' ');
        }
    }

    pub(super) fn executed_math_event_mark(&self) -> usize {
        self.executed_math_events.len()
    }

    pub(super) fn rollback_executed_math_events(&mut self, mark: usize) {
        self.executed_math_events.truncate(mark);
        let mut retained_invocations = self
            .executed_math_events
            .iter()
            .filter_map(math_invocation_key)
            .collect::<HashSet<_>>();
        if let Some(capture) = &self.executed_math_capture {
            let invocation_key = if capture.producer == EventProducer::Macro {
                provenance_primary_key(&capture.semantic_source)
            } else {
                Some((capture.source_path.clone(), capture.invocation_start_utf8))
            };
            retained_invocations.extend(invocation_key);
        }
        self.executed_math_invocations = retained_invocations;
    }

    pub(super) fn take_executed_math_events_since(
        &mut self,
        mark: usize,
    ) -> Vec<RenderEventEnvelope> {
        let events = self.executed_math_events.split_off(mark);
        let mut retained_invocations = self
            .executed_math_events
            .iter()
            .filter_map(math_invocation_key)
            .collect::<HashSet<_>>();
        if let Some(capture) = &self.executed_math_capture {
            let invocation_key = if capture.producer == EventProducer::Macro {
                provenance_primary_key(&capture.semantic_source)
            } else {
                Some((capture.source_path.clone(), capture.invocation_start_utf8))
            };
            retained_invocations.extend(invocation_key);
        }
        self.executed_math_invocations = retained_invocations;
        events
    }

    /// Pairs executed math with the scanner's math events. Executed math that
    /// the scanner did not see stays in `executed_math_events` for the text
    /// stage, which puts it at its invocation.
    pub(super) fn reconcile_executed_math_events(&mut self) {
        let mut scanner_math_ids = mem::take(&mut self.scanner_dollar_math_event_ids);
        scanner_math_ids.extend(mem::take(&mut self.scanner_command_math_event_ids));
        let executed_invocations = mem::take(&mut self.executed_math_invocations);
        let executed = mem::take(&mut self.executed_math_events);
        if scanner_math_ids.is_empty() {
            self.executed_math_events = executed;
            return;
        }

        // Most matches consume the first event. A deque avoids shifting
        // all later envelopes while retaining first-match and tail order.
        let mut executed = VecDeque::from(executed);
        let mut reconciled = Vec::with_capacity(self.render_events.len() + executed.len());
        for scanner_event in self.render_events.drain(..) {
            if !scanner_math_ids.contains(&scanner_event.meta.sequence) {
                reconciled.push(scanner_event);
                continue;
            }
            let scanner_math = match &scanner_event.event {
                RenderEvent::InlineMath(math) | RenderEvent::DisplayMath(math) => math,
                _ => {
                    reconciled.push(scanner_event);
                    continue;
                }
            };
            let matching_event = executed.iter().position(|candidate| {
                matches!(
                    &candidate.event,
                    RenderEvent::InlineMath(math) | RenderEvent::DisplayMath(math)
                        if math.raw_source == scanner_math.raw_source
                ) && candidate.meta.source.primary == scanner_event.meta.source.primary
            });
            let Some(index) = matching_event else {
                let scanner_invocation = math_invocation_key(&scanner_event);
                if scanner_invocation
                    .as_ref()
                    .is_some_and(|key| executed_invocations.contains(key))
                {
                    if let Some(index) = executed
                        .iter()
                        .position(|candidate| math_invocation_key(candidate) == scanner_invocation)
                    {
                        executed.remove(index);
                    }
                    reconciled.push(scanner_event);
                }
                continue;
            };
            let mut executed_event = executed.remove(index).expect("matched math event");
            executed_event.meta.sequence = scanner_event.meta.sequence;
            executed_event.meta.source =
                reconcile_math_source(executed_event.meta.source, scanner_event.meta.source);
            reconciled.push(executed_event);
        }
        self.executed_math_events = executed.into();
        self.render_events.replace_events(reconciled);
    }

    /// Merges the math that the scanner did not see into the executed text in
    /// execution order. Math that a table, a heading or another event already
    /// contains is dropped.
    pub(super) fn merge_unscanned_math(
        &mut self,
        executed: &mut Vec<RenderEventEnvelope>,
        executed_event_anchors: &mut HashMap<EventSequence, VmExecutionAnchor>,
    ) {
        let mut math = mem::take(&mut self.executed_math_events);
        let mut math_anchors = mem::take(&mut self.executed_math_anchors);
        if math.is_empty() {
            return;
        }
        // An executed event drops the math of its text when it ends. Its range is
        // the whole macro call, which can hold more math.
        let containers = span_index(&self.render_events, |event| match &event.event {
            RenderEvent::RawFallback(_) | RenderEvent::SetDocumentMetadata(_) => true,
            RenderEvent::Table(_)
            | RenderEvent::Heading(_)
            | RenderEvent::Caption(_)
            | RenderEvent::BibliographyItem(_)
            | RenderEvent::InlineLink(_) => event.meta.producer != EventProducer::Macro,
            _ => false,
        });
        let is_contained = |span: &SourceSpan| {
            containers.any_containing(&span.path, span.start_utf8, span.end_utf8, |_| true)
        };
        math.retain(|event| {
            math_invocation_span(event).is_some_and(|span| !is_contained(span))
                && !math_argument_span(event).is_some_and(is_contained)
        });
        executed_event_anchors.extend(math.iter().filter_map(|event| {
            math_anchors
                .remove(&event.meta.sequence)
                .map(|anchor| (event.meta.sequence, anchor))
        }));
        let mut merged = Vec::with_capacity(executed.len() + math.len());
        let mut math = math.into_iter().peekable();
        for event in executed.drain(..) {
            while let Some(earlier) = math.next_if(|math| math.meta.sequence < event.meta.sequence)
            {
                merged.push(earlier);
            }
            merged.push(event);
        }
        merged.extend(math);
        *executed = merged;
    }

    /// Finds the scanner text that repeats unscanned math as plain text or as
    /// TeX source.
    ///
    /// A macro call that also holds citations or blocks keeps its scanner text,
    /// because the executed text does not hold those events. When the scanner
    /// expanded the call, this text already shows the inline math, and that math
    /// is removed from `executed`. Otherwise the math goes to the place in the
    /// arguments where the document spells it.
    pub(super) fn replace_scanner_text_of_unscanned_math(
        &self,
        slots: &[ScannerTextSlot],
        executed: &mut Vec<RenderEventEnvelope>,
        executed_event_anchors: &HashMap<EventSequence, VmExecutionAnchor>,
    ) -> UnscannedMathPlacement {
        let mut placement = UnscannedMathPlacement::default();
        if !executed.iter().any(|event| is_math(&event.event)) {
            return placement;
        }
        let slot_index = SourceSpanIndex::new(
            slots
                .iter()
                .enumerate()
                .map(|(index, slot)| (slot.path.as_path(), slot.start_utf8, slot.end_utf8, index)),
        );
        let positions = self
            .render_events
            .iter()
            .enumerate()
            .map(|(index, event)| (event.meta.sequence, index))
            .collect::<HashMap<_, _>>();
        let blocks = span_index(&self.render_events, |event| {
            !matches!(
                &event.event,
                RenderEvent::Text(_)
                    | RenderEvent::Space(_)
                    | RenderEvent::LineBreak(_)
                    | RenderEvent::ParagraphBreak(_)
                    | RenderEvent::LabelDefinition(_)
                    | RenderEvent::Diagnostic(_)
                    | RenderEvent::DocumentClass(_)
                    | RenderEvent::SetDocumentLayout(_)
            )
        });
        let breaks = span_index(&self.render_events, |event| {
            matches!(
                &event.event,
                RenderEvent::LineBreak(_) | RenderEvent::ParagraphBreak(_)
            )
        });
        let mut placed_arguments = HashSet::new();
        let mut overlapping = Vec::new();
        executed.retain_mut(|event| {
            if !is_math(&event.event) {
                return true;
            }
            let Some(span) = math_invocation_span(event) else {
                return false;
            };
            overlapping.clear();
            slot_index.collect_overlapping(
                &span.path,
                span.start_utf8,
                span.end_utf8,
                &mut overlapping,
            );
            let anchor = executed_event_anchors.get(&event.meta.sequence);
            overlapping.retain(|index| Some(&slots[*index].execution_anchor) == anchor);
            let is_one_call = event.meta.producer == EventProducer::Macro
                && matches!(&event.meta.source.primary, ProvenanceSpan::File(call) if call == span);
            let argument = math_argument_span(event);
            if is_one_call && (!overlapping.is_empty() || argument.is_some()) {
                let holds_placeholder = overlapping.iter().any(|index| {
                    slots[*index].event_ids.iter().any(|event_id| {
                        positions.get(event_id).is_some_and(|position| {
                            matches!(
                                &self.render_events[*position].event,
                                RenderEvent::Text(text) if text.text.contains("[?]")
                            )
                        })
                    })
                });
                let mut contained = Vec::new();
                blocks.collect_overlapping(
                    &span.path,
                    span.start_utf8,
                    span.end_utf8,
                    &mut contained,
                );
                let is_expanded = overlapping.iter().any(|index| {
                    slots[*index].start_utf8 <= span.start_utf8
                        && span.end_utf8 <= slots[*index].end_utf8
                });
                if !is_expanded {
                    // The scanner reads these where the argument holds them, but
                    // the mini kernel executes them as spaces.
                    breaks.collect_overlapping(
                        &span.path,
                        span.start_utf8,
                        span.end_utf8,
                        &mut contained,
                    );
                }
                if holds_placeholder || !contained.is_empty() {
                    if is_expanded && matches!(event.event, RenderEvent::InlineMath(_)) {
                        return false;
                    }
                    if let Some(argument) = argument.cloned() {
                        // The scanner text shows an argument once, also when the
                        // macro uses it twice. A nested macro can print several
                        // formulas at one place.
                        let raw_source = match &event.event {
                            RenderEvent::InlineMath(math) | RenderEvent::DisplayMath(math) => {
                                math.raw_source.clone()
                            }
                            _ => String::new(),
                        };
                        if !placed_arguments.insert((
                            argument.path.clone(),
                            argument.start_utf8,
                            raw_source,
                            anchor,
                        )) {
                            return false;
                        }
                        placement
                            .replaced_slots
                            .extend(overlapping.iter().copied().filter(|index| {
                                argument.start_utf8 <= slots[*index].start_utf8
                                    && slots[*index].end_utf8 <= argument.end_utf8
                            }));
                        event.meta.source.primary = ProvenanceSpan::File(argument);
                    }
                    placement.kept_math.insert(event.meta.sequence);
                    return true;
                }
            }
            placement.replaced_slots.extend(overlapping.iter().copied());
            true
        });
        placement
    }
}

/// Where the text stage puts the math that the scanner did not see.
#[derive(Debug, Default)]
pub(super) struct UnscannedMathPlacement {
    /// Scanner text that the executed events replace.
    pub(super) replaced_slots: BTreeSet<usize>,
    /// Math that stands next to the scanner text of its macro call.
    pub(super) kept_math: HashSet<EventSequence>,
}

pub(super) fn is_math(event: &RenderEvent) -> bool {
    matches!(
        event,
        RenderEvent::InlineMath(_) | RenderEvent::DisplayMath(_)
    )
}

fn span_index(
    events: &[RenderEventEnvelope],
    is_member: impl Fn(&RenderEventEnvelope) -> bool,
) -> SourceSpanIndex {
    SourceSpanIndex::new(events.iter().enumerate().filter_map(|(index, event)| {
        match &event.meta.source.primary {
            ProvenanceSpan::File(span) if is_member(event) => {
                Some((span.path.as_path(), span.start_utf8, span.end_utf8, index))
            }
            _ => None,
        }
    }))
}

pub(super) fn is_display_math_environment(environment: &str) -> bool {
    matches!(
        environment,
        "equation"
            | "equation*"
            | "displaymath"
            | "align"
            | "align*"
            | "flalign"
            | "flalign*"
            | "alignat"
            | "alignat*"
            | "gather"
            | "gather*"
            | "multline"
            | "multline*"
            | "eqnarray"
            | "eqnarray*"
    )
}

pub(super) fn starts_with_display_math_environment(source: &str) -> bool {
    let Some(source) = source.strip_prefix(r"\begin{") else {
        return false;
    };
    let Some(environment_end) = source.find('}') else {
        return false;
    };
    is_display_math_environment(&source[..environment_end])
}

fn provenance_primary_key(source: &SourceProvenance) -> Option<(Utf8PathBuf, u32)> {
    match &source.primary {
        ProvenanceSpan::File(span) => Some((span.path.clone(), span.start_utf8)),
        ProvenanceSpan::Generated(_) => None,
    }
}

fn math_invocation_key(event: &RenderEventEnvelope) -> Option<(Utf8PathBuf, u32)> {
    math_invocation_span(event).map(|span| (span.path.clone(), span.start_utf8))
}

fn math_invocation_span(event: &RenderEventEnvelope) -> Option<&SourceSpan> {
    event.meta.source.related.iter().find_map(|related| {
        if related.role != SourceSpanRole::Invocation {
            return None;
        }
        match &related.span {
            ProvenanceSpan::File(span) => Some(span),
            ProvenanceSpan::Generated(_) => None,
        }
    })
}

/// The part of a macro argument that spells the math.
fn math_argument_span(event: &RenderEventEnvelope) -> Option<&SourceSpan> {
    let call = math_invocation_span(event)?;
    event
        .meta
        .source
        .related
        .iter()
        .find_map(|related| match (related.role, &related.span) {
            (SourceSpanRole::EmitSite, ProvenanceSpan::File(span))
                if span.path == call.path
                    && call.start_utf8 <= span.start_utf8
                    && span.end_utf8 <= call.end_utf8 =>
            {
                Some(span)
            }
            _ => None,
        })
}

fn reconcile_math_source(
    mut executed: SourceProvenance,
    scanner: SourceProvenance,
) -> SourceProvenance {
    if executed.expansion_stack.is_empty() {
        return scanner;
    }
    for frame in &mut executed.expansion_stack {
        if frame.definition_span.is_none()
            && let Some(scanner_frame) = scanner
                .expansion_stack
                .iter()
                .find(|scanner_frame| scanner_frame.command_name == frame.command_name)
        {
            frame.definition_span = scanner_frame.definition_span.clone();
        }
    }
    for related in scanner.related {
        if !executed.related.contains(&related) {
            executed.related.push(related);
        }
    }
    executed
}

impl MathDelimiterCommand {
    fn is_open(self) -> bool {
        matches!(self, Self::InlineOpen | Self::DisplayOpen)
    }

    fn is_display(self) -> bool {
        matches!(self, Self::DisplayOpen | Self::DisplayClose)
    }

    fn source(self) -> &'static str {
        match self {
            Self::InlineOpen => "(",
            Self::InlineClose => ")",
            Self::DisplayOpen => "[",
            Self::DisplayClose => "]",
        }
    }
}
