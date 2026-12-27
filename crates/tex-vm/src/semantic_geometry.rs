use std::collections::VecDeque;

use tex_render_model::{DocumentLayoutIntent, RenderEvent};

use crate::{Vm, input::QueueItem};

// Layout events use thousandths of a PDF point. Convert each complete
// dimension once, without relying on the host's floating point CSS units.
fn absolute_margin(text: &str) -> Option<u32> {
    let text = text.trim();
    let end = text.find(|ch: char| !ch.is_ascii_digit() && !matches!(ch, '.' | '+'))?;
    let number = text[..end].parse::<f64>().ok()?;
    let factor = match text[end..].trim().to_ascii_lowercase().as_str() {
        "pt" => 72.0 / 72.27,
        "bp" => 1.0,
        "sp" => 72.0 / (72.27 * 65_536.0),
        "pc" => 12.0 * 72.0 / 72.27,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        _ => return None,
    };
    let milli = (number * factor * 1000.0).round();
    (0.0..=f64::from(u32::MAX))
        .contains(&milli)
        .then_some(milli as u32)
}

fn paper(option: &str) -> Option<(u32, u32)> {
    match option.trim().to_ascii_lowercase().as_str() {
        "a4paper" => Some((595_276, 841_890)),
        "a5paper" => Some((419_528, 595_276)),
        "b5paper" => Some((515_906, 728_504)),
        "letterpaper" => Some((612_000, 792_000)),
        "legalpaper" => Some((612_000, 1_008_000)),
        "executivepaper" => Some((522_000, 756_000)),
        _ => None,
    }
}

impl Vm<'_> {
    pub(super) fn execute_page_margins(
        &mut self,
        queue: &mut VecDeque<QueueItem>,
        start: u32,
        end: u32,
    ) {
        // Consume the entire call before validation. A bad unit in one
        // argument must not turn the remaining dimensions into document text.
        let mut margins = [None; 4];
        for margin in &mut margins {
            let Some(tokens) = self.read_macro_argument(queue) else {
                return;
            };
            if self.render_event_capture {
                let expanded = self.fully_expand_tokens(tokens);
                *margin = absolute_margin(&self.tokens_to_text(expanded));
            }
        }
        let [Some(left), Some(right), Some(top), Some(bottom)] = margins else {
            return;
        };
        let options = self.loaded_package_options.iter().find_map(|(path, opts)| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("anysize.sty"))
                .then_some(opts)
        });
        let Some(options) = options else {
            return;
        };
        let (mut width, mut height) = options
            .iter()
            .rev()
            .chain(self.loaded_class_options.values().flatten().rev())
            .find_map(|option| paper(option))
            .unwrap_or((595_276, 841_890));
        if options
            .iter()
            .chain(self.loaded_class_options.values().flatten())
            .any(|option| option.trim().eq_ignore_ascii_case("landscape"))
        {
            std::mem::swap(&mut width, &mut height);
        }
        let Some(text_width) = width.checked_sub(left).and_then(|n| n.checked_sub(right)) else {
            return;
        };
        let Some(text_height) = height.checked_sub(top).and_then(|n| n.checked_sub(bottom)) else {
            return;
        };
        if text_width == 0 || text_height == 0 {
            return;
        }
        self.emit_executed_layout_event(
            RenderEvent::SetDocumentLayout(DocumentLayoutIntent {
                page_width_pt_milli: Some(width),
                page_height_pt_milli: Some(height),
                text_width_pt_milli: Some(text_width),
                text_height_pt_milli: Some(text_height),
                margin_left_pt_milli: Some(left),
                margin_top_pt_milli: Some(top),
                front_matter_top_pt_milli: Some(top),
                ..Default::default()
            }),
            start,
            self.last_token_end_utf8.max(end),
        );
    }
}

#[cfg(test)]
mod tests {
    use tex_render_model::{DocumentLayoutIntent, RenderEvent};
    use tex_tokens::ControlSequenceInterner;

    use crate::Vm;

    fn layouts(source: &str) -> Vec<DocumentLayoutIntent> {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        vm.run_plain(source)
            .render_events
            .into_iter()
            .filter_map(|e| match e.event {
                RenderEvent::SetDocumentLayout(layout) => Some(layout),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn anysize_expands_all_four_independent_physical_margins() {
        let result = layouts(
            r"\documentclass[12pt]{article}\usepackage{anysize}\def\outer{.9in}\marginsize{1.1in}{\outer}{.3in}{1.4in}\begin{document}Text\end{document}",
        );
        assert_eq!(result.len(), 1);
        let d = &result[0];
        assert_eq!(
            (d.page_width_pt_milli, d.page_height_pt_milli),
            (Some(595_276), Some(841_890))
        );
        assert_eq!(
            (d.margin_left_pt_milli, d.margin_top_pt_milli),
            (Some(79_200), Some(21_600))
        );
        assert_eq!(
            (d.text_width_pt_milli, d.text_height_pt_milli),
            (Some(451_276), Some(719_490))
        );
    }

    #[test]
    fn anysize_options_override_class_paper_and_survive_restoration() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        vm.run_plain(r"\documentclass[a4paper]{article}\PassOptionsToPackage{letterpaper,landscape}{anysize}\usepackage{anysize}");
        let snapshot = vm.snapshot();
        let mut restored = Vm::restore(&mut interner, &snapshot);
        let result = restored.run_plain_fragment(
            r"\marginsize{25.4mm}{2.54cm}{72.27pt}{72bp}\begin{document}Text\end{document}",
            true,
        );
        assert!(result.render_events.iter().any(|e| matches!(
            &e.event, RenderEvent::SetDocumentLayout(d)
            if d.text_width_pt_milli == Some(648_000) && d.text_height_pt_milli == Some(468_000)
        )));
    }

    #[test]
    fn invalid_or_inactive_margins_do_not_replace_layout() {
        for command in [
            r"\marginsize{1cm}{?}{1cm}{1cm}",
            r"\marginsize{1in}{9in}{1in}{1in}",
            r"\iffalse\marginsize{1in}{2in}{3in}{4in}\fi",
        ] {
            assert!(layouts(&format!(r"\documentclass{{article}}\usepackage{{anysize}}{command}\begin{{document}}Text\end{{document}}")).is_empty());
        }
    }

    #[test]
    fn class_projection_uses_executed_aliases_and_forwarded_options_only() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        let result = vm.run_plain(r"\let\choose\documentclass\PassOptionsToClass{letterpaper}{article}\choose[11pt]{article}\let\splitpage\twocolumn\def\onecolumn{}\begin{document}\splitpage[Extra]\onecolumn Body.\end{document}");
        let classes = result
            .render_events
            .iter()
            .filter_map(|e| match &e.event {
                RenderEvent::DocumentClass(c) => Some(c),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(classes.len(), 1);
        assert_eq!(classes[0].name, "article");
        assert_eq!(classes[0].options, ["11pt", "letterpaper", "twocolumn"]);
        assert!(result.output.contains("Extra"));
        assert!(!result.output.contains('['));
    }
}
