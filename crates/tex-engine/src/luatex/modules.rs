//! The worker requests Lua files from TeX and replays the original bytes.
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
fn resolve(name: &str, module: bool) -> Result<String> {
    if name.is_empty() || name.len() > 240 {
        return Err("invalid Lua source name".into());
    }
    if module {
        if name.split('.').all(valid_component) {
            return Ok(format!("{}.lua", name.replace('.', "/")));
        }
    } else {
        let path = name.strip_prefix("./").unwrap_or(name);
        if path.ends_with(".lua")
            && path
                .split('/')
                .all(|part| part.split('.').all(valid_component))
        {
            return Ok(path.into());
        }
    }
    Err(format!("invalid Lua source name '{name}'"))
}

#[derive(Default, Clone)]
pub(super) struct Loader(Rc<RefCell<Option<Files>>>);
impl Loader {
    pub(super) fn lookup(&self, query: Query) -> Result<Reply> {
        self.0
            .borrow_mut()
            .as_mut()
            .ok_or("no active TeX host")?
            .query(query)
    }
    pub(super) fn begin(&self, files: Files) {
        self.0.replace(Some(files));
    }
    pub(super) fn finish(&self) -> Result<()> {
        if let Some(Files::Replay(reads, invalid)) = self.0.take()
            && (invalid || reads.values().any(|values| !values.is_empty()))
        {
            return Err("Lua replay changed its inputs".into());
        }
        Ok(())
    }
    fn load(&self, request: &str, mode: i64) -> Result<(String, Source)> {
        let path = resolve(request, mode == 1)?;
        let mut active = self.0.borrow_mut();
        let files = active.as_mut().ok_or("no active TeX host")?;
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

    // mode 1: require by module name, 2: find a file, 3: compile, 4: read bytes.
    pub(super) fn install(&self, lua: &mut Lua) {
        let loader = self.clone();
        self.install_queries(lua);
        lua.enter(|ctx| {
            let load = Callback::from_fn(&ctx, move |ctx, _, mut stack| {
                let mode = stack.get(1);
                let result = match (stack.get(0), mode) {
                    (Value::String(name), Value::Integer(m @ 1..=4)) => {
                        loader.load(&name.to_str_lossy(), m)
                    }
                    _ => Err("expected a Lua source name".into()),
                };
                stack.clear();
                let result = result.and_then(|(path, data)| {
                    if matches!(mode, Value::Integer(4)) {
                        stack.push_back(Value::String(ctx.intern(&data)));
                    } else if matches!(mode, Value::Integer(2)) {
                        stack.push_back(Value::String(ctx.intern(path.as_bytes())));
                    } else {
                        let f = super::methods::load(ctx, &path, data.as_ref())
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

#[cfg(test)]
mod tests {
    use super::resolve;
    #[test]
    fn file_and_module_names_are_local_and_unambiguous() {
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
