//! One interpreter per job. Engine snapshots share an immutable transcript,
//! never a live interpreter. A resumed snapshot replays into a private VM.
use super::inputs::{InputToken, Query, Reply};
#[cfg(test)]
use super::modules::Source;
use super::modules::{Files, Loader, Reads, Response};
use piccolo::{Callback, CallbackReturn, Executor, Fuel, Lua, Table, Value};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, mpsc},
};

pub(super) type Result<T> = std::result::Result<T, String>;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Effect {
    Text(String, bool, bool),
    Insert(InputToken),
    Primitive(String, i32, i32),
    Binding(String, i32, i32, bool),
    Macro(String, String, i32, bool),
    CatCode(i32, i32, i32, bool),
    Callback(u16, bool),
    Return(CallbackValue),
    Bytecode(i32, Option<Arc<str>>, bool),
    Glyph(i32, i32),
    Kern(i32),
    Penalty(i32),
    Glue(i32, i32, i32),
    Log(String, bool, i32),
    Register { key: i32, value: i32, global: bool },
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum CallbackValue {
    Text(String),
    #[cfg(feature = "opentype")]
    Native(Arc<super::native::Definition>),
}

impl CallbackValue {
    pub(super) fn text(self) -> Option<String> {
        match self {
            Self::Text(s) => Some(s),
            #[cfg(feature = "opentype")]
            Self::Native(_) => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct Call {
    pub text: Arc<str>,
    pub slot: Option<i32>,
    pub bare: bool,
    pub large_modules: bool,
    pub name: Arc<str>,
    pub job: Arc<str>,
    pub font: i32,
    pub font_max: i32,
    pub horizontal: bool,
    pub cat_table: i32,
    pub ini: bool,
    pub line: i32,
    pub epoch: i64,
    pub callback: bool,
}

fn execute(lua: &mut Lua, name: &str, source: &str) -> Result<()> {
    invoke(lua, name, source, None, Budget::Standard, None)
}

enum Budget {
    PatternLibrary,
    Standard,
    Format,
    Modules,
    FormatModules,
}

// Repeated TeX function calls dispatch the live slot without constructing
// and parsing a Lua source string for every entry in a format's tables.
fn invoke(
    lua: &mut Lua,
    name: &str,
    source: &str,
    slot: Option<i32>,
    budget: Budget,
    collect: Option<&Cell<bool>>,
) -> Result<()> {
    let exec = lua
        .try_enter(|ctx| {
            if let Some(slot) = slot {
                let Value::Function(f) = ctx.get_global("_luafunction") else {
                    return Err(piccolo::Error::from(Value::String(
                        ctx.intern_static(b"missing Lua function dispatcher"),
                    )));
                };
                return Ok(ctx.stash(Executor::start(ctx, f, slot)));
            }
            // The built-in matcher uses native numbers and plain tables in
            // its hot loop. Only this bundled source can skip the adapter.
            let f = if matches!(budget, Budget::PatternLibrary) {
                piccolo::Closure::load(ctx, Some(name), source.as_bytes())?
            } else {
                super::methods::load(ctx, name, source.as_bytes())?
            };
            Ok(ctx.stash(Executor::start(ctx, f.into(), ())))
        })
        .map_err(|e| e.to_string())?;
    // Merged modules compile their own grammars and generated helpers.
    // Even a small document can initialize them on its first Lua call.
    let (steps, memory) = match budget {
        Budget::PatternLibrary | Budget::Standard => (256, 32),
        Budget::Format => (4096, 128),
        // Includes the distribution's Unicode case-folding data.
        Budget::Modules => (32768, 128),
        // Large formats can also build Unicode normalization and font
        // lookup tables from source in a single startup chunk.
        Budget::FormatModules => (524288, 128),
    };
    let mut collections = 0;
    for _ in 0..steps {
        let done = lua.enter(|ctx| ctx.fetch(&exec).step(ctx, &mut Fuel::with(8192)));
        // Lua cannot run a full arena collection while the callback
        // holds a Context. Honor the request at the next VM boundary.
        if collect.is_some_and(|flag| flag.replace(false)) {
            collections += 1;
            if collections > 32 {
                return Err("Lua collection limit exceeded".into());
            }
            lua.gc_collect();
        }
        if lua.total_memory() > memory * 1024 * 1024 {
            return Err("Lua memory limit exceeded".into());
        }
        if done {
            return lua
                .try_enter(|ctx| ctx.fetch(&exec).take_result::<()>(ctx)?)
                .map_err(|e| e.to_string());
        }
    }
    Err("Lua instruction limit exceeded".into())
}

#[derive(Default)]
struct Buffer {
    events: Vec<Effect>,
    flushed: usize,
    callback: bool,
    bytes: usize,
    slot_bytes: usize,
    exceeded: bool,
    invalid: bool,
    horizontal: bool,
    font_max: i32,
}

fn valid_dimension(v: i32) -> bool {
    v.unsigned_abs() <= crate::constants::MAX_DIMEN as u32
}

struct Vm {
    lua: Lua,
    loader: Loader,
    large_format: bool,
    collect: Rc<Cell<bool>>,
    buffer: Rc<RefCell<Buffer>>,
}

impl Vm {
    fn new(saved: &Slots) -> Result<Self> {
        let mut lua = Lua::core();
        let collect = Rc::new(Cell::new(false));
        let requested = collect.clone();
        lua.enter(|ctx| {
            let gc = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
                match stack.get(0) {
                    Value::String(s) if s.as_bytes() == b"count" => {
                        stack.replace(ctx, ctx.metrics().total_allocation() as f64 / 1024.0);
                    }
                    arg if arg.is_nil()
                        || matches!(arg,Value::String(s) if s.as_bytes()==b"collect") =>
                    {
                        requested.set(true);
                        exec.fuel().interrupt();
                        stack.replace(ctx, 0i32);
                    }
                    _ => {
                        return Err(piccolo::Error::from(Value::String(
                            ctx.intern_static(b"unsupported garbage collector operation"),
                        )));
                    }
                }
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("collectgarbage", gc).expect("static key");
        });
        // Piccolo 0.3 may rehash dead keys when growing a full table.
        // Its explicit reservation path compacts them before growing.
        lua.enter(|ctx| {
            ctx.globals()
                .into_inner()
                .borrow_mut(&ctx)
                .raw_table
                .reserve_map(512);
            for key in ["math", "table", "string"] {
                if let Value::Table(t) = ctx.get_global(key) {
                    t.into_inner().borrow_mut(&ctx).raw_table.reserve_map(256);
                }
            }
            let prepare = Callback::from_fn(&ctx, |ctx, _, mut stack| {
                let value = stack.get(0);
                if let Value::Table(t) = value
                    && (stack.len() == 1 || !stack.get(2).is_nil())
                {
                    let mut state = t.into_inner().borrow_mut(&ctx);
                    let table = &mut state.raw_table;
                    // With just the table, prepare for the first next().
                    // A full Piccolo map grows even on replacement of an
                    // existing value. Reserve before any iterator sees a key.
                    // Dense lists need normal array growth for # and next.
                    // Non-positive, fractional and sparse indices can go in
                    // the hash part, just like strings and table keys.
                    let sequential = match stack.get(1) {
                        Value::Integer(i) => i > 0 && i <= table.length().saturating_add(1),
                        Value::Number(n) => {
                            n >= 1.0 && n.fract() == 0.0 && n <= table.length() as f64 + 1.0
                        }
                        _ => false,
                    };
                    if !sequential {
                        table.reserve_map(1);
                    }
                }
                stack.replace(ctx, value);
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_prepare", prepare).expect("static key");
        });
        super::library::install(&mut lua);
        super::data::install(&mut lua);
        let buffer = Rc::new(RefCell::new(Buffer::default()));
        let out = buffer.clone();
        let output_slots = buffer.clone();
        let changes = buffer.clone();
        let aliases = buffer.clone();
        let bindings = buffer.clone();
        lua.enter(|ctx| {
            // The format carries bounded UTF-8 sources. Never deserialize
            // native bytecode or internal VM handles from a format file.
            let chunks = Table::new(&ctx);
            for (&id, source) in saved {
                chunks
                    .set(ctx, id, ctx.intern(source.as_bytes()))
                    .expect("numeric key");
            }
            ctx.set_global("_chunks", chunks).expect("static key");
            let compile = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
                let text = stack.get(0);
                let environment = matches!(stack.get(1), Value::Boolean(true));
                stack.clear();
                let result = match text {
                    Value::String(src)
                        if src.as_bytes().len() <= 4 * 1024 * 1024
                            && src.as_bytes().first() != Some(&27)
                            && std::str::from_utf8(src.as_bytes()).is_ok() =>
                    {
                        exec.fuel().consume(src.as_bytes().len() as i32);
                        super::methods::compile(ctx, "load", src.as_bytes(), environment)
                            .map_err(|e| e.to_string())
                    }
                    _ => Err("expected Lua source text up to 4 MiB".into()),
                };
                match result {
                    Ok(f) => stack.push_back(Value::Function(f.into())),
                    Err(e) => {
                        stack.push_back(Value::Nil);
                        stack.push_back(Value::String(ctx.intern(e.as_bytes())));
                    }
                }
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_compile", compile).expect("static key");
            let save = Callback::from_fn(&ctx, move |_, _, mut stack| {
                let mut dst = output_slots.borrow_mut();
                if dst.exceeded || dst.events.len() + dst.flushed >= 16384 {
                    dst.exceeded = true;
                } else if let Value::Integer(id @ 0..=65535) = stack.get(0) {
                    let value = stack.get(1);
                    if let Value::String(s) = value {
                        dst.slot_bytes += s.as_bytes().len();
                    }
                    if dst.slot_bytes > 16 * 1024 * 1024 {
                        dst.exceeded = true;
                    } else {
                        let source = match value {
                            Value::String(s) => Some(Arc::<str>::from(s.to_str_lossy().as_ref())),
                            _ => None,
                        };
                        dst.events.push(Effect::Bytecode(
                            id as i32,
                            source,
                            matches!(value, Value::Boolean(false)),
                        ));
                    }
                } else {
                    dst.invalid = true;
                }
                stack.clear();
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_save_slot", save).expect("static key");
            let names = Table::new(&ctx);
            for (i, &(name, _, _)) in super::primitives()
                .iter()
                .filter(|(name, _, _)| !name.contains(' '))
                .enumerate()
            {
                names
                    .set(ctx, (i + 1) as i32, ctx.intern(name.as_bytes()))
                    .expect("numeric key");
            }
            ctx.set_global("_extras", names).expect("static key");
            let enable = Callback::from_fn(&ctx, move |_, _, mut stack| {
                if let (Value::String(prefix), Value::String(name)) = (stack.get(0), stack.get(1))
                    && let Some(&(cmd, code)) =
                        crate::primitives::meanings(crate::Program::LuaTex).get(name.as_bytes())
                {
                    let mut dst = aliases.borrow_mut();
                    dst.bytes += prefix.as_bytes().len() + name.as_bytes().len();
                    if dst.bytes > 1024 * 1024 || dst.events.len() + dst.flushed >= 16384 {
                        dst.exceeded = true;
                    } else {
                        let mut alias = prefix.to_str_lossy().into_owned();
                        alias.push_str(&name.to_str_lossy());
                        dst.events.push(Effect::Primitive(alias, cmd, code));
                    }
                }
                stack.clear();
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_enable", enable).expect("static key");
            let bind = Callback::from_fn(&ctx, move |_, _, mut stack| {
                let mut dst = bindings.borrow_mut();
                if let (
                    Value::String(name),
                    Value::Integer(kind),
                    Value::Integer(value),
                    Value::Boolean(global),
                ) = (stack.get(0), stack.get(1), stack.get(2), stack.get(3))
                {
                    dst.bytes += name.as_bytes().len();
                    let limit = i64::from(i32::MAX - super::SLOT_BASE);
                    if dst.bytes > 1024 * 1024 || dst.events.len() + dst.flushed >= 16384 {
                        dst.exceeded = true;
                    } else if name.as_bytes().is_empty() || name.as_bytes().len() > 4096 {
                        dst.invalid = true;
                    } else if kind == 147 && (0..=32767).contains(&value) {
                        if let Value::String(body) = stack.get(4) {
                            dst.bytes += body.as_bytes().len();
                            if dst.bytes > 1024 * 1024 {
                                dst.exceeded = true;
                            } else {
                                dst.events.push(Effect::Macro(
                                    name.to_str_lossy().into_owned(),
                                    body.to_str_lossy().into_owned(),
                                    value as i32,
                                    global,
                                ));
                            }
                        } else {
                            dst.invalid = true;
                        }
                    } else {
                        let binding = match kind {
                            133 if value == 0 => Some((crate::constants::UNDEFINED_CS, 0)),
                            82 if (0..=0x10ffff).contains(&value) => {
                                Some((crate::constants::CHAR_GIVEN, value as i32))
                            }
                            68 | 137 if (0..=limit).contains(&value) => Some((
                                if kind == 68 {
                                    crate::constants::EXTENSION
                                } else {
                                    crate::constants::CONVERT
                                },
                                super::SLOT_BASE + value as i32,
                            )),
                            _ => None,
                        };
                        if let Some((cmd, operand)) = binding {
                            dst.events.push(Effect::Binding(
                                name.to_str_lossy().into_owned(),
                                cmd,
                                operand,
                                global,
                            ));
                        } else {
                            dst.invalid = true;
                        }
                    }
                } else {
                    dst.invalid = true;
                }
                stack.clear();
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_bind", bind).expect("static key");
            let put = Callback::from_fn(&ctx, move |_, _, mut stack| {
                let mut dst = changes.borrow_mut();
                let field = |i| match stack.get(i) {
                    Value::Integer(v) => i32::try_from(v).ok(),
                    _ => None,
                };
                if dst.events.len() + dst.flushed >= 16384 {
                    dst.exceeded = true;
                } else {
                    match (field(0), field(1), field(2)) {
                        (
                            Some(3),
                            Some(slot @ (1 | 2 | 4 | 8 | 16 | 32 | 64 | 128 | 256 | 1024)),
                            Some(enabled @ (0 | 1)),
                        ) => dst.events.push(Effect::Callback(slot as u16, enabled == 1)),
                        (
                            Some(kind @ (1 | 2)),
                            Some(key @ 0..=super::LAST_REGISTER_KEY),
                            Some(value),
                        ) if value != i32::MIN
                            && (!(crate::constants::MAX_REGISTERS..super::ATTRIBUTE_KEY)
                                .contains(&key)
                                || valid_dimension(value)) =>
                        {
                            dst.events.push(Effect::Register {
                                key,
                                value,
                                global: kind == 2,
                            })
                        }
                        (Some(kind @ (4 | 5)), Some(t @ 0..=32767), Some(ch @ 0..=1114111)) => {
                            if let Some(code @ 0..=15) = field(3) {
                                dst.events.push(Effect::CatCode(t, ch, code, kind == 5));
                            } else {
                                dst.invalid = true;
                            }
                        }
                        (Some(29), Some(font), Some(ch))
                            if dst.horizontal
                                && (0..=dst.font_max).contains(&font)
                                && char::from_u32(ch as u32).is_some() =>
                        {
                            dst.events.push(Effect::Glyph(font, ch));
                        }
                        (
                            Some(6),
                            Some(cmd @ (1..=4 | 6..=8 | 10..=12 | 82)),
                            Some(ch @ 0..=1114111),
                        ) => {
                            dst.events
                                .push(Effect::Insert(InputToken::Character(cmd, ch)));
                        }
                        (Some(13), Some(w), _) if valid_dimension(w) => {
                            dst.events.push(Effect::Kern(w))
                        }
                        (Some(14), Some(v), _) => dst.events.push(Effect::Penalty(v)),
                        (Some(12), Some(w), Some(stretch)) => {
                            if let Some(shrink) = field(3)
                                && [w, stretch, shrink].into_iter().all(valid_dimension)
                            {
                                dst.events.push(Effect::Glue(w, stretch, shrink));
                            } else {
                                dst.invalid = true;
                            }
                        }
                        _ => dst.invalid = true,
                    }
                }
                stack.clear();
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_put", put).expect("static key");
            let byte = Callback::from_fn(&ctx, |ctx, _, mut stack| {
                let value = match stack.get(0) {
                    Value::Integer(v) => u8::try_from(v).ok(),
                    _ => None,
                };
                stack.clear();
                if let Some(v) = value {
                    stack.push_back(Value::String(ctx.intern(&[v])));
                }
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_byte", byte).expect("static key");
            let emit = Callback::from_fn(&ctx, move |_ctx, _exec, mut stack| {
                let mut dst = out.borrow_mut();
                #[cfg(feature = "opentype")]
                if let (Value::Integer(11), Value::Table(table)) = (stack.get(0), stack.get(1)) {
                    let mut exec = _exec;
                    let font = super::native::Definition::read(_ctx, exec.fuel(), table)?;
                    dst.bytes += font.bytes();
                    if dst.bytes > 1024 * 1024 || dst.events.len() + dst.flushed >= 16384 {
                        dst.exceeded = true;
                    } else {
                        dst.events
                            .push(Effect::Return(CallbackValue::Native(Arc::new(font))));
                    }
                }
                if let (Value::Integer(kind), Value::String(bytes)) = (stack.get(0), stack.get(1)) {
                    dst.bytes += bytes.as_bytes().len();
                    if dst.bytes > 1024 * 1024 || dst.events.len() + dst.flushed >= 16384 {
                        dst.exceeded = true;
                    } else {
                        let text = bytes.to_str_lossy().into_owned();
                        dst.events.push(match kind {
                            0 | 3 | 6 | 9 => Effect::Text(text, kind % 2 != 0, kind >= 6),
                            10 => Effect::Insert(InputToken::Control(text)),
                            11 => Effect::Return(CallbackValue::Text(text)),
                            _ => Effect::Log(
                                text,
                                kind % 2 == 0,
                                match kind {
                                    4 | 5 => crate::constants::TERM_ONLY,
                                    7 | 8 => crate::constants::LOG_ONLY,
                                    _ => crate::constants::TERM_AND_LOG,
                                },
                            ),
                        });
                    }
                }
                stack.clear();
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_emit", emit).expect("static key");
        });
        let loader = Loader::default();
        loader.install(&mut lua);
        let pending = buffer.clone();
        let nested = buffer.clone();
        let marks = RefCell::new(Vec::new());
        loader.install_queries(
            &mut lua,
            move |enter| {
                let mut dst = nested.borrow_mut();
                if enter {
                    marks.borrow_mut().push(dst.events.len());
                    return Vec::new();
                }
                let Some(start) = marks.borrow_mut().pop() else {
                    dst.invalid = true;
                    return Vec::new();
                };
                let text: Vec<_> = dst
                    .events
                    .extract_if(start.., |e| matches!(e, Effect::Text(..)))
                    .map(|e| match e {
                        Effect::Text(s, n, l) => (s, n, l),
                        _ => unreachable!(),
                    })
                    .collect();
                dst.flushed += text.len();
                text
            },
            move || {
                let mut dst = pending.borrow_mut();
                if dst.callback || dst.events.is_empty() {
                    return Vec::new();
                }
                let tokens: Vec<_> = dst
                    .events
                    .extract_if(.., |event| matches!(event, Effect::Insert(_)))
                    .map(|event| match event {
                        Effect::Insert(t) => t,
                        _ => unreachable!(),
                    })
                    .collect();
                dst.flushed += tokens.len();
                tokens
            },
        );
        execute(&mut lua, "bootstrap", include_str!("bootstrap.lua"))?;
        execute(&mut lua, "node queries", include_str!("nodetypes.lua"))?;
        execute(&mut lua, "cache", include_str!("cache.lua"))?;
        super::compression::install(&mut lua);
        super::pdfe::install(&mut lua);
        execute(&mut lua, "bit32", include_str!("bit32.lua"))?;
        invoke(
            &mut lua,
            "lpeg",
            include_str!("peg.lua"),
            None,
            Budget::PatternLibrary,
            None,
        )?;
        Ok(Self {
            lua,
            collect,
            large_format: saved.values().any(|s| s.len() >= 1024 * 1024),
            buffer,
            loader,
        })
    }

    fn run(&mut self, call: &Call, files: Files) -> Result<Arc<[Effect]>> {
        self.buffer.borrow_mut().callback = call.callback;
        self.buffer.borrow_mut().horizontal = call.horizontal;
        self.buffer.borrow_mut().font_max = call.font_max;
        self.lua.enter(|ctx| {
            ctx.set_global("_cat_table", call.cat_table)
                .expect("static key");
            ctx.set_global("_large_modules", call.large_modules)
                .expect("static key");
            ctx.set_global("_ini", call.ini).expect("static key");
            ctx.set_global("_line", call.line).expect("static key");
            ctx.set_global("_epoch", call.epoch).expect("static key");
            ctx.set_global("_fontmax", call.font_max)
                .expect("static key");
            ctx.set_global("_regs", Table::new(&ctx))
                .expect("static key");
            ctx.set_global("_changes", Table::new(&ctx))
                .expect("static key");
            ctx.set_global("_font", call.font).expect("static key");
            ctx.set_global("_jobname", ctx.intern(call.job.as_bytes()))
                .expect("static key");
        });
        self.loader.begin(files);
        let executed = invoke(
            &mut self.lua,
            &call.name,
            &call.text,
            call.slot,
            // Bare format builds also create large numeric tables in
            // ordinary chunks, before the pre_dump callback is reached.
            if call.large_modules && self.large_format && !call.callback && call.slot.is_none() {
                Budget::FormatModules
            } else if call.large_modules {
                Budget::Modules
            } else if (call.bare && call.ini) || self.large_format {
                Budget::Format
            } else {
                Budget::Standard
            },
            Some(&self.collect),
        );
        self.loader.finish()?;
        executed?;
        let result = std::mem::take(&mut *self.buffer.borrow_mut());
        if call.callback
            && result.events.iter().any(|e| {
                !matches!(
                    e,
                    Effect::Register { .. }
                        | Effect::Log(..)
                        | Effect::Return(..)
                        | Effect::Callback(..)
                        | Effect::Bytecode(..)
                )
            })
        {
            return Err("deferred Lua cannot insert text or nodes".into());
        }
        if result.invalid {
            return Err("invalid TeX operation".into());
        }
        if result.exceeded {
            return Err("Lua output limit exceeded".into());
        }
        Ok(result.events.into())
    }
}

type Request = (Call, mpsc::Sender<Response>);
type History = Arc<Vec<(Call, Arc<[Effect]>, Reads)>>;

type Slots = std::collections::BTreeMap<i32, Arc<str>>;

fn serve(history: History, saved: Arc<Slots>, rx: mpsc::Receiver<Request>) {
    let mut vm = Vm::new(&saved).and_then(|mut vm| {
        for (call, expected, sources) in history.iter() {
            if vm.run(call, Files::replay(sources))?.as_ref() != expected.as_ref() {
                return Err("Lua replay changed its output".into());
            }
        }
        Ok(vm)
    });
    drop(history);
    for (call, reply) in rx {
        let result = match &mut vm {
            Ok(vm) => vm.run(&call, Files::Live(reply.clone())),
            Err(e) => Err(e.clone()),
        };
        if reply.send(Response::Done(result)).is_err() {
            break;
        }
    }
}

// When a TeX scanner expands another Lua function it returns control to
// the same interpreter. A pending reply is consumed once, including when
// the scanner resumes after a nested expansion. All levels share limits.
pub(super) struct Dialog {
    rx: mpsc::Receiver<Response>,
    pending: Option<(Query, mpsc::SyncSender<Reply>)>,
    inputs: Vec<(Query, Reply)>,
    input_size: usize,
    max_bytes: usize,
    file_count: usize,
    pub depth: usize,
}

pub(super) enum Step {
    Read(Query),
    Done(Arc<[Effect]>),
}

impl Dialog {
    pub(super) fn next(&mut self) -> Result<Step> {
        match self.rx.recv().map_err(|_| "Lua worker stopped")? {
            Response::Done(result) => result.map(Step::Done),
            Response::Read(name, tx) => {
                self.pending = Some((name.clone(), tx));
                Ok(Step::Read(name))
            }
        }
    }

    pub(super) fn answer(&mut self, data: Reply) -> Result<()> {
        let (name, reply) = self.pending.take().ok_or("no pending TeX scan")?;
        if self.inputs.len() >= 16384 {
            return Err("too many TeX queries".into());
        }
        if matches!(name, Query::File(_) | Query::ReadTfm(..)) {
            self.file_count += 1;
            if self.file_count > 256 {
                return Err("too many Lua file requests".into());
            }
        }
        let bytes = data.size();
        self.input_size += std::mem::size_of::<(Query, Reply)>()
            + match &name {
                Query::Insert(tokens) => {
                    std::mem::size_of_val(tokens.as_ref())
                        + tokens.iter().map(InputToken::size).sum::<usize>()
                }
                Query::Resume(text) => {
                    std::mem::size_of_val(text.as_ref())
                        + text.iter().map(|v| v.0.len()).sum::<usize>()
                }
                Query::File(s)
                | Query::ReadTfm(s, _)
                | Query::Token(s)
                | Query::Parameter(s)
                | Query::ScanKeyword(s) => s.len(),
                _ => 0,
            }
            + bytes;
        // Unicode data exceeds the source-code limit. Only text
        // data can use the larger allowance, never compiled Lua.
        let file_limit = match &name {
            Query::File(path) if path.ends_with(".txt") => 4 * 1024 * 1024,
            _ => 1024 * 1024,
        };
        if (matches!(name, Query::File(_)) && bytes > file_limit)
            || self.input_size > self.max_bytes
        {
            return Err("Lua source limit exceeded".into());
        }
        self.inputs.push((name, data.clone()));
        reply.send(data).map_err(|_| "Lua worker stopped")?;

        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Job {
    history: History,
    size: usize,
    worker: Option<mpsc::Sender<Request>>,
    pub(crate) callbacks: u16,
    pub(super) dialog: Option<Box<Dialog>>,
    pub(crate) bytecode: Slots,
    pub(crate) local_slots: std::collections::BTreeSet<i32>,
    initial_slots: Option<Arc<Slots>>,
}

impl Clone for Job {
    fn clone(&self) -> Self {
        Self {
            history: self.history.clone(),
            size: self.size,
            worker: None,
            callbacks: self.callbacks,
            dialog: None,
            bytecode: self.bytecode.clone(),
            local_slots: self.local_slots.clone(),
            initial_slots: self.initial_slots.clone(),
        }
    }
}

impl Job {
    pub(crate) fn unused(&self) -> bool {
        self.history.is_empty()
    }

    #[cfg(test)]
    fn call(&mut self, call: Call) -> Result<Arc<[Effect]>> {
        self.call_with_files(call, |_| None)
    }

    #[cfg(test)]
    fn call_with_files(
        &mut self,
        call: Call,
        mut read: impl FnMut(&str) -> Option<Source>,
    ) -> Result<Arc<[Effect]>> {
        self.call_with_host(call, |q, _| match q {
            Query::File(name) => Ok(Reply::File(read(name))),
            _ => Err("unexpected TeX query".into()),
        })
    }

    pub(super) fn call_with_host(
        &mut self,
        call: Call,
        mut read: impl FnMut(&Query, &mut Option<Box<Dialog>>) -> Result<Reply>,
    ) -> Result<Arc<[Effect]>> {
        // Format builds populate large tables through individual Lua calls.
        // Bound their retained memory separately from ordinary jobs.
        let (calls, bytes_limit) = if call.ini && call.bare {
            (524288, 256 * 1024 * 1024)
        } else if call.ini {
            (65536, 64 * 1024 * 1024)
        } else {
            (4096, 16 * 1024 * 1024)
        };
        if call.text.len() > 256 * 1024 || self.history.len() >= calls {
            return Err("Lua input limit exceeded".into());
        }
        let worker = if let Some(worker) = self.worker.take() {
            worker
        } else {
            // The interpreter is thread-local. The engine itself stays Send.
            let (tx, rx) = mpsc::channel();
            let history = self.history.clone();
            let saved = self
                .initial_slots
                .get_or_insert_with(|| Arc::new(self.bytecode.clone()))
                .clone();
            std::thread::Builder::new()
                .name("tex-lua".into())
                .spawn(move || serve(history, saved, rx))
                .map_err(|e| e.to_string())?;
            tx
        };
        // Drop the worker on failure so a partly evaluated chunk cannot
        // change the state observed by the next successful call.
        let (tx, rx) = mpsc::channel();
        worker
            .send((call.clone(), tx))
            .map_err(|_| "Lua worker stopped")?;
        let mut active = Some(Box::new(Dialog {
            rx,
            pending: None,
            inputs: Vec::new(),
            input_size: 0,
            max_bytes: bytes_limit - self.size,
            file_count: 0,
            depth: 0,
        }));
        let result = loop {
            match active.as_mut().unwrap().next()? {
                Step::Done(events) => break events,
                Step::Read(query) => {
                    let data = read(&query, &mut active)?;
                    active.as_mut().unwrap().answer(data)?;
                }
            }
        };
        let Dialog {
            inputs, input_size, ..
        } = *active.unwrap();
        let size = self.size
            + std::mem::size_of::<(Call, Arc<[Effect]>, Reads)>()
            + input_size
            + call.text.len()
            + call.name.len()
            + call.job.len()
            + std::mem::size_of_val(result.as_ref())
            + result
                .iter()
                .map(|e| match e {
                    Effect::Insert(t) => t.size(),
                    Effect::Bytecode(_, Some(t), _) => t.len(),
                    Effect::Macro(name, body, ..) => name.len() + body.len(),
                    #[cfg(feature = "opentype")]
                    Effect::Return(CallbackValue::Native(f)) => f.bytes(),
                    Effect::Text(t, ..)
                    | Effect::Return(CallbackValue::Text(t))
                    | Effect::Log(t, ..)
                    | Effect::Primitive(t, ..)
                    | Effect::Binding(t, ..) => t.len(),
                    _ => 0,
                })
                .sum::<usize>();
        if size > bytes_limit {
            return Err("Lua history limit exceeded".into());
        }
        if result.iter().any(|e| matches!(e, Effect::Bytecode(..))) {
            let mut slots = self.bytecode.clone();
            let mut local = self.local_slots.clone();
            for event in result.iter() {
                if let Effect::Bytecode(id, text, unsaved) = event {
                    if let Some(text) = text {
                        slots.insert(*id, text.clone());
                    } else {
                        slots.remove(id);
                    }
                    if *unsaved {
                        local.insert(*id);
                    } else {
                        local.remove(id);
                    }
                }
            }
            if slots.values().map(|s| s.len()).sum::<usize>() > 16 * 1024 * 1024 {
                return Err("Lua format data limit exceeded".into());
            }
            self.bytecode = slots;
            self.local_slots = local;
        }
        for event in result.iter() {
            if let &Effect::Callback(slot, enabled) = event {
                if enabled {
                    self.callbacks |= slot;
                } else {
                    self.callbacks &= !slot;
                }
            }
        }
        self.size = size;
        self.worker = Some(worker);
        Arc::make_mut(&mut self.history).push((call, result.clone(), inputs.into()));
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(source: &str) -> Call {
        Call {
            text: source.into(),
            slot: None,
            bare: false,
            large_modules: false,
            name: "test".into(),
            job: "test".into(),
            font: 0,
            font_max: 0,
            horizontal: false,
            cat_table: 0,
            ini: true,
            line: 1,
            epoch: 1000000000,
            callback: false,
        }
    }

    fn with_register(job: &mut Job, source: &str, value: i32) -> Arc<[Effect]> {
        job.call_with_host(chunk(source), |q, _| match q {
            Query::Register(12) => Ok(Reply::Code(Some(value))),
            _ => Err("unexpected query".into()),
        })
        .unwrap()
    }

    fn output(job: &mut Job, source: &str, value: i32) -> String {
        let events = with_register(job, source, value);
        let [Effect::Text(text, _, _)] = events.as_ref() else {
            panic!("one text event expected")
        };
        text.clone()
    }

    #[test]
    fn record_growth_after_field_removal_preserves_single_evaluation() {
        let mut job = Job::default();
        let source = r#"
            local calls=0
            local function get(t) calls=calls+1 return t,0 end
            for i=1,50 do
                local t={a=1,b=2,c=3,d=4,e=5,f=6,g=7}
                t.b=nil
                get(t).h=i
                t.i=9
                assert(t.a==1 and t.b==nil and t.h==i and t.i==9)
            end
            local mt={__newindex=function(t,k,v) rawset(t,k,v+1) end}
            local t=setmetatable({},mt)
            get(t).value=10
            assert(t.value==11)
            tex.sprint(calls)
        "#;
        assert_eq!(output(&mut job, source, 0), "51");
    }

    #[test]
    fn replacing_entries_during_traversal_visits_every_key_once() {
        let mut job = Job::default();
        let source = r#"
            local function check(t,walk,n)
                local count=0
                for k,v in walk(t) do
                    assert(type(v)=="number")
                    if v%2==0 then rawset(t,k,{v}) else t[k]={v} end
                    count=count+1
                end
                assert(count==n)
                for _,v in pairs(t) do assert(type(v)=="table") end
            end
            local function by_next(t) return next,t,nil end
            for _,walk in ipairs({pairs,by_next}) do
                for _,n in ipairs({3,7,14,28,56}) do
                    local a,b={},{}
                    for i=1,n do a["tag"..i]=i b[69000+11*i]=i end
                    check(a,walk,n)
                    check(b,walk,n)
                end
            end
            local t={a=1}
            local f,s,k=pairs(t)
            assert(f==next and s==t and k==nil)
            local proxied=setmetatable({},{__pairs=function() return next,t,nil end})
            for k,v in pairs(proxied) do assert(k=="a" and v==1) end
            tex.sprint("ok")
        "#;
        assert_eq!(output(&mut job, source, 0), "ok");
    }

    #[test]
    fn sparse_assignments_and_rawset_preserve_dense_lists() {
        let mut job = Job::default();
        let source = r#"
            for _,key in ipairs({0,-1,101010,1.5,"z"}) do
                for i=1,20 do
                    local a={a=1,b=2,c=3,d=4,e=5,f=6,g=7}
                    a.b=nil
                    a[key]=42
                    assert(a[key]==42 and a.b==nil and a.g==7)
                    local b={a=1,b=2,c=3,d=4,e=5,f=6,g=7}
                    b.b=nil
                    assert(rawset(b,key,42)==b and b[key]==42)
                    for k in pairs(b) do b[k]=nil end
                    assert(next(b)==nil)
                end
            end
            local t={}
            for i=1,128 do t[#t+1]=i end
            for i=128,1,-1 do
                assert(#t==i and t[i]==i)
                rawset(t,i,nil)
            end
            tex.sprint(#t)
        "#;
        assert_eq!(output(&mut job, source, 0), "0");
    }

    #[test]
    fn grammar_construction_is_independent_of_hash_order() {
        let mut job = Job::default();
        let mut call = chunk(
            r#"
            for i=1,128 do
                local rules={"r1"}
                for j=1,48 do rules["r"..j]=lpeg.P("x") end
                assert(lpeg.match(lpeg.P(rules),"x")==2)
            end
        "#,
        );
        call.large_modules = true;
        job.call(call).unwrap();
    }

    #[test]
    fn explicit_collection_resumes_the_call_and_limits_repeat_requests() {
        let mut job = Job::default();
        let code = r#"
            local keep={42}
            assert(collectgarbage("count")>0)
            assert(collectgarbage("collect")==0)
            collectgarbage()
            assert(not pcall(collectgarbage,"stop"))
            tex.sprint(keep[1])
        "#;
        assert_eq!(output(&mut job, code, 0), "42");
        let error = job
            .call(chunk("for i=1,33 do collectgarbage() end"))
            .err()
            .unwrap();
        assert!(error.contains("collection limit"), "{error}");
    }

    #[test]
    fn module_budget_is_replayed_without_exposing_host_resources() {
        let mut job = Job::default();
        job.call(chunk(
            "assert(status.safer_option==1 and status.shell_escape==0)",
        ))
        .unwrap();
        let mut call = chunk(
            r#"
            assert(status.safer_option==0 and status.kpse_used==1)
            assert(status.shell_escape==0 and not os.execute and not io.popen)
            assert(not io.open("../outside.lua","w"))
            os.setenv("CUSTOM","private")
        "#,
        );
        call.large_modules = true;
        job.call(call).unwrap();
        let mut copy = job.clone();
        assert_eq!(
            output(&mut copy, "tex.sprint(os.getenv('CUSTOM'))", 0),
            "private"
        );
    }

    #[test]
    fn larger_lpeg_capture_tables_still_limit_direct_results() {
        let mut job = Job::default();
        let mut call = chunk(
            r#"
            local p=lpeg.C(lpeg.P("a"))^0
            local input=string.rep("a",33000)
            local fields=lpeg.match(lpeg.Ct(p),input)
            assert(#fields==33000 and fields[33000]=="a")
            assert(not pcall(lpeg.match,p,input))
        "#,
        );
        call.large_modules = true;
        call.callback = true;
        job.call(call).unwrap();
    }

    #[test]
    fn replayed_lua_slots_see_the_current_function_table() {
        let mut job = Job::default();
        job.call(chunk(
            "sum=0 lua.get_functions_table()[7]=function(i) sum=sum+i end",
        ))
        .unwrap();
        let mut slot = chunk("");
        slot.slot = Some(7);
        job.call(slot.clone()).unwrap();
        let mut copy = job.clone();
        copy.call(chunk(
            "lua.get_functions_table()[7]=function(i) sum=sum*i end",
        ))
        .unwrap();
        job.call(slot.clone()).unwrap();
        copy.call(slot).unwrap();
        assert_eq!(output(&mut job, "tex.sprint(sum)", 0), "14");
        assert_eq!(output(&mut copy, "tex.sprint(sum)", 0), "49");
    }

    #[test]
    fn replay_includes_nested_slot_results_without_a_live_scanner() {
        let mut job = Job::default();
        let call = chunk(
            r#"
          visits=0
          lua.get_functions_table()[17]=function()
            visits=visits+1
            tex.sprint(token.scan_int()+1)
          end
          result=token.scan_string()"#,
        );
        job.call_with_host(call, |query, _| {
            Ok(match query {
                Query::ScanString => Reply::Invoke(17),
                Query::ScanInteger => Reply::Code(Some(41)),
                Query::Resume(text) => {
                    assert_eq!(text.as_ref(), &[("42".to_string(), false, false)]);
                    Reply::Text(Arc::from(&b"A42B"[..]))
                }
                _ => panic!("unexpected query"),
            })
        })
        .unwrap();
        let mut copy = job.clone();
        assert_eq!(output(&mut copy, "tex.sprint(result..visits)", 0), "A42B1");
    }

    #[test]
    fn snapshot_replays_scanned_arguments_without_consuming_new_input() {
        let mut job = Job::default();
        let call = chunk(
            r#"s=token.scan_string()..token.scan_int() if token.scan_keyword("next") then s=s.."!" end"#,
        );
        job.call_with_host(call, |query, _| {
            Ok(match query {
                Query::ScanString => Reply::Text(Arc::from(&b"value "[..])),
                Query::ScanInteger => Reply::Code(Some(42)),
                Query::ScanKeyword(k) if k == "next" => Reply::Found(true),
                _ => panic!("unexpected query"),
            })
        })
        .unwrap();
        let mut cloned = job.clone();
        assert_eq!(output(&mut cloned, "tex.sprint(s)", 0), "value 42!");
    }

    #[test]
    fn snapshot_replay_uses_original_registers_and_independent_closures() {
        let mut original = Job::default();
        let init = r#"
          local x = tex.count[12]
          function step()
            x = x + tex.count[12]
            tex.sprint(x)
          end
          callback.register("stop_run",function() texio.write_nl(x) end)
        "#;
        with_register(&mut original, init, 7);
        let mut copy = original.clone();
        assert_eq!(output(&mut original, "step()", 1), "8");
        assert_eq!(output(&mut copy, "step()", 4), "11");
        copy.call(chunk(r#"callback.register("stop_run",nil)"#))
            .unwrap();
        assert_eq!(copy.callbacks, 0);
        assert_eq!(original.callbacks, super::super::STOP_RUN);
        let mut second = copy.clone();
        assert_eq!(output(&mut second, "step()", 3), "14");
        assert_eq!(output(&mut original, "step()", 9), "17");
        assert_eq!(output(&mut copy, "step()", 5), "16");
    }

    #[test]
    fn output_limit_discards_partial_events_and_mutations() {
        let mut job = Job::default();
        job.call(chunk("v=42")).unwrap();
        let source = r#"v=7 local s="a" for i=1,16 do s=s..s end for i=1,17 do tex.sprint(s) end"#;
        assert_eq!(
            job.call(chunk(source)).err().as_deref(),
            Some("Lua output limit exceeded")
        );
        assert_eq!(output(&mut job, "tex.sprint(v)", 0), "42");
    }

    #[test]
    fn replay_uses_saved_module_inputs_including_missing_candidates() {
        let mut job = Job::default();
        let mut names = Vec::new();
        job.call_with_files(chunk(r#"m=require("a.b")"#), |name| {
            names.push(name.to_owned());
            (name == "a/b/init.lua").then(|| Source::from(&b"return {x=21}"[..]))
        })
        .unwrap();
        assert_eq!(names, ["a/b.lua", "a/b/init.lua"]);
        let mut copy = job.clone();
        assert_eq!(
            output(&mut copy, r#"tex.sprint(require("a.b").x)"#, 0),
            "21"
        );
        assert_eq!(output(&mut job, "m.x=22 tex.sprint(m.x)", 0), "22");
        assert_eq!(output(&mut copy, "tex.sprint(m.x)", 0), "21");
    }

    #[test]
    fn failed_and_oversized_modules_do_not_poison_future_calls() {
        let mut job = Job::default();
        let load = || chunk(r#"tex.sprint(require("a"))"#);
        let result = job.call_with_files(load(), |_| Some(vec![0; 1024 * 1024 + 1].into()));
        assert_eq!(result.err().as_deref(), Some("Lua source limit exceeded"));
        for text in [
            "return require('a')",
            "not valid lua",
            "part=1 error('oops')",
        ] {
            assert!(
                job.call_with_files(load(), |_| Some(text.as_bytes().into()))
                    .is_err()
            );
        }
        let result = job
            .call_with_files(load(), |_| {
                Some("assert(part==nil) return 42".as_bytes().into())
            })
            .unwrap();
        assert!(matches!(&result[..], [Effect::Text(value,_,_)] if value=="42"));
    }
}
