//! The worker requests Lua and TeX data files from TeX and replays the original bytes.
use super::inputs::{Query, Reply};
use super::runtime::{Effect, Result};
use piccolo::{Callback, CallbackReturn, Lua, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, mpsc},
};

pub(super) type Source = Arc<[u8]>;
pub(super) type Reads = Arc<[(Query, Reply)]>;
pub(super) enum Response {
    Read(Query, mpsc::SyncSender<Reply>),
    Done(Result<Arc<[Effect]>>),
}
pub(super) enum Files {
    Live(mpsc::Sender<Response>),
    Replay(BTreeMap<Query, Vec<Reply>>, bool),
}
impl Files {
    // Lua tables can iterate in a different order on another worker. Replay
    // each individual query in order and check the full set of inputs.
    pub(super) fn replay(reads: &Reads) -> Self {
        let mut values = BTreeMap::<Query, Vec<Reply>>::new();
        for (query, reply) in reads.iter().rev() {
            values.entry(query.clone()).or_default().push(reply.clone());
        }
        Self::Replay(values, false)
    }

    fn read(&mut self, name: &str) -> Result<Option<Source>> {
        match self.query(Query::File(name.into()))? {
            Reply::File(data) => Ok(data),
            _ => Err("unexpected TeX reply".into()),
        }
    }
    fn query(&mut self, name: Query) -> Result<Reply> {
        match self {
            Self::Live(tx) => {
                let (answer, rx) = mpsc::sync_channel(1);
                tx.send(Response::Read(name, answer))
                    .map_err(|_| "Lua file channel closed")?;
                rx.recv().map_err(|_| "Lua file channel closed".into())
            }
            Self::Replay(reads, invalid) => {
                reads.get_mut(&name).and_then(Vec::pop).ok_or_else(|| {
                    *invalid = true;
                    "Lua replay changed its inputs".into()
                })
            }
        }
    }
}

fn valid_component(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// All reads use logical TeX names. A single leading "./" is normalized
// before lookup, so it cannot create a second cache entry.
fn relative_path(name: &str) -> Option<&str> {
    let path = name.strip_prefix("./").unwrap_or(name);
    (name.len() <= 240
        && path
            .split('/')
            .all(|part| part.split('.').all(valid_component)))
    .then_some(path)
}

pub(super) fn data_path(name: &str) -> Result<String> {
    // Text and metric inputs are data only. Do not extend the Lua compiler's
    // list of allowed suffixes when a new data format is added.
    let allowed = relative_path(name).filter(|path| {
        // Even with a suffix, Windows treats these as devices rather than files.
        let device = path.split('/').any(|part| {
            let base = part
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            matches!(base.as_str(), "NUL" | "CON" | "AUX" | "PRN")
                || matches!(
                    base.as_bytes(),
                    [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
                )
        });
        !device
            && matches!(
                path.rsplit_once('.').map(|(_, ext)| ext),
                Some(
                    "txt"
                        | "ltx"
                        | "tex"
                        | "sty"
                        | "cls"
                        | "cfg"
                        | "def"
                        | "fd"
                        | "dat"
                        | "ini"
                        | "ltd"
                        | "clo"
                        | "enc"
                        | "map"
                        | "tfm"
                        | "dtx"
                        | "ldf"
                        | "dfu"
                        | "cld"
                        | "lua"
                        | "aux"
                        | "bib"
                )
            )
    });
    allowed
        .map(str::to_owned)
        .ok_or_else(|| "invalid TeX data name".into())
}

fn resolve(name: &str, module: bool) -> Result<String> {
    if name.is_empty() || name.len() > 240 {
        return Err("invalid Lua source name".into());
    }
    if module {
        // TeX also accepts require("file.lua"). The extension is not
        // another component of a dotted module name.
        let name = name.strip_suffix(".lua").unwrap_or(name);
        if name.split('.').all(valid_component) {
            return Ok(format!("{}.lua", name.replace('.', "/")));
        }
    } else if let Some(path) = relative_path(name).filter(|path| path.ends_with(".lua")) {
        return Ok(path.into());
    }
    Err(format!("invalid Lua source name '{name}'"))
}

struct Invocation {
    files: Files,
    // A lookup, metadata request and open often refer to the same large
    // input. Keep one read record, including for absent files. Subsequent
    // invocations must see changes such as a newly written auxiliary file.
    data: BTreeMap<String, Option<Source>>,
}

#[derive(Default, Clone)]
pub(super) struct Loader(Rc<RefCell<Option<Invocation>>>);
impl Loader {
    pub(super) fn lookup(&self, query: Query) -> Result<Reply> {
        self.0
            .borrow_mut()
            .as_mut()
            .ok_or("no active TeX host")?
            .files
            .query(query)
    }
    pub(super) fn begin(&self, files: Files) {
        self.0.replace(Some(Invocation {
            files,
            data: BTreeMap::new(),
        }));
    }
    pub(super) fn finish(&self) -> Result<()> {
        if let Some(Files::Replay(reads, invalid)) = self.0.take().map(|state| state.files)
            && (invalid || reads.values().any(|values| !values.is_empty()))
        {
            return Err("Lua replay changed its inputs".into());
        }
        Ok(())
    }
    fn load(&self, request: &str, mode: i64) -> Result<(String, Source)> {
        let mut active = self.0.borrow_mut();
        let state = active.as_mut().ok_or("no active TeX host")?;
        if matches!(mode, 5 | 6) {
            // Mode 6 is a read, never a search for source code. The
            // engine checks the job option, file kind, size and format.
            let path = match data_path(request) {
                Ok(path) => path,
                #[cfg(feature = "opentype")]
                Err(e) if mode == 6 => super::fontloader::logical_name(request)
                    .ok_or(e)?
                    .to_owned(),
                Err(e) => return Err(e),
            };
            let data = match state.data.get(&path) {
                Some(entry) => entry.clone(),
                None => {
                    let entry = state.files.read(&path)?;
                    state.data.insert(path.clone(), entry.clone());
                    entry
                }
            };
            return data
                .map(|bytes| (path, bytes))
                .ok_or_else(|| format!("TeX data '{request}' not found"));
        }
        let path = resolve(request, mode == 1)?;
        let files = &mut state.files;
        if let Some(data) = files.read(&path)? {
            return Ok((path, data));
        }
        if mode == 1 {
            let init = format!("{}/init.lua", path.trim_end_matches(".lua"));
            if let Some(data) = files.read(&init)? {
                return Ok((init, data));
            }
        }
        Err(format!("Lua source '{request}' not found"))
    }

    // Modes 1..=4 are restricted to Lua sources (require, find, compile, read).
    // Modes 5 and 6 only find and read TeX data and never compile it.
    pub(super) fn install(&self, lua: &mut Lua) {
        let loader = self.clone();
        lua.enter(|ctx| {
            let load = Callback::from_fn(&ctx, move |ctx, _, mut stack| {
                let mode = stack.get(1);
                let result = match (stack.get(0), mode) {
                    (Value::String(name), Value::Integer(m @ 1..=6)) => {
                        loader.load(&name.to_str_lossy(), m)
                    }
                    _ => Err("expected a Lua source name".into()),
                };
                stack.clear();
                let result = result.and_then(|(path, data)| {
                    if matches!(mode, Value::Integer(4)) {
                        stack.push_back(Value::String(ctx.intern(file_source(&data))));
                    } else if matches!(mode, Value::Integer(6)) {
                        stack.push_back(Value::String(ctx.intern(&data)));
                    } else if matches!(mode, Value::Integer(2 | 5)) {
                        stack.push_back(Value::String(ctx.intern(path.as_bytes())));
                    } else {
                        let f = super::methods::load(ctx, &path, file_source(&data))
                            .map_err(|e| format!("{path}: {e}"))?;
                        stack.push_back(Value::Function(f.into()));
                        stack.push_back(Value::String(ctx.intern(path.as_bytes())));
                    }
                    Ok(())
                });
                if let Err(message) = result {
                    stack.push_back(Value::Nil);
                    stack.push_back(Value::String(ctx.intern(message.as_bytes())));
                }
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_source", load).expect("static key");
        });
    }
}

// Lua's file loader ignores an optional UTF-8 signature and an
// interpreter directive. Keep the newline for line numbers and leave
// raw reads, input tracking and ordinary in-memory chunks unchanged.
fn file_source(bytes: &[u8]) -> &[u8] {
    let data = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if data.starts_with(b"#") {
        let end = data.iter().position(|&b| b == b'\n').unwrap_or(data.len());
        &data[end..]
    } else {
        data
    }
}

#[test]
fn file_directives_and_signatures_do_not_enter_the_lua_parser() {
    assert_eq!(file_source(b"\xef\xbb\xbf#!lua\nreturn 1"), b"\nreturn 1");
    assert_eq!(file_source(b"#!lua"), b"");
    assert_eq!(file_source(b"\xef\xbb\xbfreturn 2"), b"return 2");
    assert_eq!(file_source(b"\n#text"), b"\n#text");
}

#[cfg(test)]
mod tests {
    use super::{data_path, resolve};
    #[test]
    fn file_and_module_names_are_local_and_unambiguous() {
        assert_eq!(resolve("a.b-c.lua", true).unwrap(), "a/b-c.lua");
        assert_eq!(resolve("file.lua", true).unwrap(), "file.lua");
        assert_eq!(resolve("a.b-c", true).unwrap(), "a/b-c.lua");
        assert_eq!(resolve("./a/b.data.lua", false).unwrap(), "a/b.data.lua");
        for name in [
            "", "../a.lua", "/a.lua", "a//b.lua", "a..b", "a\\b.lua", "z:", "a\0",
        ] {
            assert!(resolve(name, true).is_err());
            assert!(resolve(name, false).is_err());
        }
        assert!(resolve("foo.tex", false).is_err());
    }

    #[test]
    fn data_inputs_reject_device_names_and_nonlocal_or_ambiguous_paths() {
        for name in [
            "a.tex",
            "a.aux",
            "./dir/CaseFolding.txt",
            "font.1.tfm",
            "b.lua",
        ] {
            assert_eq!(data_path(name).unwrap(), name.trim_start_matches("./"));
        }
        for name in [
            "",
            "a",
            "a.zip",
            "a/../b.tex",
            "a//b.tex",
            "a/./b.tex",
            "././a.tex",
            "a..b.tex",
            "a/.x.tex",
            "a.lua.",
            "a\0b.tex",
            "//share/a.tex",
            "C:/data.txt",
            r"d:\a.txt",
            "a:l.txt",
            "a.txt/COM1.tex",
            "cOn.data.txt",
            "lpt3/a.lua",
            "nul.txt",
        ] {
            assert!(data_path(name).is_err(), "{name:?}");
        }
        assert!(data_path(&format!("{}.txt", "a".repeat(237))).is_err());
    }

    #[test]
    fn replay_shares_hits_and_misses_within_each_invocation_only() {
        use super::{Files, Loader, Query, Reads, Reply};
        let loader = Loader::default();
        for value in [None, Some(&b"first"[..]), Some(&b"second"[..])] {
            let reads: Reads = vec![(
                Query::File("example.txt".into()),
                Reply::File(value.map(Into::into)),
            )]
            .into();
            loader.begin(Files::replay(&reads));
            assert_eq!(loader.load("./example.txt", 5).is_ok(), value.is_some());
            assert_eq!(
                loader
                    .load("example.txt", 6)
                    .ok()
                    .map(|(_, bytes)| bytes)
                    .as_deref(),
                value
            );
            assert!(loader.load("example.txt", 3).is_err());
            loader.finish().unwrap();
        }
    }

    #[test]
    fn replay_allows_reordered_queries_but_rejects_different_inputs() {
        use super::{Files, Loader, Query, Reads, Reply};
        let reads: Reads = vec![
            (Query::CatCode(0, 65), Reply::Code(Some(11))),
            (Query::CatCode(0, 64), Reply::Code(Some(12))),
            (Query::CatCode(0, 65), Reply::Code(Some(11))),
        ]
        .into();
        let loader = Loader::default();
        for order in [
            &[64, 65, 65][..],
            &[65, 64],
            &[64, 65, 65, 65],
            &[65, 64, 66],
        ] {
            loader.begin(Files::replay(&reads));
            for &ch in order {
                let _ = loader.lookup(Query::CatCode(0, ch));
            }
            assert_eq!(loader.finish().is_ok(), order == [64, 65, 65]);
        }
    }
}
