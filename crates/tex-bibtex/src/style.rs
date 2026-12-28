//! Reads a style (`.bst` file) and carries out its commands.

use std::collections::HashMap;

use crate::Options;
use crate::auxfile::Citations;
use crate::chars;
use crate::compile::{self, Compiler, skip_paragraph, skip_white};
use crate::database;
use crate::entries::Collector;
use crate::heap::Text;
use crate::machine::Machine;
use crate::program::{Kind, Program};
use crate::report::{Report, Stop};
use crate::source::Source;

pub struct Runner<'a> {
    source: Source,
    program: Program,
    machine: Machine<'a>,
    /// Strings of `MACRO`, later also those of `@string`.
    macros: HashMap<Vec<u8>, Text>,
    citations: Citations,
    options: &'a Options,
    report: &'a mut Report,
    entry_seen: bool,
    read_seen: bool,
}

/// An error in the current command.
enum Wrong {
    EndOfFile,
    /// The message, and whether its place goes on a line of its own.
    Text(Vec<u8>, bool),
    Stop(Stop),
}

impl From<Stop> for Wrong {
    fn from(stop: Stop) -> Self {
        Wrong::Stop(stop)
    }
}

fn wrong<T>(text: impl AsRef<[u8]>) -> Result<T, Wrong> {
    Err(Wrong::Text(text.as_ref().to_vec(), false))
}

impl<'a> Runner<'a> {
    pub fn new(
        mut citations: Citations,
        options: &'a Options,
        report: &'a mut Report,
        bbl: &'a mut Vec<u8>,
    ) -> Option<Self> {
        let style = citations.style.take()?;
        Some(Self {
            source: Source::new(style.name, style.data),
            program: Program::new(),
            machine: Machine::new(options.limits, bbl),
            macros: HashMap::new(),
            citations,
            options,
            report,
            entry_seen: false,
            read_seen: false,
        })
    }

    /// Runs all commands. `steps` gets the number of operations.
    pub fn run(mut self, steps: &mut u64) -> Result<(), Stop> {
        let result = self.commands();
        *steps = self.machine.steps;
        result
    }

    fn commands(&mut self) -> Result<(), Stop> {
        while skip_white(&mut self.source) {
            let name = self.source.take_until(|byte| !chars::is_letter(byte));
            let name = self.source.lower(name);
            match self.command(&name) {
                Ok(()) => continue,
                Err(Wrong::EndOfFile) => report_end(&name, &mut self.source, self.report),
                Err(Wrong::Text(mut text, own_line)) => {
                    if own_line {
                        text.push(b'\n');
                    }
                    report_error(&text, &mut self.source, self.report);
                }
                Err(Wrong::Stop(stop)) => return Err(stop),
            }
            self.report.check_size()?;
        }
        Ok(())
    }

    fn command(&mut self, name: &[u8]) -> Result<(), Wrong> {
        match name {
            b"entry" => self.entry(),
            b"execute" | b"iterate" | b"reverse" => self.execute(name),
            b"function" => self.function(),
            b"integers" => self.names(name, |program| {
                let index = program.global_integers;
                program.global_integers += 1;
                Kind::GlobalInteger(index)
            }),
            b"strings" => self.names(name, |program| {
                let index = program.global_strings;
                program.global_strings += 1;
                Kind::GlobalString(index)
            }),
            b"macro" => self.macro_command(),
            b"read" => self.read(),
            b"sort" => {
                self.must_be_read(name)?;
                self.machine.sort().map_err(Wrong::Stop)
            }
            b"" => match self.source.peek() {
                Some(byte) => {
                    let text = [b"\"", &[byte][..], b"\" can't start a style-file command"];
                    wrong(text.concat())
                }
                None => Ok(()),
            },
            _ => wrong([name, b" is an illegal style-file command"].concat()),
        }
    }

    fn expect(&mut self, byte: u8, command: &[u8]) -> Result<(), Wrong> {
        self.skip_white()?;
        if self.source.peek() != Some(byte) {
            let text = [b"\"", &[byte][..], b"\" is missing in command: ", command];
            return wrong(text.concat());
        }
        self.source.at += 1;
        Ok(())
    }

    fn skip_white(&mut self) -> Result<(), Wrong> {
        match skip_white(&mut self.source) {
            true => Ok(()),
            false => Err(Wrong::EndOfFile),
        }
    }

    /// Reads the name of a function.
    fn name(&mut self, command: &[u8]) -> Result<Vec<u8>, Wrong> {
        self.skip_white()?;
        let name = self.source.take_name();
        let (byte, problem) = match self.source.peek() {
            Some(byte) if name.is_empty() => (byte, "begins"),
            Some(byte) if !chars::is_white(byte) && !matches!(byte, b'}' | b'%') => {
                (byte, "immediately follows")
            }
            _ => return Ok(self.source.lower(name)),
        };
        let text = format!("\" {problem} identifier, command: ");
        wrong([b"\"", &[byte][..], text.as_bytes(), command].concat())
    }

    fn new_name(&mut self, command: &[u8]) -> Result<Vec<u8>, Wrong> {
        let name = self.name(command)?;
        if let Some(index) = self.program.find(&name) {
            let kind = self.program.functions[index].kind.describe();
            let text = format!(" is already a type \"{kind}\" function name");
            return Err(Wrong::Text([&name, text.as_bytes()].concat(), true));
        }
        Ok(name)
    }

    /// Reads `{name name ...}`.
    fn names(&mut self, command: &[u8], add: fn(&mut Program) -> Kind) -> Result<(), Wrong> {
        self.expect(b'{', command)?;
        loop {
            self.skip_white()?;
            if self.source.peek() == Some(b'}') {
                self.source.at += 1;
                return Ok(());
            }
            let name = self.new_name(command)?;
            let kind = add(&mut self.program);
            self.program.define(&name, kind);
        }
    }

    fn entry(&mut self) -> Result<(), Wrong> {
        if std::mem::replace(&mut self.entry_seen, true) {
            return wrong("Illegal, another entry command");
        }
        let before = self.program.fields;
        self.names(b"entry", |program| {
            let index = program.fields;
            program.fields += 1;
            Kind::Field(index)
        })?;
        self.skip_white()?;
        if self.program.fields == before {
            let text = b"I didn't find any fields";
            self.report.warning(text, self.source.place());
        }
        self.names(b"entry", |program| {
            let index = program.entry_integers;
            program.entry_integers += 1;
            Kind::EntryInteger(index)
        })?;
        self.names(b"entry", |program| {
            let index = program.entry_strings;
            program.entry_strings += 1;
            Kind::EntryString(index)
        })
    }

    fn must_be_read(&self, command: &[u8]) -> Result<(), Wrong> {
        if self.read_seen {
            return Ok(());
        }
        wrong([b"Illegal, ", command, b" command before read command"].concat())
    }

    fn execute(&mut self, command: &[u8]) -> Result<(), Wrong> {
        self.must_be_read(command)?;
        self.expect(b'{', command)?;
        let name = self.name(command)?;
        let Some(function) = self.program.find(&name) else {
            return wrong([&name[..], b" is an unknown function"].concat());
        };
        let kind = &self.program.functions[function].kind;
        if !compile::is_executable(kind) {
            let text = format!(" has bad function type {}", kind.describe());
            return wrong([&name[..], text.as_bytes()].concat());
        }
        self.expect(b'}', command)?;
        let place = self.source.place();
        self.machine
            .command(command, function, &self.program, place, self.report)?;
        Ok(())
    }

    fn function(&mut self) -> Result<(), Wrong> {
        self.expect(b'{', b"function")?;
        let name = self.new_name(b"function")?;
        let function = self
            .program
            .define(&name, Kind::Defined(std::rc::Rc::new([])));
        self.expect(b'}', b"function")?;
        self.expect(b'{', b"function")?;
        let mut compiler = Compiler {
            program: &mut self.program,
            source: &mut self.source,
            report: self.report,
            heap: &self.machine.heap,
            function,
        };
        compiler.body(|source, report| report_end(b"function", source, report));
        Ok(())
    }

    fn macro_command(&mut self) -> Result<(), Wrong> {
        if self.read_seen {
            return wrong("Illegal, macro command after read command");
        }
        self.expect(b'{', b"macro")?;
        let name = self.name(b"macro")?;
        if self.macros.contains_key(&name) {
            return wrong([&name[..], b" is already defined as a macro"].concat());
        }
        // This stays if there is an error in the value.
        let own = self.machine.heap.text(&name[..]);
        self.macros.insert(name.clone(), own);
        self.expect(b'}', b"macro")?;
        self.expect(b'{', b"macro")?;
        self.skip_white()?;
        if self.source.peek() != Some(b'"') {
            return wrong("A macro definition must be \"-delimited");
        }
        self.source.at += 1;
        let text = self.source.take_until(|byte| byte == b'"');
        if self.source.peek().is_none() {
            return wrong("There's no `\"' to end macro definition");
        }
        self.source.at += 1;
        let text = self.machine.heap.text(&self.source.line[text]);
        self.macros.insert(name, text);
        self.expect(b'}', b"macro")
    }

    fn read(&mut self) -> Result<(), Wrong> {
        if self.read_seen {
            return wrong("Illegal, another read command");
        }
        if !self.entry_seen {
            return wrong("Illegal, read command before entry command");
        }
        self.read_seen = true;
        let heap = &self.machine.heap;
        let mut collector = Collector::new(&self.citations, self.program.fields, heap);
        let mut reader = database::Reader {
            names: &self.program,
            strings: &mut self.macros,
            preamble: &mut self.machine.preamble,
            collector: &mut collector,
            heap,
            report: self.report,
            limits: self.options.limits,
            steps: &mut self.machine.steps,
        };
        for (index, file) in self.citations.databases.iter().enumerate() {
            let text = format!("Database file #{}: ", index + 1);
            reader.report.line(&[text.as_bytes(), &file.name].concat());
            reader.read(&mut Source::new(file.name.clone(), file.data.clone()))?;
        }
        let variables = (self.program.entry_integers, self.program.entry_strings);
        let limit = self.options.limits.memory;
        if collector.size(variables.0 + variables.1) > limit {
            return Err(Wrong::Stop(Stop::Memory(limit)));
        }
        let entries = collector.finish(self.options.min_crossrefs, variables, heap, self.report);
        self.machine.set_entries(entries);
        Ok(())
    }
}

fn report_error(text: &[u8], source: &mut Source, report: &mut Report) {
    report.error(text, source.place());
    report.context(source);
    skip_paragraph(source);
}

/// Reports that the file ends inside of a command.
fn report_end(command: &[u8], source: &mut Source, report: &mut Report) {
    let text = [b"Illegal end of style file in command: ", command].concat();
    report_error(&text, source, report);
}
