//! Metadata for small, in-memory PDFs. Only URIs registered by this Lua VM
//! can be opened. Neither a host file name nor the PDF bytes survive parsing.
//! Accepts UTF-8, stream-free documents with one classic xref subsection
//! beginning at object zero. No encrypted or incremental PDFs, escaped names
//! or file reads. At most 64 KiB, 128 object slots and 128 opening delimiters
//! per input. Each VM permits 256 parse attempts and 64 successful documents.
//! The URI suffix is a local serial number and is opaque to the caller.
use piccolo::{Callback, CallbackReturn, Lua, Table, UserData, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

const MAX_BYTES: usize = 64 * 1024;
const MAX_OBJECTS: usize = 128;
const MAX_DOCUMENTS: usize = 64;

#[derive(Clone, Copy)]
struct Info {
    version: (u8, u8),
    pages: i32,
    objects: i32,
}

struct Handle(Cell<Option<Info>>);

fn inspect(data: &[u8]) -> Option<Info> {
    // Accept one classic xref table. Exclude object streams, incremental
    // updates and escaped names before invoking the reader. Limit even the
    // total number of container/string delimiters to bound nested input.
    if data.len() > MAX_BYTES || !data.starts_with(b"%PDF-") {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    if text.contains(['#', '\0'])
        || ["stream", "/Prev", "/Encrypt", "/XRefStm"]
            .iter()
            .any(|word| text.contains(word))
        || text.matches(['[', '<', '(']).count() > 128
    {
        return None;
    }
    let (body, tail) = text.rsplit_once("startxref")?;
    let offset = tail
        .split_ascii_whitespace()
        .next()?
        .parse::<usize>()
        .ok()?;
    let xref = body.get(offset..)?.strip_prefix("xref")?;
    let (entries, trailer) = xref.split_once("trailer")?;
    let mut fields = entries.split_ascii_whitespace();
    let start = fields.next()?;
    let count = fields.next()?.parse::<usize>().ok()?;
    if start != "0"
        || !(2..=MAX_OBJECTS + 1).contains(&count)
        || fields.count() != 3 * count
        || trailer.matches("/Size").count() != 1
    {
        return None;
    }
    let size = trailer.split_once("/Size")?.1.trim_start();
    if size
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse::<usize>()
        .ok()?
        != count
    {
        return None;
    }
    let doc = lopdf::Document::load_mem(data).ok()?;
    let (major, minor) = doc.version.split_once('.')?;
    let root = doc
        .catalog()
        .ok()?
        .get(b"Pages")
        .ok()?
        .as_reference()
        .ok()?;
    let mut seen = BTreeSet::new();
    let mut todo = vec![root];
    let mut pages = 0;
    while let Some(id) = todo.pop() {
        if !seen.insert(id) || seen.len() > MAX_OBJECTS {
            return None;
        }
        let node = doc.objects.get(&id)?.as_dict().ok()?;
        match node.get(b"Type").ok()?.as_name().ok()? {
            b"Page" => pages += 1,
            b"Pages" => {
                let kids = node.get(b"Kids").ok()?.as_array().ok()?;
                if seen.len() + todo.len() + kids.len() > MAX_OBJECTS {
                    return None;
                }
                for kid in kids {
                    todo.push(kid.as_reference().ok()?);
                }
            }
            _ => return None,
        }
    }
    Some(Info {
        version: (major.parse().ok()?, minor.parse().ok()?),
        pages,
        objects: doc.objects.len() as i32,
    })
}

pub(super) fn install(lua: &mut Lua) {
    lua.enter(|ctx| {
        let module = Table::new(&ctx);
        let documents = Rc::new(RefCell::new(BTreeMap::<String, Info>::new()));
        let registry = documents.clone();
        let attempts = Cell::new(0);
        let new = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
            let args = (stack.get(0), stack.get(1).to_integer(), stack.get(2));
            stack.clear();
            if let (Value::String(data), Some(length), Value::String(name)) = args
                && let Ok(length) = usize::try_from(length)
                && length <= MAX_BYTES
                && let Some(data) = data.as_bytes().get(..length)
                && name.len() <= 128
                && let Ok(name) = std::str::from_utf8(name.as_bytes())
                && attempts.get() < 256
                && registry.borrow().len() < MAX_DOCUMENTS
            {
                attempts.set(attempts.get() + 1);
                exec.fuel().consume(1024 + length as i32);
                if let Some(info) = inspect(data) {
                    let mut docs = registry.borrow_mut();
                    let uri = format!("data:application/pdf,{name}{:016x}", docs.len() + 1);
                    stack.replace(ctx, ctx.intern(uri.as_bytes()));
                    docs.insert(uri, info);
                }
            }
            Ok(CallbackReturn::Return)
        });
        module.set(ctx, "new", new).expect("static key");
        let open = Callback::from_fn(&ctx, move |ctx, _, mut stack| {
            let arg = stack.get(0);
            stack.clear();
            if let Value::String(uri) = arg
                && uri.len() <= 192
                && let Ok(key) = std::str::from_utf8(uri.as_bytes())
                && let Some(&info) = documents.borrow().get(key)
            {
                stack.replace(
                    ctx,
                    UserData::new_static(&ctx, Handle(Cell::new(Some(info)))),
                );
            }
            Ok(CallbackReturn::Return)
        });
        module.set(ctx, "open", open).expect("static key");
        for key in [
            "type",
            "getversion",
            "getstatus",
            "getnofpages",
            "getnofobjects",
            "close",
        ] {
            let query = Callback::from_fn(&ctx, move |ctx, _, mut stack| {
                let arg = stack.get(0);
                stack.clear();
                if let Value::UserData(value) = arg
                    && let Ok(handle) = value.downcast_static::<Handle>()
                    && let Some(info) = handle.0.get()
                {
                    match key {
                        "type" => stack.replace(ctx, "pdfe"),
                        "getversion" => stack.replace(ctx, info.version),
                        "getstatus" => stack.replace(ctx, 0),
                        "getnofpages" => stack.replace(ctx, info.pages),
                        "getnofobjects" => stack.replace(ctx, info.objects),
                        _ => handle.0.set(None),
                    }
                }
                Ok(CallbackReturn::Return)
            });
            module.set(ctx, key, query).expect("static key");
        }
        ctx.set_global("pdfe", module).expect("static key");
        if let Value::Table(package) = ctx.get_global("package")
            && let Value::Table(loaded) = package.get(ctx, "loaded")
        {
            loaded.set(ctx, "pdfe", module).expect("static key");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use piccolo::{Closure, Executor};
    use std::fmt::Write;

    fn fixture() -> String {
        let mut pdf = String::from("%PDF-1.4\n");
        let mut xref = String::from("xref\n0 5\n0000000000 65535 f \n");
        for (i, obj) in [
            "/Type /Catalog /Pages 2 0 R",
            "/Type /Pages /Kids [3 0 R 4 0 R] /Count 2",
            "/Type /Page /Parent 2 0 R /MediaBox [0 0 12 12]",
            "/Type /Page /Parent 2 0 R /MediaBox [0 0 12 12]",
        ]
        .iter()
        .enumerate()
        {
            writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
            writeln!(pdf, "{} 0 obj\n<< {obj} >>\nendobj", i + 1).unwrap();
        }
        let start = pdf.len();
        writeln!(
            pdf,
            "{xref}trailer\n<< /Root 1 0 R /Size 5 >>\nstartxref\n{start}\n%%EOF"
        )
        .unwrap();
        pdf
    }

    fn run(source: &str) {
        let mut lua = Lua::core();
        lua.enter(|ctx| {
            let package = Table::new(&ctx);
            package.set(ctx, "loaded", Table::new(&ctx)).unwrap();
            ctx.set_global("package", package).unwrap();
            ctx.set_global("pdf", ctx.intern(fixture().as_bytes()))
                .unwrap();
        });
        install(&mut lua);
        let exec = lua.enter(|ctx| {
            let closure = Closure::load(ctx, None, source.as_bytes()).unwrap();
            ctx.stash(Executor::start(ctx, closure.into(), ()))
        });
        lua.execute::<()>(&exec).unwrap();
    }

    #[test]
    fn metadata_and_independent_close() {
        run(r##"
            local p = pdfe
            assert(package.loaded.pdfe == p)
            local key = p.new(pdf .. "extra", #pdf, "test")
            assert(type(key) == "string" and string.sub(key,1,25) == "data:application/pdf,test")
            local a,b = p.open(key), p.open(key)
            assert(type(a) == "userdata" and p.type(a) == "pdfe")
            assert(p.getstatus(a) == 0 and p.getnofpages(a) == 2 and p.getnofobjects(a) == 4)
            local major,minor = p.getversion(a)
            assert(major == 1 and minor == 4)
            assert(select("#", p.close(a)) == 0)
            assert(p.getstatus(a) == nil and p.getnofpages(a) == nil)
            assert(p.getnofpages(b) == 2 and p.getstatus(b) == 0)
            p.close(b)
        "##);
    }

    #[test]
    fn only_issued_uris_open_and_registrations_are_bounded() {
        run(r#"
            local p = pdfe
            assert(p.open("test.pdf") == nil and p.open("data:application/pdf,test") == nil)
            assert(p.new(pdf, #pdf+1, "test") == nil and p.new(pdf, -1, "test") == nil)
            assert(p.new("junk", 4, "test") == nil and p.getstatus({}) == nil)
            for i=1,64 do assert(type(p.new(pdf, #pdf, "a")) == "string") end
            assert(p.new(pdf, #pdf, "test") == nil)
        "#);
    }

    #[test]
    fn bounded_page_tree_and_reader_input() {
        let pdf = fixture();
        for invalid in [
            pdf.replace("3 0 R 4 0 R", "2 0 R 4 0 R"),
            pdf.replace("3 0 R 4 0 R", "3 0 R 3 0 R"),
            pdf.replace("/Size 5", "/Size 9"),
            pdf.replace("xref\n0 5", "xref\n0 99999999"),
            format!("{pdf}{}", "[".repeat(129)),
            format!("{pdf}{}", " ".repeat(MAX_BYTES)),
            format!("{pdf}stream"),
        ] {
            assert!(inspect(invalid.as_bytes()).is_none());
        }
    }
}
