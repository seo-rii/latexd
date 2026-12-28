//! The functions of a style: built-in ones, variables, fields and those that the style
//! defines.

use std::collections::HashMap;
use std::rc::Rc;

use crate::database::Names;
use crate::entries::CROSSREF;
use crate::heap::Text;

macro_rules! builtins {
    ($($name:ident $text:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Builtin { $($name,)* }

        const BUILTINS: &[(&str, Builtin)] = &[$(($text, Builtin::$name),)*];
    };
}

builtins! {
    Equal "=",
    Greater ">",
    Less "<",
    Plus "+",
    Minus "-",
    Join "*",
    Assign ":=",
    AddPeriod "add.period$",
    CallType "call.type$",
    ChangeCase "change.case$",
    ChrToInt "chr.to.int$",
    Cite "cite$",
    Duplicate "duplicate$",
    Empty "empty$",
    FormatName "format.name$",
    If "if$",
    IntToChr "int.to.chr$",
    IntToStr "int.to.str$",
    Missing "missing$",
    Newline "newline$",
    NumNames "num.names$",
    Pop "pop$",
    Preamble "preamble$",
    Purify "purify$",
    Quote "quote$",
    Skip "skip$",
    Stack "stack$",
    Substring "substring$",
    Swap "swap$",
    TextLength "text.length$",
    TextPrefix "text.prefix$",
    Top "top$",
    Type "type$",
    Warning "warning$",
    While "while$",
    Width "width$",
    Write "write$",
}

#[derive(Clone)]
pub enum Op {
    Integer(i32),
    String(Text),
    /// Puts a function on the stack.
    Quote(usize),
    Call(usize),
}

#[derive(Clone)]
pub enum Kind {
    Builtin(Builtin),
    /// Without a body if there is an error between the name and the body.
    Defined(Option<Rc<[Op]>>),
    Field(usize),
    EntryInteger(usize),
    EntryString(usize),
    GlobalInteger(usize),
    GlobalString(usize),
}

impl Kind {
    /// What messages call it.
    pub fn describe(&self) -> &'static str {
        match self {
            Kind::Builtin(_) => "built-in",
            Kind::Defined(_) => "wizard-defined",
            Kind::Field(_) => "field",
            Kind::EntryInteger(_) => "integer-entry-variable",
            Kind::EntryString(_) => "string-entry-variable",
            Kind::GlobalInteger(_) => "integer-global-variable",
            Kind::GlobalString(_) => "string-global-variable",
        }
    }
}

pub struct Function {
    pub name: Vec<u8>,
    pub kind: Kind,
}

pub struct Program {
    pub functions: Vec<Function>,
    by_name: HashMap<Vec<u8>, usize>,
    /// Number of `{...}` in function definitions. They have numbers as names.
    blocks: usize,
    first_body: Option<Rc<[Op]>>,
    pub fields: usize,
    pub entry_integers: usize,
    pub entry_strings: usize,
    pub global_integers: usize,
    pub global_strings: usize,
}

/// The variable `sort.key$`.
pub const SORT_KEY: usize = 0;
/// The variable `entry.max$`.
pub const ENTRY_MAX: usize = 0;
/// The variable `global.max$`.
pub const GLOBAL_MAX: usize = 1;

impl Program {
    pub fn new() -> Self {
        let mut program = Self {
            functions: Vec::new(),
            by_name: HashMap::new(),
            blocks: 0,
            first_body: None,
            fields: CROSSREF + 1,
            entry_integers: 0,
            entry_strings: SORT_KEY + 1,
            global_integers: GLOBAL_MAX + 1,
            global_strings: 0,
        };
        for &(name, builtin) in BUILTINS {
            program.define(name.as_bytes(), Kind::Builtin(builtin));
        }
        program.define(b"crossref", Kind::Field(CROSSREF));
        program.define(b"sort.key$", Kind::EntryString(SORT_KEY));
        program.define(b"entry.max$", Kind::GlobalInteger(ENTRY_MAX));
        program.define(b"global.max$", Kind::GlobalInteger(GLOBAL_MAX));
        program
    }

    pub fn find(&self, name: &[u8]) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    pub fn define(&mut self, name: &[u8], kind: Kind) -> usize {
        let index = self.functions.len();
        self.by_name.insert(name.to_vec(), index);
        self.functions.push(Function {
            name: name.to_vec(),
            kind,
        });
        index
    }

    /// Makes a function for a `{...}` inside another one. Its body follows later.
    pub fn add_block(&mut self) -> usize {
        let name = format!("'{}", self.blocks).into_bytes();
        self.blocks += 1;
        self.functions.push(Function {
            name,
            kind: Kind::Defined(None),
        });
        self.functions.len() - 1
    }

    pub fn set_body(&mut self, function: usize, body: Vec<Op>) {
        let body: Rc<[Op]> = body.into();
        self.first_body.get_or_insert_with(|| body.clone());
        self.functions[function].kind = Kind::Defined(Some(body));
    }

    /// What to run for a function without a body: BibTeX takes the one that it has read
    /// first.
    pub fn first_body(&self) -> Rc<[Op]> {
        self.first_body.clone().unwrap_or_default()
    }
}

impl Names for Program {
    fn field(&self, name: &[u8]) -> Option<usize> {
        match self.functions[self.find(name)?].kind {
            Kind::Field(index) => Some(index),
            _ => None,
        }
    }

    fn kind(&self, name: &[u8]) -> Option<usize> {
        let index = self.find(name)?;
        matches!(self.functions[index].kind, Kind::Defined(_)).then_some(index)
    }
}
