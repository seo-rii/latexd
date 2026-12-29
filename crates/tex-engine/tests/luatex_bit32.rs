#![cfg(feature = "luatex")]
//! Exercise the installed library through the same INITEX job as Lua packages.
use tex_engine::{Config, Engine, FileKind, Host, HostFile, Program};

#[test]
fn bit32_uses_unsigned_words_and_checks_shift_and_field_bounds() {
    struct Files;
    impl Host for Files {
        fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
            assert_eq!(kind, FileKind::Tex);
            let input = br#"\catcode123=1 \catcode125=2
\directlua{
    local b=assert(bit32)
    assert(require("bit32")==b)
    assert(b.band()==4294967295 and b.bor()==0 and b.bxor()==0)
    assert(b.btest() and b.btest(7,3,2) and not b.btest(6,1))
    assert(b.band(-1,4294967299,6)==2 and b.bor(2,1,5)==7)
    assert(b.bxor(13,7,1)==11 and b.bnot(0)==4294967295)
    assert(b.band("0xff","-3",2.0)==0)
    assert(b.lshift(-1,1)==4294967294 and b.lshift(-1,-1)==2147483647)
    assert(b.rshift(1,-31)==2147483648 and b.rshift(-1,32)==0)
    assert(b.arshift(2147483648,1)==3221225472 and b.arshift(-1,99)==4294967295)
    assert(b.arshift(-1,-2)==4294967292 and b.arshift(1,33)==0)
    assert(b.lshift(1,math.mininteger)==0 and b.rshift(-1,math.mininteger)==0)
    assert(b.lrotate(2147483648,33)==1 and b.rrotate(1,1)==2147483648)
    assert(b.lrotate(1,-1)==2147483648 and b.rrotate(123,64)==123)
    assert(b.extract(-1,0,32)==4294967295 and b.extract(8,3)==1)
    assert(b.replace(255,0,2,3)==227 and b.replace(0,5,31)==2147483648)
    assert(b.replace(0,-1,0,32)==4294967295 and b.replace(0,7,1,2)==6)
    assert(not pcall(b.band,0,nil) and not pcall(b.bnot,1.5))
    assert(not pcall(b.bor,2^63) and not pcall(b.lshift,1))
    assert(not pcall(b.extract,0,-1) and not pcall(b.extract,1,0,0))
    assert(not pcall(b.replace,0,1,31,2) and not pcall(b.replace,0,0,4294967296,1))
}
\end"#;
            Some(HostFile {
                path: name.into(),
                data: input.as_slice().into(),
            })
        }
    }
    let mut engine = Engine::initex(
        Config {
            program: Program::LuaTex,
            ..Config::default()
        },
        Some(Box::new(Files)),
    );
    engine.run("check");
    assert_eq!(
        engine.history,
        0,
        "{}",
        String::from_utf8_lossy(&engine.log_file)
    );
}
