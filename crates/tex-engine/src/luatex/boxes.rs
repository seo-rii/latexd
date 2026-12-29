//! Box-register queries return a snapshot. Never pass a node address or a
//! reference to the live list to a Lua worker.
use crate::{
    Engine,
    constants::{HLIST_NODE, MAX_REGISTERS, NULL, VLIST_NODE},
};
use piccolo::{Context, Error, Table};

#[derive(Clone)]
pub(super) struct BoxInfo {
    id: i32,
    width: i32,
    height: i32,
    depth: i32,
    shift: i32,
}

impl Engine {
    pub(super) fn lua_box(&self, index: i32) -> Option<BoxInfo> {
        if !(0..MAX_REGISTERS).contains(&index) {
            return None;
        }
        let p = self.box_(index);
        if p == NULL || !matches!(self.type_(p), HLIST_NODE | VLIST_NODE) {
            return None;
        }
        Some(BoxInfo {
            id: self.type_(p),
            width: self.width(p),
            height: self.height(p),
            depth: self.depth(p),
            shift: self.shift_amount(p),
        })
    }
}

impl BoxInfo {
    pub(super) fn table<'gc>(&self, ctx: Context<'gc>) -> Result<Table<'gc>, Error<'gc>> {
        let t = Table::new(&ctx);
        t.set(ctx, "id", self.id)?;
        // LuaTeX 1.17 reports 2 for explicit hboxes and 0 for vboxes.
        // The engine does not track the origin of a packed line separately.
        t.set(ctx, "subtype", if self.id == HLIST_NODE { 2 } else { 0 })?;
        t.set(ctx, "width", self.width)?;
        t.set(ctx, "height", self.height)?;
        t.set(ctx, "depth", self.depth)?;
        t.set(ctx, "shift", self.shift)?;
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Config, Engine, FileKind, Host, HostFile, Program};

    #[test]
    fn getbox_reads_scaled_dimensions_without_retaining_nodes() {
        struct Project;
        impl Host for Project {
            fn read(&mut self, name: &str, _: FileKind) -> Option<HostFile> {
                Some(HostFile {
                    path: name.into(),
                    data: br#"\catcode123=1 \catcode125=2
\setbox21=\hbox to 12pt{\vrule width3pt height4pt depth2pt\hfil}
\setbox22=\vtop{\hrule width7pt height6pt depth1pt}
\directlua{
    assert(tex.getbox(23)==nil)
    assert(not pcall(tex.getbox,-1))
    assert(not pcall(tex.getbox,32768))
    saved=assert(tex.getbox(21))
    assert(saved.id==0 and saved.subtype==2 and saved.shift==0)
    assert(saved.width==786432 and saved.height==262144 and saved.depth==131072)
    local v=assert(tex.getbox(22))
    assert(v.id==1 and v.subtype==0 and v.shift==0)
    assert(v.width==458752 and v.height==393216 and v.depth==65536)
}
\setbox21=\box23
\directlua{assert(tex.getbox(21)==nil and saved.width==786432)}
\end"#
                        .as_slice()
                        .into(),
                })
            }
        }
        let mut engine = Engine::initex(
            Config {
                program: Program::LuaTex,
                ..Config::default()
            },
            Some(Box::new(Project)),
        );
        engine.run("check");
        assert_eq!(
            engine.history,
            0,
            "{}",
            String::from_utf8_lossy(&engine.log_file)
        );
    }
}
