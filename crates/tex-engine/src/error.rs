//! Error messages, the dialogue with the user, and fatal errors (part 6).

use crate::constants::*;
use crate::state::*;

const APOLOGY: [&str; 4] = [
    "Sorry, I already gave what help I could...",
    "Maybe you should try asking a human?",
    "An error might have occurred before I noticed any problems.",
    "``If all else fails, read the instructions.''",
];

fn in_one_line(message: &str) -> String {
    let words: Vec<&str> = message.split_whitespace().collect();
    words.join(" ")
}

impl ErrorRecord {
    /// Takes the texts from the transcript. A question to the user has none there.
    pub(crate) fn read(&mut self, log: &[u8]) {
        let ErrorPlace {
            start,
            message_end,
            end,
            ..
        } = self.place;
        if message_end == 0 {
            return;
        }
        let text = |range| String::from_utf8_lossy(log.get(range).unwrap_or_default());
        let message = text(start..message_end);
        self.message = in_one_line(message.strip_prefix('!').unwrap_or(&message));
        self.context = text(message_end + 1..end).trim().to_owned();
    }
}

impl Engine {
    /// 81
    pub fn jump_out<T>(&mut self) -> R<T> {
        Err(Halt::JumpOut)
    }

    /// 82
    pub fn error(&mut self) -> R {
        self.finish_error(None)
    }

    /// `error`, where `reason` stands in front of the help lines. The reason of a
    /// fatal error is not a constant, so it cannot go into `help_line`.
    fn finish_error(&mut self, reason: Option<&str>) -> R {
        if self.history < ERROR_MESSAGE_ISSUED {
            self.history = ERROR_MESSAGE_ISSUED;
        }
        let end = self.log_file.len();
        self.print_char(i32::from(b'.'));
        self.show_context();
        self.record_error(end);
        if self.interaction == ERROR_STOP_MODE {
            return self.get_users_advice();
        }
        self.error_count += 1;
        let limit = if self.config.unattended { 1000 } else { 100 };
        if self.error_count == limit {
            self.print_nl("(That makes ");
            self.print_int(limit);
            self.print_s(" errors; please try again.)");
            self.history = FATAL_ERROR_STOP;
            return self.jump_out();
        }
        // 90
        if self.interaction > BATCH_MODE {
            self.selector -= 1;
        }
        if self.use_err_help {
            self.print_ln();
            self.give_err_help();
        } else {
            if let Some(reason) = reason {
                self.print_nl(reason);
            }
            for line in std::mem::take(&mut self.help_line) {
                self.print_nl(line);
            }
        }
        self.print_ln();
        if self.interaction > BATCH_MODE {
            self.selector += 1;
        }
        self.print_ln();
        Ok(())
    }

    /// Remembers the message that ends at `end` in the transcript.
    fn record_error(&mut self, end: usize) {
        let place = ErrorPlace {
            start: self.message_start,
            message_end: end,
            end: self.log_file.len(),
            ..ErrorPlace::default()
        };
        self.add_error_record("", "", place);
        if let Some(error) = self.errors.last_mut() {
            error.read(&self.log_file);
        }
    }

    /// An empty line answers a question of the document. LaTeX asks for the name of
    /// another file after a message of its own that looks like one of TeX.
    pub(crate) fn record_question(&mut self) {
        let start = self.log_file.len().saturating_sub(2000);
        let text = String::from_utf8_lossy(&self.log_file[start..]).into_owned();
        let mut lines = text.lines().rev().filter(|line| !line.trim().is_empty());
        let question = lines.next().unwrap_or_default().trim();
        let message = lines.take(5).find_map(|line| line.strip_prefix("! "));
        match message {
            // The period is no part of the messages of TeX either.
            Some(message) => {
                let message = message.trim_end();
                let message = message.strip_suffix('.').unwrap_or(message);
                self.add_error_record(message, "", ErrorPlace::default());
            }
            None => {
                let message = format!("No answer to: {question}");
                self.add_error_record(&message, "", ErrorPlace::default());
            }
        }
        self.history = self.history.max(ERROR_MESSAGE_ISSUED);
        self.print_ln();
    }

    fn add_error_record(&mut self, message: &str, context: &str, place: ErrorPlace) {
        let file = self
            .input_file
            .get(self.in_open as usize)
            .and_then(|file| file.as_ref())
            .map(|file| file.path.clone());
        let line = self.current_line();
        self.errors.push(ErrorRecord {
            message: in_one_line(message),
            context: context.trim().to_owned(),
            file,
            line: line.number,
            place: ErrorPlace {
                file: line.file,
                ..place
            },
        });
    }

    /// 83
    fn get_users_advice(&mut self) -> R {
        loop {
            if self.interaction != ERROR_STOP_MODE {
                return Ok(());
            }
            self.clear_for_error_prompt();
            self.print_s("? ");
            self.term_input()?;
            if self.last == self.first {
                return Ok(());
            }
            let c = self.buffer[self.first as usize];
            // Every code from "a" upwards moves, not only the letters.
            let c = if c >= b'a' { c - (b'a' - b'A') } else { c };
            // 84
            match c {
                b'0'..=b'9' if self.deletions_allowed => {
                    self.delete_tokens(i32::from(c - b'0'))?;
                    continue;
                }
                b'E' if self.can_edit() => {
                    self.print_nl("You want to edit file ");
                    self.slow_print(self.base_file_name());
                    self.print_s(" at line ");
                    let line = self.current_line();
                    self.print_line(line);
                    self.interaction = SCROLL_MODE;
                    return self.jump_out();
                }
                b'H' => {
                    self.print_help();
                    continue;
                }
                b'I' => return self.introduce_new_material(),
                b'Q' | b'R' | b'S' => {
                    self.change_interaction_level(c);
                    return Ok(());
                }
                b'X' => {
                    self.interaction = SCROLL_MODE;
                    return self.jump_out();
                }
                _ => {}
            }
            // 85
            self.print_s("Type <return> to proceed, S to scroll future error messages,");
            self.print_nl("R to run without stopping, Q to run quietly,");
            self.print_nl("I to insert something, ");
            if self.can_edit() {
                self.print_s("E to edit your file,");
            }
            if self.deletions_allowed {
                self.print_nl("1 or ... or 9 to ignore the next 1 to 9 tokens of input,");
            }
            self.print_nl("H for help, X to quit.");
        }
    }

    /// `input_stack[base_ptr].name_field`. `show_context` stores `cur_input` on top
    /// of the stack of the book, our `input_stack` holds the enclosing levels only.
    fn base_file_name(&self) -> i32 {
        self.input_stack
            .get(self.base_ptr as usize)
            .unwrap_or(&self.cur_input)
            .name
    }

    fn can_edit(&self) -> bool {
        self.base_ptr > 0 && self.base_file_name() >= 256
    }

    /// 86
    fn change_interaction_level(&mut self, c: u8) {
        self.error_count = 0;
        self.interaction = BATCH_MODE + i32::from(c - b'Q');
        self.print_s("OK, entering ");
        match c {
            b'Q' => {
                self.print_esc("batchmode");
                self.selector -= 1;
            }
            b'R' => self.print_esc("nonstopmode"),
            _ => self.print_esc("scrollmode"),
        }
        self.print_s("...");
        self.print_ln();
    }

    /// 87
    fn introduce_new_material(&mut self) -> R {
        self.begin_file_reading()?;
        // The line comes from the terminal, not from a source file.
        if let Some(org) = self.line_org.get_mut(self.cur_input.index as usize) {
            *org = 0;
        }
        if self.last > self.first + 1 {
            self.cur_input.loc = self.first + 1;
            self.buffer[self.first as usize] = b' ';
        } else {
            self.print_s("insert>");
            self.term_input()?;
            self.cur_input.loc = self.first;
        }
        self.first = self.last;
        self.cur_input.limit = self.last - 1;
        Ok(())
    }

    /// 88: `c` is the first digit typed; a second one may follow it.
    fn delete_tokens(&mut self, c: i32) -> R {
        let (s1, s2, s3, s4) = (self.cur_tok, self.cur_cmd, self.cur_chr, self.align_state);
        let org = self.cur_org;
        self.align_state = 1_000_000;
        self.ok_to_interrupt = false;
        let mut c = c;
        if self.last > self.first + 1 {
            let digit = self.buffer[self.first as usize + 1];
            if digit.is_ascii_digit() {
                c = c * 10 + i32::from(digit - b'0');
            }
        }
        while c > 0 {
            self.get_token()?;
            c -= 1;
        }
        self.cur_tok = s1;
        self.cur_cmd = s2;
        self.cur_chr = s3;
        self.align_state = s4;
        self.cur_org = org;
        self.ok_to_interrupt = true;
        self.help(&[
            "I have just deleted some text, as you asked.",
            "You can now delete more, or insert, or whatever.",
        ]);
        self.show_context();
        Ok(())
    }

    /// 89
    fn print_help(&mut self) {
        if self.use_err_help {
            self.give_err_help();
            self.use_err_help = false;
        } else {
            if self.help_line.is_empty() {
                self.help(&[
                    "Sorry, I don't know how to help in this situation.",
                    "Maybe you should try asking a human?",
                ]);
            }
            for line in std::mem::take(&mut self.help_line) {
                self.print_s(line);
                self.print_ln();
            }
        }
        self.help(&APOLOGY);
    }

    /// The macro `succumb` of section 93, with the help line of `fatal_error`.
    pub(crate) fn succumb<T>(&mut self, reason: Option<&str>) -> R<T> {
        if self.interaction == ERROR_STOP_MODE {
            self.interaction = SCROLL_MODE;
        }
        if self.log_opened {
            self.finish_error(reason)?;
        }
        self.history = FATAL_ERROR_STOP;
        self.jump_out()
    }

    /// 93
    pub fn fatal_error<T>(&mut self, s: &str) -> R<T> {
        self.normalize_selector()?;
        self.print_err("Emergency stop");
        self.help(&[]);
        self.succumb(Some(s))
    }

    /// 94
    pub fn overflow<T>(&mut self, s: &str, n: i32) -> R<T> {
        self.normalize_selector()?;
        self.print_err("TeX capacity exceeded, sorry [");
        self.print_s(s);
        self.print_char(i32::from(b'='));
        self.print_int(n);
        self.print_char(i32::from(b']'));
        self.help(&[
            "If you really absolutely need more capacity,",
            "you can ask a wizard to enlarge me.",
        ]);
        self.succumb(None)
    }

    /// 95
    pub fn confusion<T>(&mut self, s: &str) -> R<T> {
        self.normalize_selector()?;
        if self.history < ERROR_MESSAGE_ISSUED {
            self.print_err("This can't happen (");
            self.print_s(s);
            self.print_char(i32::from(b')'));
            self.help(&["I'm broken. Please show this to someone who can fix can fix"]);
        } else {
            self.print_err("I can't go on meeting you like this");
            self.help(&[
                "One of your faux pas seems to have wounded me deeply...",
                "in fact, I'm barely conscious. Please fix it and try again.",
            ]);
        }
        self.succumb(None)
    }

    /// 91
    pub fn int_error(&mut self, n: i32) -> R {
        self.print_s(" (");
        self.print_int(n);
        self.print_char(i32::from(b')'));
        self.error()
    }

    /// 92
    pub fn normalize_selector(&mut self) -> R {
        self.selector = if self.log_opened {
            TERM_AND_LOG
        } else {
            TERM_ONLY
        };
        if self.job_name == 0 {
            self.open_log_file()?;
        }
        if self.interaction == BATCH_MODE {
            self.selector -= 1;
        }
        Ok(())
    }

    /// 98
    pub fn pause_for_instructions(&mut self) -> R {
        if self.ok_to_interrupt {
            self.interaction = ERROR_STOP_MODE;
            if self.selector == LOG_ONLY || self.selector == NO_PRINT {
                self.selector += 1;
            }
            self.print_err("Interruption");
            self.help(&[
                "You rang?",
                "Try to insert an instruction for me (e.g., `I\\showlists'),",
                "unless you just want to quit by typing `X'.",
            ]);
            self.deletions_allowed = false;
            self.error()?;
            self.deletions_allowed = true;
        }
        Ok(())
    }

    /// 79: `help1` to `help6`. The first element is the first line shown.
    pub fn help(&mut self, lines: &[&'static str]) {
        self.help_line.clear();
        self.help_line.extend_from_slice(lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::EMPTY_STRING;

    /// An engine that prints to the terminal and has a job name, but no log.
    fn engine() -> Box<Engine> {
        let mut e = Engine::blank(Config::default(), None);
        e.get_strings_started();
        e.set_int_par(NEW_LINE_CHAR_CODE, -1);
        e.set_int_par(ESCAPE_CHAR_CODE, i32::from(b'\\'));
        e.job_name = EMPTY_STRING;
        e.interaction = ERROR_STOP_MODE;
        e.selector = TERM_ONLY;
        e
    }

    #[test]
    fn fatal_errors_stop_the_job() {
        let mut e = engine();
        assert_eq!(e.overflow::<()>("buffer size", 500), Err(Halt::JumpOut));
        assert_eq!(
            e.term_out,
            b"! TeX capacity exceeded, sorry [buffer size=500]"
        );
        assert_eq!((e.history, e.interaction), (FATAL_ERROR_STOP, SCROLL_MODE));

        let mut e = engine();
        assert!(e.confusion::<i32>("vpack").is_err());
        assert_eq!(e.term_out, b"! This can't happen (vpack)");
        assert!(e.confusion::<i32>("vpack").is_err());
        assert!(
            e.term_out
                .ends_with(b"\n! I can't go on meeting you like this")
        );

        let mut e = engine();
        e.interaction = BATCH_MODE;
        assert!(e.fatal_error::<()>("*** (job aborted)").is_err());
        assert_eq!((e.term_out.len(), e.selector), (0, NO_PRINT));
    }

    #[test]
    fn help_is_shown_once() {
        let mut e = engine();
        e.help(&["first", "second"]);
        e.print_help();
        assert_eq!(e.term_out, b"first\nsecond\n");
        assert_eq!(e.help_line, APOLOGY);
        e.help(&[]);
        e.term_out.clear();
        e.print_help();
        assert!(e.term_out.starts_with(b"Sorry, I don't know how"));

        e.term_out.clear();
        e.error_count = 5;
        e.change_interaction_level(b'Q');
        assert_eq!(e.term_out, b"OK, entering \\batchmode");
        assert_eq!(
            (e.interaction, e.selector, e.error_count),
            (BATCH_MODE, NO_PRINT, 0)
        );
    }
}
