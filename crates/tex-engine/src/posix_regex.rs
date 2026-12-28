//! Extended regular expressions of POSIX, for `\pdfmatch`.
//!
//! The match is the leftmost one and among those the longest one. Subpatterns
//! get what the C library that pdfTeX uses on Linux reports: an alternative
//! prefers its first branch and a repetition another turn, as long as the whole
//! match stays the longest one. Everything works on bytes, as in the locale "C".
//!
//! An expression becomes a small program that runs all its threads in parallel,
//! so the time is at most the product of the sizes of pattern and subject. Only
//! back references (`\1`), which are an extension of POSIX, need a search; it
//! stops after a fixed number of steps.

use std::collections::HashSet;

/// Largest number in `{m,n}`.
const MAX_COUNT: u32 = 0x7FFF;
/// Largest number of instructions of a program.
const MAX_PROGRAM: usize = 1 << 18;
/// Deepest nesting of parentheses.
const MAX_DEPTH: usize = 250;
/// Largest number of operators behind each other, as in `a*?`.
const MAX_OPERATORS: usize = 8;
/// Largest number of steps of the search for back references.
const MAX_SEARCH: usize = 200_000;
/// Largest table for finding subpatterns, in bits.
const MAX_TABLE: usize = 1 << 30;

/// What is wrong with a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Pattern,
    Range,
    ClassName,
    CollatingElement,
    TrailingBackslash,
    BackReference,
    Bracket,
    Parenthesis,
    Brace,
    Count,
    Repetition,
    Size,
}

impl Error {
    /// The usual text of `regerror`.
    pub fn message(self) -> &'static str {
        match self {
            Self::Pattern => "Invalid regular expression",
            Self::Range => "Invalid range end",
            Self::ClassName => "Invalid character class name",
            Self::CollatingElement => "Invalid collation character",
            Self::TrailingBackslash => "Trailing backslash",
            Self::BackReference => "Invalid back reference",
            Self::Bracket => "Unmatched [, [^, [:, [., or [=",
            Self::Parenthesis => "Unmatched ( or \\(",
            Self::Brace => "Unmatched \\{",
            Self::Count => "Invalid content of \\{\\}",
            Self::Repetition => "Invalid preceding regular expression",
            Self::Size => "Regular expression too big",
        }
    }
}

/// A set of bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Set([u64; 4]);

impl Set {
    fn of(mut contains: impl FnMut(u8) -> bool) -> Self {
        let mut set = Self::default();
        (0..=255)
            .filter(|&byte| contains(byte))
            .for_each(|byte| set.insert(byte));
        set
    }

    fn insert(&mut self, byte: u8) {
        self.0[usize::from(byte / 64)] |= 1 << (byte % 64);
    }

    fn contains(&self, byte: u8) -> bool {
        self.0[usize::from(byte / 64)] >> (byte % 64) & 1 != 0
    }

    fn include(&mut self, other: Self) {
        for (word, more) in self.0.iter_mut().zip(other.0) {
            *word |= more;
        }
    }

    fn inverted(self) -> Self {
        Self(self.0.map(|word| !word))
    }

    /// The set with both cases of its letters.
    fn without_case(self) -> Self {
        Self::of(|byte| {
            self.contains(byte.to_ascii_lowercase()) || self.contains(byte.to_ascii_uppercase())
        })
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// White space as `isspace` defines it.
fn is_space(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == 0x0B
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Start,
    End,
    WordStart,
    WordEnd,
    WordBoundary,
    NoBoundary,
}

impl Place {
    fn holds(self, subject: &[u8], at: usize) -> bool {
        let before = at > 0 && is_word(subject[at - 1]);
        let after = subject.get(at).copied().is_some_and(is_word);
        match self {
            Self::Start => at == 0,
            Self::End => at == subject.len(),
            Self::WordStart => !before && after,
            Self::WordEnd => before && !after,
            Self::WordBoundary => before != after,
            Self::NoBoundary => before == after,
        }
    }
}

#[derive(Debug, Clone)]
enum Node {
    Set(Set),
    At(Place),
    /// What the group with this number has matched.
    Back(usize),
    Group(usize, Box<Node>),
    Sequence(Vec<Node>),
    Choice(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
}

struct Parser<'a> {
    pattern: &'a [u8],
    at: usize,
    ignore_case: bool,
    depth: usize,
    groups: usize,
    /// Groups that are complete, so that a back reference may name them.
    closed: Vec<bool>,
    has_back: bool,
}

type Parsed<T> = Result<T, Error>;

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.pattern.get(self.at).copied()
    }

    fn take(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn choice(&mut self) -> Parsed<Node> {
        let mut parts = vec![self.sequence()?];
        while self.take(b'|') {
            parts.push(self.sequence()?);
        }
        Ok(match parts.len() {
            1 => parts.remove(0),
            _ => Node::Choice(parts),
        })
    }

    fn sequence(&mut self) -> Parsed<Node> {
        let mut parts = Vec::new();
        while let Some(byte) = self.peek() {
            // Outside of a group, `)` is an ordinary character.
            if byte == b'|' || (byte == b')' && self.depth > 0) {
                break;
            }
            let atom = self.atom()?;
            parts.push(self.repeated(atom)?);
        }
        Ok(Node::Sequence(parts))
    }

    fn atom(&mut self) -> Parsed<Node> {
        let byte = self.pattern[self.at];
        self.at += 1;
        Ok(match byte {
            b'(' => self.group()?,
            b'[' => Node::Set(self.bracket()?),
            b'.' => Node::Set(Set::of(|byte| byte != 0)),
            b'^' => return self.place(Place::Start),
            b'$' => return self.place(Place::End),
            b'\\' => return self.escaped(),
            b'*' | b'+' | b'?' | b'{' => return Err(Error::Repetition),
            _ => self.byte(byte),
        })
    }

    fn byte(&self, byte: u8) -> Node {
        let mut set = Set::default();
        set.insert(byte);
        Node::Set(if self.ignore_case {
            set.without_case()
        } else {
            set
        })
    }

    /// A test of the position. It cannot be repeated.
    fn place(&self, place: Place) -> Parsed<Node> {
        if matches!(self.peek(), Some(b'*' | b'+' | b'?' | b'{')) {
            return Err(Error::Repetition);
        }
        Ok(Node::At(place))
    }

    fn group(&mut self) -> Parsed<Node> {
        if self.depth >= MAX_DEPTH {
            return Err(Error::Size);
        }
        self.groups += 1;
        let number = self.groups;
        self.closed.push(false);
        self.depth += 1;
        let inner = self.choice()?;
        self.depth -= 1;
        if !self.take(b')') {
            return Err(Error::Parenthesis);
        }
        self.closed[number] = true;
        Ok(Node::Group(number, Box::new(inner)))
    }

    fn escaped(&mut self) -> Parsed<Node> {
        let byte = self.peek().ok_or(Error::TrailingBackslash)?;
        self.at += 1;
        Ok(match byte {
            b'w' => Node::Set(Set::of(is_word)),
            b'W' => Node::Set(Set::of(|byte| !is_word(byte))),
            b's' => Node::Set(Set::of(is_space)),
            b'S' => Node::Set(Set::of(|byte| !is_space(byte))),
            b'<' => return self.place(Place::WordStart),
            b'>' => return self.place(Place::WordEnd),
            b'b' => return self.place(Place::WordBoundary),
            b'B' => return self.place(Place::NoBoundary),
            b'`' => return self.place(Place::Start),
            b'\'' => return self.place(Place::End),
            b'1'..=b'9' => {
                let number = usize::from(byte - b'0');
                if self.closed.get(number) != Some(&true) {
                    return Err(Error::BackReference);
                }
                self.has_back = true;
                Node::Back(number)
            }
            _ => self.byte(byte),
        })
    }

    /// The operators behind `atom`.
    fn repeated(&mut self, mut atom: Node) -> Parsed<Node> {
        let mut operators = 0;
        loop {
            let (min, max) = match self.peek() {
                Some(b'*') => (0, None),
                Some(b'+') => (1, None),
                Some(b'?') => (0, Some(1)),
                Some(b'{') => self.counts()?,
                _ => return Ok(atom),
            };
            self.at += 1;
            operators += 1;
            if operators > MAX_OPERATORS {
                return Err(Error::Size);
            }
            atom = Node::Repeat(Box::new(atom), min, max);
        }
    }

    /// `{m}`, `{m,}`, `{,n}` or `{m,n}`; stops in front of the brace that closes.
    fn counts(&mut self) -> Parsed<(u32, Option<u32>)> {
        self.at += 1;
        let min = self.count()?;
        let max = if self.take(b',') {
            let max = self.count()?;
            if min.is_none() && max.is_none() && self.peek() != Some(b'}') {
                return Err(self.bad_count());
            }
            max
        } else if min.is_none() {
            return Err(self.bad_count());
        } else {
            min
        };
        let min = min.unwrap_or(0);
        if self.peek() != Some(b'}') || max.is_some_and(|max| max < min) {
            return Err(self.bad_count());
        }
        if min.max(max.unwrap_or(0)) > MAX_COUNT {
            return Err(Error::Size);
        }
        Ok((min, max))
    }

    fn bad_count(&self) -> Error {
        let ends = |byte: &u8| matches!(byte, b'}' | b',');
        if self.pattern[self.at..].iter().any(ends) {
            Error::Count
        } else {
            Error::Brace
        }
    }

    fn count(&mut self) -> Parsed<Option<u32>> {
        let mut value = None;
        while let Some(digit @ b'0'..=b'9') = self.peek() {
            self.at += 1;
            value = Some((value.unwrap_or(0) * 10 + u32::from(digit - b'0')).min(MAX_COUNT + 1));
        }
        Ok(value)
    }

    /// A bracket expression, behind its `[`.
    fn bracket(&mut self) -> Parsed<Set> {
        if self.peek().is_none() {
            return Err(Error::Pattern);
        }
        let inverted = self.take(b'^');
        if self.peek().is_none() {
            return Err(Error::Pattern);
        }
        let mut set = Set::default();
        let start = self.at;
        loop {
            let byte = self.peek().ok_or(Error::Bracket)?;
            if byte == b']' && self.at > start {
                self.at += 1;
                break;
            }
            let Some(first) = self.element(&mut set)? else {
                // A class is no end of a range.
                if self.starts_range() {
                    return Err(Error::Range);
                }
                continue;
            };
            let mut last = first;
            if self.starts_range() {
                self.at += 1;
                if self.peek().is_none() {
                    return Err(Error::Bracket);
                }
                last = self.element(&mut set)?.ok_or(Error::Range)?;
            }
            if last < first {
                return Err(Error::Range);
            }
            (first..=last).for_each(|byte| set.insert(byte));
        }
        if self.ignore_case {
            set = set.without_case();
        }
        Ok(if inverted { set.inverted() } else { set })
    }

    /// Whether a `-` comes next that is not the last character of the bracket
    /// expression.
    fn starts_range(&self) -> bool {
        self.peek() == Some(b'-') && self.pattern.get(self.at + 1) != Some(&b']')
    }

    /// One element of a bracket expression: a character, or a class that is added
    /// to `set`. Without regard to case, ranges count in capital letters.
    fn element(&mut self, set: &mut Set) -> Parsed<Option<u8>> {
        let byte = self.pattern[self.at];
        let character = |byte: u8| {
            Some(if self.ignore_case {
                byte.to_ascii_uppercase()
            } else {
                byte
            })
        };
        let kind = self.pattern.get(self.at + 1).copied();
        let Some(kind @ (b':' | b'.' | b'=')) = kind.filter(|_| byte == b'[') else {
            self.at += 1;
            return Ok(character(byte));
        };
        let name_at = self.at + 2;
        let length = self.pattern[name_at..]
            .windows(2)
            .position(|end| end == [kind, b']'])
            .ok_or(Error::Bracket)?;
        let name = &self.pattern[name_at..name_at + length];
        self.at = name_at + length + 2;
        if kind == b':' {
            set.include(class(name).ok_or(Error::ClassName)?);
            return Ok(None);
        }
        let [byte] = name else {
            return Err(Error::CollatingElement);
        };
        if kind == b'=' {
            set.insert(*byte);
            return Ok(None);
        }
        Ok(character(*byte))
    }
}

/// The class `[:name:]`.
fn class(name: &[u8]) -> Option<Set> {
    let contains: fn(u8) -> bool = match name {
        b"alpha" => |byte| byte.is_ascii_alphabetic(),
        b"upper" => |byte| byte.is_ascii_uppercase(),
        b"lower" => |byte| byte.is_ascii_lowercase(),
        b"digit" => |byte| byte.is_ascii_digit(),
        b"xdigit" => |byte| byte.is_ascii_hexdigit(),
        b"alnum" => |byte| byte.is_ascii_alphanumeric(),
        b"punct" => |byte| byte.is_ascii_punctuation(),
        b"graph" => |byte| byte.is_ascii_graphic(),
        b"print" => |byte| byte.is_ascii_graphic() || byte == b' ',
        b"cntrl" => |byte| byte.is_ascii_control(),
        b"blank" => |byte| byte == b' ' || byte == b'\t',
        b"space" => is_space,
        _ => return None,
    };
    Some(Set::of(contains))
}

#[derive(Debug, Clone, Copy)]
enum Instruction {
    /// One byte of the set.
    Set(Set),
    At(Place),
    Back(usize),
    /// A group begins.
    Open(usize),
    /// A group ends. An optional turn of a repetition that is empty does not
    /// count if there was another one before.
    Close {
        group: usize,
        optional: bool,
    },
    Jump(usize),
    /// Tries the first address before the second one.
    Split(usize, usize),
    Match,
}

fn compile(node: &Node, program: &mut Vec<Instruction>) -> Parsed<()> {
    if program.len() > MAX_PROGRAM {
        return Err(Error::Size);
    }
    match node {
        Node::Set(set) => program.push(Instruction::Set(*set)),
        Node::At(place) => program.push(Instruction::At(*place)),
        Node::Back(number) => program.push(Instruction::Back(*number)),
        Node::Group(number, inner) => compile_group(*number, inner, false, program)?,
        Node::Sequence(parts) => {
            for part in parts {
                compile(part, program)?;
            }
        }
        Node::Choice(parts) => {
            let mut ends = Vec::new();
            for (k, part) in parts.iter().enumerate() {
                let split = program.len();
                let last = k + 1 == parts.len();
                if !last {
                    program.push(Instruction::Jump(0));
                }
                compile(part, program)?;
                if !last {
                    ends.push(program.len());
                    program.push(Instruction::Jump(0));
                    program[split] = Instruction::Split(split + 1, program.len());
                }
            }
            for end in ends {
                program[end] = Instruction::Jump(program.len());
            }
        }
        Node::Repeat(inner, min, max) => compile_repeat(inner, *min, *max, program)?,
    }
    Ok(())
}

fn compile_group(
    group: usize,
    inner: &Node,
    optional: bool,
    program: &mut Vec<Instruction>,
) -> Parsed<()> {
    program.push(Instruction::Open(group));
    compile(inner, program)?;
    program.push(Instruction::Close { group, optional });
    Ok(())
}

fn compile_repeat(
    inner: &Node,
    min: u32,
    max: Option<u32>,
    program: &mut Vec<Instruction>,
) -> Parsed<()> {
    for _ in 0..min {
        compile(inner, program)?;
    }
    // Without a limit, one copy is repeated. Otherwise the last copy is there if
    // any optional copy is: `x{0,3}` stands for `(((x)?x)?x)?`.
    let copies = max.map_or(1, |max| max - min) as usize;
    let first = program.len();
    program.resize(first + copies, Instruction::Match);
    for copy in 0..copies {
        match inner {
            Node::Group(group, inner) => compile_group(*group, inner, copy == 0, program)?,
            _ => compile(inner, program)?,
        }
        if max.is_none() {
            program.push(Instruction::Jump(first));
        }
        let split = first + copies - 1 - copy;
        program[split] = Instruction::Split(split + 1, program.len());
    }
    Ok(())
}

/// Start and end of the whole match and of each group.
pub type Ranges = Vec<Option<(usize, usize)>>;

const UNSET: usize = usize::MAX;

/// Positions of the groups while a way through the program is followed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Groups {
    now: Vec<(usize, usize)>,
    /// `now` at the last end of a group that was not empty.
    before: Vec<(usize, usize)>,
}

impl Groups {
    fn new(count: usize, start: usize) -> Self {
        let mut now = vec![(UNSET, UNSET); count + 1];
        now[0].0 = start;
        Self {
            before: now.clone(),
            now,
        }
    }

    fn close(&mut self, group: usize, optional: bool, at: usize) {
        if self.now[group].0 < at {
            self.now[group].1 = at;
            self.before.clone_from(&self.now);
        } else if optional && self.before[group].0 != UNSET {
            self.now.clone_from(&self.before);
        } else {
            self.now[group].1 = at;
        }
    }
}

/// A set of states of a program.
#[derive(Clone)]
struct States(Vec<u64>);

impl States {
    fn new(size: usize) -> Self {
        Self(vec![0; size.div_ceil(64)])
    }

    fn contains(&self, state: usize) -> bool {
        self.0[state / 64] >> (state % 64) & 1 != 0
    }

    fn insert(&mut self, state: usize) {
        self.0[state / 64] |= 1 << (state % 64);
    }
}

/// A compiled pattern.
pub struct Regex {
    program: Vec<Instruction>,
    groups: usize,
    ignore_case: bool,
    has_back: bool,
}

impl Regex {
    pub fn new(pattern: &[u8], ignore_case: bool) -> Result<Self, Error> {
        let mut parser = Parser {
            pattern,
            at: 0,
            ignore_case,
            depth: 0,
            groups: 0,
            closed: vec![false],
            has_back: false,
        };
        let node = parser.choice()?;
        let mut program = Vec::new();
        compile(&node, &mut program)?;
        program.push(Instruction::Match);
        Ok(Self {
            program,
            groups: parser.groups,
            ignore_case,
            has_back: parser.has_back,
        })
    }

    /// The leftmost longest match. Entry 0 of the result is the whole match.
    pub fn find(&self, subject: &[u8]) -> Option<Ranges> {
        let saved = if self.has_back {
            let mut steps = 0;
            (0..=subject.len()).find_map(|start| self.search(subject, start, &mut steps))?
        } else {
            let (start, end) = self.extent(subject)?;
            self.submatches(subject, start, end)
        };
        let range = |&(start, end): &(usize, usize)| (end != UNSET).then_some((start, end));
        Some(saved.iter().map(range).collect())
    }

    /// Start and end of the match.
    fn extent(&self, subject: &[u8]) -> Option<(usize, usize)> {
        // For each state that is reached, the smallest start of a thread there.
        let mut current = vec![UNSET; self.program.len()];
        let mut next = current.clone();
        let mut work = Vec::new();
        let mut best: Option<(usize, usize)> = None;
        for at in 0..=subject.len() {
            if best.is_none() {
                current[0] = current[0].min(at);
            }
            work.extend((0..current.len()).filter(|&state| current[state] != UNSET));
            while let Some(state) = work.pop() {
                let start = current[state];
                if best.is_some_and(|(leftmost, _)| start > leftmost) {
                    continue;
                }
                let mut follow = |target: usize| {
                    if start < current[target] {
                        current[target] = start;
                        work.push(target);
                    }
                };
                match self.program[state] {
                    Instruction::Set(set) => {
                        if subject.get(at).is_some_and(|&byte| set.contains(byte)) {
                            next[state + 1] = next[state + 1].min(start);
                        }
                    }
                    Instruction::At(place) => {
                        if place.holds(subject, at) {
                            follow(state + 1);
                        }
                    }
                    Instruction::Open(_) | Instruction::Close { .. } | Instruction::Back(_) => {
                        follow(state + 1);
                    }
                    Instruction::Jump(target) => follow(target),
                    Instruction::Split(first, second) => {
                        follow(first);
                        follow(second);
                    }
                    Instruction::Match => best = Some((start, at)),
                }
            }
            std::mem::swap(&mut current, &mut next);
            next.fill(UNSET);
            if best.is_some() && current.iter().all(|&start| start == UNSET) {
                break;
            }
        }
        best
    }

    /// The groups of the preferred way from `start` to `end`.
    fn submatches(&self, subject: &[u8], start: usize, end: usize) -> Vec<(usize, usize)> {
        let mut groups = Groups::new(self.groups, start);
        groups.now[0].1 = end;
        let size = self.program.len();
        if self.groups == 0 || (end - start + 1).saturating_mul(size) > MAX_TABLE {
            return groups.now;
        }
        let alive = self.ways_to(subject, start, end);
        let (mut state, mut at) = (0, start);
        // States on the way since the last byte.
        let mut passed = vec![false; size];
        let mut steps = 0;
        // The program can only run in circles for strange patterns with empty
        // repetitions inside of each other.
        while steps < 4 * size {
            steps += 1;
            passed[state] = true;
            state = match self.program[state] {
                Instruction::Set(_) => {
                    at += 1;
                    steps = 0;
                    passed.fill(false);
                    state + 1
                }
                Instruction::At(_) | Instruction::Back(_) => state + 1,
                Instruction::Open(group) => {
                    groups.now[group] = (at, UNSET);
                    state + 1
                }
                Instruction::Close { group, optional } => {
                    groups.close(group, optional, at);
                    state + 1
                }
                Instruction::Jump(target) => target,
                Instruction::Split(first, second) => {
                    let row = &alive[at - start];
                    if row.contains(first) && !(passed[first] && row.contains(second)) {
                        first
                    } else {
                        second
                    }
                }
                Instruction::Match => break,
            };
        }
        groups.now
    }

    /// For each position from `start` to `end`, the states from which the program
    /// can reach its end exactly at `end`.
    fn ways_to(&self, subject: &[u8], start: usize, end: usize) -> Vec<States> {
        let size = self.program.len();
        let mut table = vec![States::new(size); end - start + 1];
        for at in (start..=end).rev() {
            let mut row = States::new(size);
            let mut changed = true;
            while changed {
                changed = false;
                for state in (0..size).rev() {
                    if row.contains(state) {
                        continue;
                    }
                    let alive = match self.program[state] {
                        Instruction::Set(set) => {
                            at < end
                                && set.contains(subject[at])
                                && table[at + 1 - start].contains(state + 1)
                        }
                        Instruction::At(place) => {
                            place.holds(subject, at) && row.contains(state + 1)
                        }
                        Instruction::Open(_) | Instruction::Close { .. } | Instruction::Back(_) => {
                            row.contains(state + 1)
                        }
                        Instruction::Jump(target) => row.contains(target),
                        Instruction::Split(first, second) => {
                            row.contains(first) || row.contains(second)
                        }
                        Instruction::Match => at == end,
                    };
                    if alive {
                        row.insert(state);
                        changed = true;
                    }
                }
            }
            table[at - start] = row;
        }
        table
    }

    /// The longest match from `start` of a pattern with back references.
    fn search(
        &self,
        subject: &[u8],
        start: usize,
        steps: &mut usize,
    ) -> Option<Vec<(usize, usize)>> {
        let mut best: Option<Vec<(usize, usize)>> = None;
        let mut seen = HashSet::new();
        let mut stack = vec![(0, start, Groups::new(self.groups, start))];
        while let Some(thread) = stack.pop() {
            if *steps >= MAX_SEARCH || !seen.insert(thread.clone()) {
                continue;
            }
            *steps += 1;
            let (state, mut at, mut groups) = thread;
            let mut next = state + 1;
            match self.program[state] {
                Instruction::Set(set) => {
                    if !subject.get(at).is_some_and(|&byte| set.contains(byte)) {
                        continue;
                    }
                    at += 1;
                }
                Instruction::At(place) => {
                    if !place.holds(subject, at) {
                        continue;
                    }
                }
                Instruction::Back(group) => {
                    let (from, to) = groups.now[group];
                    if to == UNSET || !self.same(&subject[from..to], &subject[at..]) {
                        continue;
                    }
                    at += to - from;
                }
                Instruction::Open(group) => groups.now[group] = (at, UNSET),
                Instruction::Close { group, optional } => groups.close(group, optional, at),
                Instruction::Jump(target) => next = target,
                Instruction::Split(first, second) => {
                    stack.push((second, at, groups.clone()));
                    next = first;
                }
                Instruction::Match => {
                    if best.as_ref().is_none_or(|best| best[0].1 < at) {
                        groups.now[0].1 = at;
                        best = Some(groups.now);
                    }
                    continue;
                }
            }
            stack.push((next, at, groups));
        }
        best
    }

    /// Whether `text` begins with `part`.
    fn same(&self, part: &[u8], text: &[u8]) -> bool {
        match text.get(..part.len()) {
            Some(text) if self.ignore_case => text.eq_ignore_ascii_case(part),
            Some(text) => text == part,
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ranges as text, without the groups at the end that are not set.
    fn matched(pattern: &str, subject: &str, ignore_case: bool) -> String {
        let regex = match Regex::new(pattern.as_bytes(), ignore_case) {
            Ok(regex) => regex,
            Err(error) => return error.message().to_owned(),
        };
        let Some(ranges) = regex.find(subject.as_bytes()) else {
            return "no".to_owned();
        };
        let texts: Vec<String> = ranges
            .iter()
            .map(|range| range.map_or("-".to_owned(), |(from, to)| format!("{from}:{to}")))
            .collect();
        texts.join(" ").trim_end_matches([' ', '-']).to_owned()
    }

    // The expected values come from the C library that pdfTeX uses.
    #[test]
    fn matches_are_leftmost_longest() {
        for (pattern, subject, expected) in [
            ("ab(cd)*ef(gh)(ij)", "abefghij", "0:8 - 4:6 6:8"),
            ("a|ab|abc", "xabcd", "1:4"),
            ("(a|ab)(c|bcd)(d*)", "abcd", "0:4 0:1 1:4 4:4"),
            ("x*", "axx", "0:0"),
            ("", "ab", "0:0"),
            ("a||b", "ba", "0:1"),
            ("(a|b)*c", "ababc", "0:5 3:4"),
            ("((a)|b)*", "ab", "0:2 1:2 0:1"),
            ("a+?", "aaa", "0:3"),
            (".", "\n", "0:1"),
            ("[^a]", "a\n", "1:2"),
            ("^b|b$", "abb", "2:3"),
            ("a^b", "a^b", "no"),
            ("^$", "", "0:0"),
            (")", "a)", "1:2"),
            ("}", "}", "0:1"),
        ] {
            assert_eq!(matched(pattern, subject, false), expected, "{pattern}");
        }
    }

    #[test]
    fn repetitions_count_and_ignore_empty_turns() {
        for (pattern, subject, expected) in [
            ("a{2}", "aaa", "0:2"),
            ("a{2,}", "caaa", "1:4"),
            ("a{,2}", "aaa", "0:2"),
            ("a{1,2}{2}", "aaaaa", "0:4"),
            ("(a|b){2}", "aab", "0:2 1:2"),
            ("(a){0}b", "aab", "2:3"),
            ("(a*)*", "b", "0:0 0:0"),
            ("(a*)*", "aab", "0:2 0:2"),
            ("(a*){2}", "aab", "0:2 2:2"),
            ("(a*){1,2}", "aab", "0:2 0:2"),
            ("(b+){0,2}", "bbbb", "0:4 3:4"),
            ("(b{1,2}){1,3}", "bbbb", "0:4 3:4"),
            ("((a*)|b)*", "b", "0:1 0:1 0:0"),
            ("((x?)y?)*", "xy", "0:2 0:2 0:1"),
        ] {
            assert_eq!(matched(pattern, subject, false), expected, "{pattern}");
        }
    }

    #[test]
    fn brackets_and_escapes() {
        for (pattern, subject, expected) in [
            ("[a-c]+", "xabcd", "1:4"),
            ("[]a]+", "x]a", "1:3"),
            ("[^]a]", "]ab", "2:3"),
            ("[a-]+", "x-a", "1:3"),
            ("[--a]", "5", "0:1"),
            ("[[:alpha:]_]+", "1ab_2", "1:4"),
            ("[^[:space:]]+", " ab ", "1:3"),
            ("[[.-.]-a]", "5", "0:1"),
            ("[[=a=]b]+", "ab", "0:2"),
            ("[\\]", "\\", "0:1"),
            ("\\(\\*\\{\\.", "(*{.", "0:4"),
            ("\\w+", " a_1 ", "1:4"),
            ("\\W+", "a_1 .", "3:5"),
            ("\\s\\S", "a b", "1:3"),
            ("\\bb", "ab b", "3:4"),
            ("\\Bb", "b ab", "3:4"),
            ("\\<a", "ba a", "3:4"),
            ("a\\>", "ab a", "3:4"),
            ("(.)\\1", "abbc", "1:3 1:2"),
            ("(a*)b\\1", "aabaa", "0:5 0:2"),
        ] {
            assert_eq!(matched(pattern, subject, false), expected, "{pattern}");
        }
    }

    #[test]
    fn case_can_be_ignored() {
        for (pattern, subject, expected) in [
            ("aB", "xAb", "1:3"),
            ("[a-c]+", "xABc", "1:4"),
            ("[^a]", "Ab", "1:2"),
            ("[[:upper:]]", "1a", "1:2"),
            ("(a)\\1", "Aa", "0:2 0:1"),
            ("[Z-a]", "a", "Invalid range end"),
        ] {
            assert_eq!(matched(pattern, subject, true), expected, "{pattern}");
        }
    }

    #[test]
    fn mistakes_are_named() {
        for (pattern, expected) in [
            ("(a", "Unmatched ( or \\("),
            ("[", "Invalid regular expression"),
            ("[a", "Unmatched [, [^, [:, [., or [="),
            ("[[:foo:]]", "Invalid character class name"),
            ("[[.ab.]]", "Invalid collation character"),
            ("[b-a]", "Invalid range end"),
            ("a\\", "Trailing backslash"),
            ("(a\\1)", "Invalid back reference"),
            ("*a", "Invalid preceding regular expression"),
            ("a|+", "Invalid preceding regular expression"),
            ("^*", "Invalid preceding regular expression"),
            ("a{1", "Unmatched \\{"),
            ("a{x}", "Invalid content of \\{\\}"),
            ("a{2,1}", "Invalid content of \\{\\}"),
            ("a{32768}", "Regular expression too big"),
        ] {
            assert_eq!(matched(pattern, "", false), expected, "{pattern}");
        }
    }

    #[test]
    fn the_time_does_not_explode() {
        let a = "a".repeat(2000);
        assert_eq!(matched("((a*)*)*b", &a, false), "no");
        assert_eq!(matched("(a|aa)+b", &a, false), "no");
        assert_eq!(matched("(.*)(.*)(.*)x", &a, false), "no");
        assert_eq!(matched("(a*)*\\1b", &a[..30], false), "no");
        let nested = |depth| format!("{}a{}", "(".repeat(depth), ")".repeat(depth));
        assert!(matched(&nested(250), "a", false).starts_with("0:1 0:1"));
        let size = Error::Size.message();
        assert_eq!(matched(&nested(100_000), "a", false), size);
        assert_eq!(
            matched(&"a*".repeat(100_000).replace("*a", "*"), "a", false),
            size
        );
        assert_eq!(matched("((a{1,999}){1,999}){1,999}", "a", false), size);
    }
}
