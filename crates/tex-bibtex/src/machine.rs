//! Runs the functions of a style.

use std::rc::Rc;

use crate::Limits;
use crate::chars;
use crate::database::Names;
use crate::entries::Entry;
use crate::heap::{Heap, Text};
use crate::names;
use crate::output::Output;
use crate::program::{Builtin, ENTRY_MAX, GLOBAL_MAX, Kind, Op, Program, SORT_KEY};
use crate::report::{Place, Report, Severity, Stop};
use crate::strings::{self, Case};

/// Nested calls. Only `call.type$` can make a function call itself.
const MAX_FRAMES: usize = 10_000;

#[derive(Clone)]
enum Value {
    Integer(i32),
    String(Text),
    Function(usize),
    /// A field that the entry does not have.
    Missing(usize),
    /// Taken from the empty stack.
    None,
}

enum Frame {
    Code(Rc<[Op]>, usize),
    /// `while$`
    Loop {
        test: usize,
        body: usize,
        /// The result of the test is on the stack.
        tested: bool,
    },
}

/// The state that stays between the commands of a style.
pub struct Machine<'a> {
    pub heap: Heap,
    pub preamble: Vec<u8>,
    limits: Limits,
    pub steps: u64,
    /// See [`strings::change_case`].
    after_colon: bool,
    /// See [`names::format_name`].
    separators: Vec<u8>,
    /// The list that `format.name$` worked on, and where it was.
    last_list: Option<(Text, names::Search)>,
    output: Output<'a>,
    entries: Vec<Entry>,
    /// The entries in the order of `SORT`.
    order: Vec<usize>,
    integers: Vec<i32>,
    strings: Vec<Text>,
}

impl<'a> Machine<'a> {
    pub fn new(limits: Limits, bbl: &'a mut Vec<u8>) -> Self {
        let mut integers = vec![0; GLOBAL_MAX + 1];
        integers[ENTRY_MAX] = i32::try_from(MAX_ENTRY_STRING).unwrap_or(i32::MAX);
        integers[GLOBAL_MAX] = i32::try_from(MAX_GLOBAL_STRING).unwrap_or(i32::MAX);
        Self {
            heap: Heap::default(),
            preamble: Vec::new(),
            limits,
            steps: 0,
            after_colon: false,
            separators: Vec::new(),
            last_list: None,
            output: Output::new(bbl, limits.output),
            entries: Vec::new(),
            order: Vec::new(),
            integers,
            strings: Vec::new(),
        }
    }

    pub fn set_entries(&mut self, entries: Vec<Entry>) {
        self.order = (0..entries.len()).collect();
        self.entries = entries;
    }

    pub fn sort(&mut self) -> Result<(), Stop> {
        self.steps += self.entries.len() as u64;
        // Entries with the same key get their order in the list, not that of the last sort.
        let entries = &self.entries;
        self.order
            .sort_by_key(|&entry| (&entries[entry].strings[SORT_KEY][..], entry));
        match self.steps > self.limits.steps {
            true => Err(Stop::Steps(self.limits.steps)),
            false => Ok(()),
        }
    }

    /// Runs `function` once, or for each entry.
    pub fn command(
        &mut self,
        command: &[u8],
        function: usize,
        program: &Program,
        place: Place<'_>,
        report: &mut Report,
    ) -> Result<(), Stop> {
        self.integers.resize(program.global_integers, 0);
        let empty = self.heap.text(&b""[..]);
        self.strings.resize(program.global_strings, empty);
        let order = match command {
            b"iterate" => self.order.iter().map(|&entry| Some(entry)).collect(),
            b"reverse" => self.order.iter().rev().map(|&entry| Some(entry)).collect(),
            _ => vec![None],
        };
        for entry in order {
            let mut run = Run {
                machine: self,
                program,
                place,
                report,
                entry,
                stack: Vec::new(),
                frames: Vec::new(),
                too_large: false,
            };
            run.add_steps(1);
            run.call(function);
            run.finish()?;
        }
        Ok(())
    }
}

/// The capacity of variables in TeX Live.
const MAX_ENTRY_STRING: usize = 500;
const MAX_GLOBAL_STRING: usize = 200_000;

/// One call of a function by a command.
struct Run<'r, 'a> {
    machine: &'r mut Machine<'a>,
    program: &'r Program,
    place: Place<'r>,
    report: &'r mut Report,
    entry: Option<usize>,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    /// There was no memory for a text.
    too_large: bool,
}

impl Run<'_, '_> {
    fn finish(&mut self) -> Result<(), Stop> {
        while !self.frames.is_empty() {
            self.step();
            self.check_limits()?;
        }
        if !self.stack.is_empty() {
            let text = format!("ptr={}, stack=", self.stack.len());
            self.report.line(text.as_bytes());
            self.print_stack();
            self.error(b"---the literal stack isn't empty");
        }
        self.check_limits()
    }

    fn step(&mut self) {
        self.machine.steps += 1;
        match self.frames.last_mut() {
            Some(Frame::Code(ops, at)) => {
                let op = ops.get(*at).cloned();
                *at += 1;
                match op {
                    Some(Op::Integer(value)) => self.stack.push(Value::Integer(value)),
                    Some(Op::String(text)) => self.stack.push(Value::String(text)),
                    Some(Op::Quote(function)) => self.stack.push(Value::Function(function)),
                    Some(Op::Call(function)) => self.call(function),
                    None => {
                        self.frames.pop();
                    }
                }
            }
            Some(Frame::Loop { test, body, tested }) => {
                let (test, body) = (*test, *body);
                *tested = !*tested;
                if *tested {
                    self.call(test);
                    return;
                }
                let result = self.pop();
                match self.integer(&result) {
                    Some(1..) => self.call(body),
                    _ => {
                        self.frames.pop();
                    }
                }
            }
            None => {}
        }
    }

    fn check_limits(&self) -> Result<(), Stop> {
        let limits = &self.machine.limits;
        if self.machine.steps > limits.steps {
            return Err(Stop::Steps(limits.steps));
        }
        if self.frames.len() > MAX_FRAMES {
            return Err(Stop::Calls(MAX_FRAMES));
        }
        if self.too_large || !self.has_memory(0) {
            return Err(Stop::Memory(limits.memory));
        }
        if self.machine.output.is_full() {
            return Err(Stop::Output(limits.output));
        }
        self.report.check_size()
    }

    fn has_memory(&self, more: usize) -> bool {
        let stack = self.stack.len() * size_of::<Value>();
        let used = (self.machine.heap.live() + stack).saturating_add(more);
        used <= self.machine.limits.memory
    }

    /// Looking at all characters of a text takes time.
    fn charge(&mut self, length: usize) {
        self.add_steps(length as u64 / 8);
    }

    fn charge_copy(&mut self, length: usize) {
        self.add_steps(length as u64 / 32);
    }

    fn add_steps(&mut self, count: u64) {
        self.machine.steps = self.machine.steps.saturating_add(count);
    }

    /// Adds the entry and the place to a message.
    fn note(&mut self, severity: Severity, text: &[u8]) {
        if self.report.check_size().is_err() {
            return;
        }
        let mut text = text.to_vec();
        if let Some(entry) = self.entry {
            text.extend_from_slice(b" for entry ");
            text.extend_from_slice(&self.machine.entries[entry].key);
        }
        self.report.execution(severity, &text, self.place);
    }

    fn error(&mut self, text: &[u8]) {
        self.note(Severity::Error, text);
    }

    fn warn_unbalanced(&mut self, text: &[u8], count: usize) {
        for _ in 0..count {
            if self.report.check_size().is_err() {
                return;
            }
            let report = &mut |severity, text: &[&[u8]]| self.note(severity, &text.concat());
            names::report_unbalanced(text, report);
        }
    }

    /// The current entry. An error if the command has none.
    fn entry(&mut self) -> Option<&mut Entry> {
        if self.entry.is_none() {
            self.error(b"You can't mess with entries here");
        }
        self.entry.map(|entry| &mut self.machine.entries[entry])
    }

    fn push_text(&mut self, text: impl Into<Vec<u8>>) {
        let text = self.machine.heap.text(text);
        self.charge_copy(text.len());
        self.stack.push(Value::String(text));
    }

    fn push_text_or_empty(&mut self, text: Option<Text>) {
        let text = text.unwrap_or_else(|| self.machine.heap.text(&b""[..]));
        self.stack.push(Value::String(text));
    }

    fn push_integer(&mut self, value: impl TryInto<i32>) {
        let value = value.try_into().unwrap_or(i32::MAX);
        self.stack.push(Value::Integer(value));
    }

    fn pop(&mut self) -> Value {
        if let Some(value) = self.stack.pop() {
            return value;
        }
        self.error(b"You can't pop an empty literal stack");
        Value::None
    }

    /// The topmost value comes first.
    fn pop_many<const N: usize>(&mut self) -> [Value; N] {
        std::array::from_fn(|_| self.pop())
    }

    fn name(&self, function: usize) -> &[u8] {
        &self.program.functions[function].name
    }

    /// A value as messages about wrong types show it.
    fn describe(&self, value: &Value) -> Vec<u8> {
        let (start, name, end) = match value {
            Value::Integer(value) => {
                return format!("{value} is an integer literal").into_bytes();
            }
            Value::String(text) => ("\"", &text[..], "\" is a string literal"),
            Value::Function(index) => ("`", self.name(*index), "' is a function literal"),
            Value::Missing(index) => ("`", self.name(*index), "' is a missing field"),
            Value::None => return b"Empty literal".to_vec(),
        };
        [start.as_bytes(), name, end.as_bytes()].concat()
    }

    /// Reports that a value has the wrong type.
    fn mismatch(&mut self, value: &Value, wanted: &str) {
        if matches!(value, Value::None) {
            // The empty stack has been reported.
            return;
        }
        let mut text = self.describe(value);
        text.extend_from_slice(format!(", not {wanted},").as_bytes());
        self.error(&text);
    }

    fn integer(&mut self, value: &Value) -> Option<i32> {
        if let Value::Integer(value) = value {
            return Some(*value);
        }
        self.mismatch(value, "an integer");
        None
    }

    fn text(&mut self, value: &Value) -> Option<Text> {
        if let Value::String(text) = value {
            return Some(text.clone());
        }
        self.mismatch(value, "a string");
        None
    }

    fn function(&mut self, value: &Value) -> Option<usize> {
        if let Value::Function(function) = value {
            return Some(*function);
        }
        self.mismatch(value, "a function");
        None
    }

    fn pop_integer(&mut self) -> Option<i32> {
        let value = self.pop();
        self.integer(&value)
    }

    fn pop_text(&mut self) -> Option<Text> {
        let value = self.pop();
        let text = self.text(&value)?;
        self.charge(text.len());
        Some(text)
    }

    fn call(&mut self, function: usize) {
        let value = match &self.program.functions[function].kind {
            Kind::Defined(ops) => {
                let ops = ops.clone().unwrap_or_else(|| self.program.first_body());
                self.frames.push(Frame::Code(ops, 0));
                return;
            }
            Kind::Builtin(builtin) => return self.builtin(*builtin),
            &Kind::Field(index) => self.entry().map(|entry| match &entry.fields[index] {
                Some(text) => Value::String(text.clone()),
                None => Value::Missing(function),
            }),
            &Kind::EntryInteger(index) => self
                .entry()
                .map(|entry| Value::Integer(entry.integers[index])),
            &Kind::EntryString(index) => self
                .entry()
                .map(|entry| Value::String(entry.strings[index].clone())),
            &Kind::GlobalInteger(index) => Some(Value::Integer(self.machine.integers[index])),
            &Kind::GlobalString(index) => Some(Value::String(self.machine.strings[index].clone())),
        };
        self.stack.extend(value);
    }

    fn builtin(&mut self, builtin: Builtin) {
        match builtin {
            Builtin::Equal => self.equal(),
            Builtin::Greater => self.arithmetic(|a, b| i32::from(a > b)),
            Builtin::Less => self.arithmetic(|a, b| i32::from(a < b)),
            Builtin::Plus => self.arithmetic(i32::wrapping_add),
            Builtin::Minus => self.arithmetic(i32::wrapping_sub),
            Builtin::Join => self.join(),
            Builtin::Assign => {
                self.assign();
            }
            Builtin::AddPeriod => {
                let text = self.add_period();
                self.push_text_or_empty(text);
            }
            Builtin::CallType => self.call_type(),
            Builtin::ChangeCase => {
                let text = self.change_case();
                self.push_text(text.unwrap_or_default());
            }
            Builtin::ChrToInt => {
                let code = self.code_of_character();
                self.push_integer(code.unwrap_or(0));
            }
            Builtin::Cite => {
                let key = self.entry().map(|entry| entry.key.clone());
                self.stack.extend(key.map(Value::String));
            }
            Builtin::Duplicate => {
                let value = self.pop();
                self.stack.extend([value.clone(), value]);
            }
            Builtin::Empty => self.is_empty(),
            Builtin::FormatName => {
                let text = self.format_name();
                self.push_text(text.unwrap_or_default());
            }
            Builtin::If => {
                self.if_else();
            }
            Builtin::IntToChr => {
                let text = self.character_of_code();
                self.push_text(text.unwrap_or_default());
            }
            Builtin::IntToStr => {
                let value = self.pop_integer();
                let text = value.map_or(String::new(), |value| value.to_string());
                self.push_text(text.into_bytes());
            }
            Builtin::Missing => self.is_missing(),
            Builtin::Newline => self.machine.output.new_line(),
            Builtin::NumNames => self.measure(names::count_names),
            Builtin::Pop => {
                self.pop();
            }
            Builtin::Preamble => self.push_text(self.machine.preamble.clone()),
            Builtin::Purify => self.change_text(strings::purify),
            Builtin::Quote => self.push_text(&b"\""[..]),
            Builtin::Skip => {}
            Builtin::Stack => self.print_stack(),
            Builtin::Substring => {
                let text = self.substring();
                self.push_text_or_empty(text);
            }
            Builtin::Swap => {
                let values: [Value; 2] = self.pop_many();
                self.stack.extend(values);
            }
            Builtin::TextLength => match self.pop_text() {
                Some(text) => self.push_integer(strings::text_length(&text)),
                // BibTeX leaves a string here.
                None => self.push_text(&b""[..]),
            },
            Builtin::TextPrefix => {
                let text = self.text_prefix();
                self.push_text(text.unwrap_or_default());
            }
            Builtin::Top => {
                let value = self.pop();
                self.print_value(&value);
            }
            Builtin::Type => self.push_type(),
            Builtin::Warning => {
                if let Some(text) = self.pop_text() {
                    self.report.warning(&text, Place::None);
                }
            }
            Builtin::While => {
                self.while_loop();
            }
            Builtin::Width => self.measure(strings::width),
            Builtin::Write => {
                if let Some(text) = self.pop_text() {
                    self.machine.output.write(&text);
                    self.charge(self.machine.output.pending());
                }
            }
        }
    }

    fn arithmetic(&mut self, compute: fn(i32, i32) -> i32) {
        let [right, left] = self.pop_many();
        let result = match self.integer(&right) {
            Some(right) => self.integer(&left).map(|left| compute(left, right)),
            None => None,
        };
        self.push_integer(result.unwrap_or(0));
    }

    fn equal(&mut self) {
        let [right, left] = self.pop_many();
        let equal = match (&left, &right) {
            (Value::Integer(left), Value::Integer(right)) => left == right,
            (Value::String(left), Value::String(right)) => {
                self.charge_copy(left.len().min(right.len()));
                left[..] == right[..]
            }
            _ if std::mem::discriminant(&left) == std::mem::discriminant(&right) => {
                self.mismatch(&right, "an integer or a string");
                false
            }
            // The empty stack has been reported.
            (Value::None, _) | (_, Value::None) => false,
            _ => {
                let mut text = self.describe(&right);
                text.extend_from_slice(b", ");
                text.extend_from_slice(&self.describe(&left));
                text.extend_from_slice(b"\n---they aren't the same literal types");
                self.error(&text);
                false
            }
        };
        self.push_integer(i32::from(equal));
    }

    fn join(&mut self) {
        let [right, left] = self.pop_many();
        let text = match (self.text(&right), left) {
            (None, _) => None,
            (Some(right), Value::String(left)) if left.is_empty() => Some(right),
            (Some(right), Value::String(left)) if right.is_empty() => Some(left),
            (Some(right), Value::String(left)) => {
                self.too_large = !self.has_memory(left.len() + right.len());
                let copied = if left.is_shared() { left.len() } else { 0 };
                self.charge_copy(copied + right.len());
                (!self.too_large).then(|| left.joined(&right))
            }
            (Some(_), left) => {
                self.mismatch(&left, "a string");
                None
            }
        };
        self.push_text_or_empty(text);
    }

    fn assign(&mut self) -> Option<()> {
        let [variable, value] = self.pop_many();
        let variable = self.function(&variable)?;
        match self.program.functions[variable].kind {
            Kind::EntryInteger(index) => {
                self.entry()?;
                let value = self.integer(&value)?;
                self.entry()?.integers[index] = value;
            }
            Kind::EntryString(index) => {
                self.entry()?;
                let text = self.text(&value)?;
                let mut text = self.shortened(text, MAX_ENTRY_STRING, "entry");
                // For these variables, BibTeX uses the byte as the end of the text.
                if let Some(end) = text.iter().position(|&byte| byte == 0x7f) {
                    text = self.machine.heap.text(&text[..end]);
                }
                self.entry()?.strings[index] = text;
            }
            Kind::GlobalInteger(index) => {
                self.machine.integers[index] = self.integer(&value)?;
            }
            Kind::GlobalString(index) => {
                let text = self.text(&value)?;
                self.machine.strings[index] = match text.is_from_file() {
                    true => text,
                    false => self.shortened(text, MAX_GLOBAL_STRING, "global"),
                };
            }
            ref kind => {
                let kind = kind.describe();
                let text = format!("You can't assign to type {kind}, a nonvariable function class");
                self.error(text.as_bytes());
            }
        }
        Some(())
    }

    /// Cuts a text to the size that a variable has in BibTeX.
    fn shortened(&mut self, text: Text, size: usize, kind: &str) -> Text {
        if text.len() <= size {
            return text;
        }
        let warning = format!("you've exceeded {size}, the {kind}-string-size,");
        self.note(Severity::Warning, warning.as_bytes());
        self.report.line(b"*Please notify the bibstyle designer*");
        self.machine.heap.text(&text[..size])
    }

    fn change_text(&mut self, change: fn(&[u8]) -> Vec<u8>) {
        let text = self.pop_text();
        self.push_text(text.map_or(Vec::new(), |text| change(&text)));
    }

    fn add_period(&mut self) -> Option<Text> {
        let text = self.pop_text()?;
        match strings::needs_period(&text) {
            true => Some(self.machine.heap.text([&text[..], b"."].concat())),
            false => Some(text),
        }
    }

    /// `measure` also returns how often the braces do not match.
    fn measure(&mut self, measure: fn(&[u8]) -> (i32, usize)) {
        let Some(text) = self.pop_text() else {
            return self.push_integer(0);
        };
        let (value, problems) = measure(&text);
        self.warn_unbalanced(&text, problems);
        self.push_integer(value);
    }

    fn call_type(&mut self) {
        let default = self.program.kind(b"default.type");
        let function = self.entry().and_then(|entry| entry.kind.or(default));
        if let Some(function) = function {
            self.call(function);
        }
    }

    fn push_type(&mut self) {
        if let Some(entry) = self.entry() {
            let kind = entry.kind;
            self.push_text(kind.map_or(&b""[..], |kind| &self.program.functions[kind].name));
        }
    }

    fn change_case(&mut self) -> Option<Vec<u8>> {
        let [case, text] = self.pop_many();
        let case = self.text(&case)?;
        let text = self.text(&text)?;
        self.charge(text.len());
        let kind = match &case[..] {
            b"t" | b"T" => Case::Title,
            b"l" | b"L" => Case::Lower,
            b"u" | b"U" => Case::Upper,
            _ => {
                self.error(&[&case[..], b" is an illegal case-conversion string"].concat());
                return Some(text.to_vec());
            }
        };
        self.warn_unbalanced(&text, strings::unbalanced(&text));
        Some(strings::change_case(
            &text,
            kind,
            &mut self.machine.after_colon,
        ))
    }

    fn code_of_character(&mut self) -> Option<u8> {
        let text = self.pop_text()?;
        if let [byte] = text[..] {
            return Some(byte);
        }
        self.error(&[b"\"", &text[..], b"\" isn't a single character"].concat());
        None
    }

    fn character_of_code(&mut self) -> Option<Vec<u8>> {
        let code = self.pop_integer()?;
        if let 0..=127 = code {
            return u8::try_from(code).ok().map(|byte| vec![byte]);
        }
        self.error(format!("{code} isn't valid ASCII").as_bytes());
        None
    }

    fn is_empty(&mut self) {
        let value = self.pop();
        let empty = match &value {
            Value::String(text) => {
                self.charge(text.len());
                chars::trim_end(text).is_empty()
            }
            Value::Missing(_) => true,
            _ => {
                self.mismatch(&value, "a string or missing field");
                false
            }
        };
        self.push_integer(i32::from(empty));
    }

    fn is_missing(&mut self) {
        let value = self.pop();
        if self.entry().is_none() {
            return;
        }
        if !matches!(value, Value::String(_) | Value::Missing(_)) {
            self.mismatch(&value, "a string or missing field");
        }
        self.push_integer(i32::from(matches!(value, Value::Missing(_))));
    }

    fn format_name(&mut self) -> Option<Vec<u8>> {
        let [format, number, list] = self.pop_many();
        let format = self.text(&format)?;
        let number = self.integer(&number)?;
        let list = self.text(&list)?;
        let names = self.find_name(&list, number);
        // Each part of the format can have the whole name.
        let size = (names.name_length() + 1).saturating_mul(format.len() + 1);
        self.charge(size);
        self.too_large = !self.has_memory(size);
        if self.check_limits().is_err() {
            return None;
        }
        let mut separators = std::mem::take(&mut self.machine.separators);
        let report = &mut |severity, text: &[&[u8]]| self.note(severity, &text.concat());
        let text = names::format_name(&list, number, &names, &format, &mut separators, report);
        self.machine.separators = separators;
        Some(text)
    }

    fn find_name(&mut self, list: &Text, number: i32) -> names::Search {
        let last = self.machine.last_list.take();
        let last = last.filter(|(last, _)| last.is_same(list));
        let mut names = last.map_or_else(names::Search::default, |(_, names)| names);
        let length = names.go_to(number, list);
        self.charge(length);
        self.machine.last_list = Some((list.clone(), names.clone()));
        names
    }

    fn substring(&mut self) -> Option<Text> {
        let [length, start, text] = self.pop_many();
        let length = self.integer(&length)?;
        let start = self.integer(&start)?;
        let text = self.text(&text)?;
        let part = strings::substring(&text, start, length);
        if part.len() == text.len() {
            return Some(text);
        }
        self.charge_copy(part.len());
        Some(self.machine.heap.text(part))
    }

    fn text_prefix(&mut self) -> Option<Vec<u8>> {
        let [count, text] = self.pop_many();
        let count = self.integer(&count)?;
        let text = self.text(&text)?;
        self.charge(text.len());
        Some(strings::text_prefix(&text, count))
    }

    fn if_else(&mut self) -> Option<()> {
        let [no, yes, test] = self.pop_many();
        let no = self.function(&no)?;
        let yes = self.function(&yes)?;
        let test = self.integer(&test)?;
        self.call(if test > 0 { yes } else { no });
        Some(())
    }

    fn while_loop(&mut self) -> Option<()> {
        let [body, test] = self.pop_many();
        let body = self.function(&body)?;
        let test = self.function(&test)?;
        self.frames.push(Frame::Loop {
            test,
            body,
            tested: false,
        });
        Some(())
    }

    fn print_value(&mut self, value: &Value) {
        let text = match value {
            Value::Integer(value) => value.to_string().into_bytes(),
            Value::String(text) => text.to_vec(),
            Value::Function(index) | Value::Missing(index) => self.name(*index).to_vec(),
            Value::None => b"Empty literal".to_vec(),
        };
        self.charge(text.len());
        self.report.line(&text);
    }

    /// Prints the stack and empties it.
    fn print_stack(&mut self) {
        while let Some(value) = self.stack.pop() {
            self.print_value(&value);
            if self.report.check_size().is_err() {
                return;
            }
        }
    }
}
