//! Translates the bodies of functions in a style.

use crate::chars;
use crate::heap::{Heap, Text};
use crate::program::{Kind, Op, Program};
use crate::report::Report;
use crate::source::Source;

/// Goes to the next word, over comments and line ends. False at the end of the file; the
/// last line stays then, but without its comment.
pub fn skip_white(source: &mut Source) -> bool {
    loop {
        source.skip_white();
        match source.peek() {
            Some(b'%') => source.line.truncate(source.at),
            Some(_) => return true,
            None => {}
        }
        if !source.next_line() {
            return false;
        }
    }
}

/// Continues after an error: at the next empty line.
pub fn skip_paragraph(source: &mut Source) {
    while !source.line.is_empty() {
        if !source.next_line() {
            source.line.clear();
            source.at = 0;
        }
    }
}

fn ends_word(byte: u8) -> bool {
    chars::is_white(byte) || matches!(byte, b'}' | b'%')
}

pub struct Compiler<'a> {
    pub program: &'a mut Program,
    pub source: &'a mut Source,
    pub report: &'a mut Report,
    pub heap: &'a Heap,
    pub function: usize,
}

impl Compiler<'_> {
    /// Reads from behind the `{` of a body to behind its `}`. `end_of_file` reports that
    /// there is none and goes to the next empty line.
    pub fn body(&mut self, end_of_file: fn(&mut Source, &mut Report)) {
        let mut outer = Vec::new();
        let mut function = self.function;
        let mut body = Vec::new();
        loop {
            if !skip_white(self.source) {
                // Every open block complains.
                for _ in 0..=outer.len() {
                    end_of_file(self.source, self.report);
                }
                return;
            }
            match self.source.peek() {
                Some(b'{') => {
                    self.source.at += 1;
                    let block = self.program.add_block();
                    body.push(Op::Quote(block));
                    outer.push((function, std::mem::take(&mut body)));
                    function = block;
                }
                Some(b'}') => {
                    self.source.at += 1;
                    self.program.set_body(function, std::mem::take(&mut body));
                    let Some(last) = outer.pop() else {
                        return;
                    };
                    (function, body) = last;
                }
                _ => body.extend(self.word()),
            }
        }
    }

    fn word(&mut self) -> Option<Op> {
        match self.source.peek()? {
            b'#' => {
                self.source.at += 1;
                let value = self.integer();
                self.after_literal(value.map(Op::Integer))
            }
            b'"' => {
                let value = self.string();
                self.after_literal(value.map(Op::String))
            }
            b'\'' => {
                self.source.at += 1;
                self.function_name().map(Op::Quote)
            }
            _ => self.function_name().map(Op::Call),
        }
    }

    fn error(&mut self, text: &[u8]) {
        self.report.error(text, self.source.place());
        self.source.take_until(ends_word);
    }

    fn after_literal(&mut self, literal: Option<Op>) -> Option<Op> {
        literal.as_ref()?;
        match self.source.peek() {
            Some(byte) if !ends_word(byte) => {
                self.error(&[b"\"", &[byte][..], b"\" can't follow a literal"].concat());
                None
            }
            _ => literal,
        }
    }

    fn integer(&mut self) -> Option<i32> {
        let negative = self.source.peek() == Some(b'-');
        self.source.at += usize::from(negative);
        let digits = self.source.take_until(|byte| !byte.is_ascii_digit());
        let digits = &self.source.line[digits];
        if digits.is_empty() {
            self.error(b"Illegal integer in integer literal");
            return None;
        }
        // Too large numbers wrap around, like all arithmetic.
        let value = digits.iter().fold(0i32, |value, digit| {
            value.wrapping_mul(10).wrapping_add(i32::from(digit - b'0'))
        });
        Some(if negative {
            value.wrapping_neg()
        } else {
            value
        })
    }

    fn string(&mut self) -> Option<Text> {
        self.source.at += 1;
        let text = self.source.take_until(|byte| byte == b'"');
        if self.source.peek().is_none() {
            self.error(b"No `\"' to end string literal");
            return None;
        }
        self.source.at += 1;
        Some(self.heap.text_from_file(&self.source.line[text]))
    }

    fn function_name(&mut self) -> Option<usize> {
        let name = self.source.take_until(ends_word);
        let name = self.source.lower(name);
        match self.program.find(&name) {
            Some(function) if function == self.function => {
                let text = [
                    b"Curse you, wizard, before you recurse me:\nfunction ",
                    &name[..],
                    b" is illegal in its own definition\n",
                ];
                self.error(&text.concat());
                None
            }
            None => {
                self.error(&[&name[..], b" is an unknown function"].concat());
                None
            }
            found => found,
        }
    }
}

/// True for functions that a command or `call.type$` can run.
pub fn is_executable(kind: &Kind) -> bool {
    matches!(kind, Kind::Builtin(_) | Kind::Defined(_))
}
