//! Queries about TeX's input state made during a Lua invocation. The worker
//! receives values, never references into a live engine or another snapshot.
use super::modules::Source;
use super::runtime::Result;
use crate::{Engine, FileKind, constants::*};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum InputToken {
    Character(i32, i32),
    Control(String),
}

impl InputToken {
    pub(super) fn size(&self) -> usize {
        match self {
            Self::Character(..) => 0,
            Self::Control(name) => name.len(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Query {
    Insert(Arc<[InputToken]>),
    File(String),
    Token(String),
    Parameter(String),
    ReadTfm(String, i32),
    Names,
    CatCode(i32, i32),
    ScanString,
    Resume(Arc<[(String, bool, bool)]>),
    ScanInteger,
    ScanToken(bool),
    Register(i32),
    Box(i32),
    Font(i32),
    Glyph(i32, i32),
    CharacterCodes(i32),
    #[cfg(feature = "opentype")]
    FontFile(String),
    ScanKeyword(String),
}

#[derive(Clone)]
pub(super) enum Reply {
    File(Option<Source>),
    Token(Token),
    Box(Option<super::boxes::BoxInfo>),
    Font(Option<Arc<super::font::FontInfo>>),
    Metrics(Option<Arc<super::font::Metrics>>),
    Glyph(Option<super::font::Glyph>),
    CharacterCodes(Arc<[i32]>),
    #[cfg(feature = "opentype")]
    FontFile(Arc<super::fontloader::Report>),
    Names(Arc<[String]>),
    Code(Option<i32>),
    Text(Arc<[u8]>),
    Found(bool),
    Invoke(i32),
    Character(i32, i32),
}

impl Reply {
    pub(super) fn size(&self) -> usize {
        match self {
            Self::File(data) => data.as_ref().map_or(0, |bytes| bytes.len()),
            Self::Text(text) => text.len(),
            Self::Font(Some(font)) => font.size(),
            Self::Metrics(Some(tfm)) => tfm.size(),
            Self::Glyph(Some(glyph)) => glyph.size(),
            Self::CharacterCodes(codes) => std::mem::size_of_val(&**codes),
            #[cfg(feature = "opentype")]
            Self::FontFile(report) => report.bytes,
            Self::Names(names) => {
                std::mem::size_of_val(&**names) + names.iter().map(String::len).sum::<usize>()
            }
            _ => 0,
        }
    }
}

#[derive(Clone)]
pub(super) struct Token {
    pub name: &'static str,
    pub command: i32,
    pub mode: i32,
    pub index: Option<i32>,
}

impl Token {
    fn new(name: &'static str, command: i32, mode: i32, index: Option<i32>) -> Self {
        Self {
            name,
            command,
            mode,
            index,
        }
    }
}

impl Engine {
    // Unbraced arguments end before the first non-character token or space.
    // A braced argument is a balanced, expanded general text.
    fn lua_scan_string(&mut self) -> crate::state::R<Arc<[u8]>> {
        loop {
            self.get_x_token()?;
            if self.cur_cmd != SPACER {
                break;
            }
        }
        if self.cur_cmd == LEFT_BRACE {
            self.back_input()?;
            return self.scan_pdf_text();
        }
        let mut text = String::new();
        while self.cur_cs == 0 && matches!(self.cur_cmd, LETTER | OTHER_CHAR) {
            let c = char::from_u32(self.cur_chr as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
            text.push(c);
            if text.len() > 1024 * 1024 {
                return self.overflow("Lua string size", 1024 * 1024);
            }
            self.get_x_token()?;
        }
        self.back_input()?;
        Ok(text.into_bytes().into())
    }

    fn lua_next_token(&mut self, expanded: bool) -> crate::state::R<Reply> {
        use crate::hash::CsCharacter;
        if expanded {
            self.get_x_token()?;
        } else {
            self.get_token()?;
        }
        let cs = self.cur_cs;
        if cs == 0 {
            let cmd = if self.cur_cmd == CHAR_GIVEN {
                82
            } else {
                self.cur_cmd
            };
            return Ok(Reply::Character(cmd, self.cur_chr));
        }
        let name = match self.character_of(cs) {
            Some(CsCharacter::Active(c) | CsCharacter::Single(c)) => char::from_u32(c as u32)
                .unwrap_or(char::REPLACEMENT_CHARACTER)
                .to_string()
                .into_bytes(),
            None if cs == NULL_CS => Vec::new(),
            None => self.str_bytes(self.cs_text(cs)).to_vec(),
        };
        Ok(Reply::Text(name.into()))
    }

    pub(super) fn lua_query(
        &mut self,
        q: &Query,
        halt: &mut Option<crate::state::Halt>,
    ) -> Result<Reply> {
        Ok(match q {
            Query::Insert(tokens) => {
                self.lua_insert_tokens(tokens.iter()).map_err(|e| {
                    *halt = Some(e);
                    "TeX token insertion failed"
                })?;
                Reply::Found(true)
            }
            #[cfg(feature = "opentype")]
            Query::File(name) if super::fontloader::logical_name(name).is_some() => {
                Reply::File(self.lua_font_bytes(name))
            }
            Query::File(name) => {
                let kind = if name.ends_with(".tfm") {
                    FileKind::Tfm
                } else {
                    FileKind::Tex
                };
                Reply::File(self.host_file(name, kind).map(|f| f.data))
            }
            Query::ReadTfm(path, size) => Reply::Metrics(self.lua_tfm(path, *size)),
            Query::Parameter(name) => {
                // LuaTeX consults primitive names, even after a local
                // redefinition. Count and dimension aliases aren't parameters.
                match crate::primitives::meanings(self.config.program)
                    .get(name.as_bytes())
                    .copied()
                {
                    Some((ASSIGN_INT, p)) if (INT_BASE..COUNT_BASE).contains(&p) => {
                        Reply::Code(Some(self.equiv(p)))
                    }
                    Some((ASSIGN_DIMEN, p)) if (DIMEN_BASE..SCALED_BASE).contains(&p) => {
                        Reply::Code(Some(self.equiv(p)))
                    }
                    Some(_) => Reply::Code(None),
                    None => Reply::Text(name.as_bytes().into()),
                }
            }
            Query::Names => {
                let mut names = Vec::new();
                let mut size = 0;
                for place in HASH_BASE..self.hash_used {
                    let bytes = self.str_bytes(self.cs_text(place));
                    if let Ok(name) = std::str::from_utf8(bytes) {
                        size += name.len() + std::mem::size_of::<String>();
                        if size > 8 * 1024 * 1024 {
                            return Err("Lua name table limit exceeded".into());
                        }
                        names.push(name.to_owned());
                    }
                }
                Reply::Names(names.into())
            }
            Query::Register(key) => {
                Reply::Code(Some(self.register_value(super::register_address(*key))))
            }
            Query::CatCode(table, ch) => Reply::Code(self.lua_cat_code(*table, *ch)),
            Query::Token(name) => Reply::Token(self.lua_token(name)),
            Query::Box(n) => Reply::Box(self.lua_box(*n)),
            Query::Font(id) => Reply::Font(self.lua_font(*id)?.map(Arc::new)),
            Query::Glyph(id, code) => Reply::Glyph(self.lua_glyph(*id, *code)),
            Query::CharacterCodes(id) => Reply::CharacterCodes(self.lua_character_codes(*id)?),
            #[cfg(feature = "opentype")]
            Query::FontFile(name) => Reply::FontFile(self.lua_fontloader_info(name)),
            Query::Resume(_) => return Err("no suspended TeX scan".into()),
            Query::ScanString
            | Query::ScanInteger
            | Query::ScanKeyword(_)
            | Query::ScanToken(_) => {
                // Preserve the outer definition (possibly an edef) and source
                // location, but deliberately advance the real input stream.
                let outer = (
                    self.scanner_status,
                    self.warning_index,
                    self.def_ref,
                    self.cur_org,
                );
                let answer = match q {
                    Query::ScanToken(expanded) => self.lua_next_token(*expanded),
                    Query::ScanInteger => self.scan_int().map(|_| Reply::Code(Some(self.cur_val))),
                    Query::ScanKeyword(word) => self.scan_keyword(word).map(Reply::Found),
                    _ => self.lua_scan_string().map(Reply::Text),
                };
                (
                    self.scanner_status,
                    self.warning_index,
                    self.def_ref,
                    self.cur_org,
                ) = outer;
                answer.map_err(|e| {
                    *halt = Some(e);
                    "TeX scanner stopped"
                })?
            }
        })
    }

    fn lua_token(&self, name: &str) -> Token {
        let Some(place) = self.lua_find_control_sequence(name.as_bytes()) else {
            return Token::new("undefined_cs", 133, 0, Some(0));
        };
        let cmd = self.eq_type(place);
        let v = self.equiv(place);
        // Command codes and register offsets observed in LuaTeX 1.17.
        let reg = |name, cmd, base, offset| {
            let index = v - base;
            Token::new(name, cmd, index + offset, Some(index))
        };
        let simple = |name, cmd, mode| Token::new(name, cmd, mode, Some(mode));
        match cmd {
            UNDEFINED_CS => simple("undefined_cs", 133, 0),
            RELAX => Token::new("relax", 0, 1114112, None),
            ASSIGN_INT if v >= super::attributes::BASE => {
                reg("assign_attr", 89, super::attributes::BASE, 398994)
            }
            ASSIGN_INT if (COUNT_BASE..DEL_CODE_BASE).contains(&v) => {
                reg("assign_int", 88, COUNT_BASE, 333458)
            }
            ASSIGN_DIMEN if v >= SCALED_BASE => reg("assign_dimen", 90, SCALED_BASE, 464569),
            ASSIGN_TOKS if v >= TOKS_BASE => reg("assign_toks", 87, TOKS_BASE, 202200),
            ASSIGN_GLUE if v >= SKIP_BASE => reg("assign_glue", 91, SKIP_BASE, 71107),
            ASSIGN_MU_GLUE if v >= MU_SKIP_BASE => reg("assign_mu_glue", 92, MU_SKIP_BASE, 136643),
            CHAR_GIVEN => simple("char_given", 82, v),
            MATH_GIVEN => simple("math_given", 83, v),
            SET_FONT => simple("set_font", 109, v),
            CALL..=LONG_OUTER_CALL => Token::new(
                match cmd {
                    CALL => "call",
                    LONG_CALL => "long_call",
                    OUTER_CALL => "outer_call",
                    _ => "long_outer_call",
                },
                147 + cmd - CALL,
                v,
                Some(v),
            ),
            LET => simple("let", 121, if name == "let" { 1 } else { 0 }),
            REGISTER => simple(
                "register",
                111,
                if v == super::attributes::REGISTER_CODE {
                    1
                } else if v == INT_VAL {
                    0
                } else {
                    v + 1
                },
            ),
            TOKS_REGISTER => simple("toks_register", 86, 0),
            ASSIGN_INT if v == super::catcodes::SELECT => {
                Token::new("assign_int", 88, 333348, None)
            }
            CS_NAME => simple("cs_name", 141, v),
            ASSIGN_INT if v == INT_BASE + PDF_OUTPUT_CODE => {
                Token::new("assign_int", 88, 333355, None)
            }
            EXTENSION if v == super::PDF_EXTENSION => simple("extension", 64, 13),
            EXTENSION if v == super::LATE_CODE => simple("normal", 63, 4),
            CONVERT if v == super::PDF_VARIABLE => simple("variable", 143, 34),
            CONVERT if v == super::REVISION => simple("convert", 142, 27),
            CONVERT if v == super::ESCAPE => simple("convert", 142, 13),
            CONVERT if v == super::DIRECT => simple("convert", 142, 1),
            CONVERT if v == super::FUNCTION => simple("convert", 142, 2),
            CONVERT if v >= super::SLOT_BASE => {
                simple("lua_expandable_call", 137, v - super::SLOT_BASE)
            }
            EXTENSION if v >= super::SLOT_BASE => simple("lua_call", 68, v - super::SLOT_BASE),
            EXTENSION if v == super::CALL_SLOT => simple("lua_function_call", 66, 0),
            SHORTHAND_DEF if v == super::LUA_DEF => simple("def_lua_call", 123, 0),
            LAST_ITEM if v == super::VERSION_CODE => simple("last_item", 85, 13),
            THE => simple("the", 145, v),
            _ => Token::new("unsupported", -1, 0, None),
        }
    }
}

impl super::modules::Loader {
    pub(super) fn install_queries(
        &self,
        lua: &mut piccolo::Lua,
        nested: impl Fn(bool) -> Vec<(String, bool, bool)> + 'static,
        pending: impl Fn() -> Vec<InputToken> + 'static,
    ) {
        use piccolo::{Callback, CallbackReturn, Table, Value};
        let loader = self.clone();
        lua.enter(|ctx| {
            let query = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
                let request = match (stack.get(0), stack.get(1)) {
                    (Value::String(name), _) if name.as_bytes().len() <= 4096 => {
                        Some(Query::Token(name.to_str_lossy().into_owned()))
                    }
                    (Value::Integer(t @ 0..=32767), Value::Integer(ch @ 0..=1114111)) => {
                        Some(Query::CatCode(t as i32, ch as i32))
                    }
                    (Value::Integer(-7), Value::Nil) => Some(Query::Resume(nested(false).into())),
                    (Value::Integer(-8), Value::Integer(id)) => {
                        i32::try_from(id).ok().map(Query::Font)
                    }
                    (Value::Integer(-9), Value::Integer(id)) => match stack.get(2) {
                        Value::Integer(c @ 0..=1114111) => {
                            i32::try_from(id).ok().map(|f| Query::Glyph(f, c as i32))
                        }
                        _ => None,
                    },
                    (Value::Integer(-10), Value::Integer(id)) => {
                        i32::try_from(id).ok().map(Query::CharacterCodes)
                    }
                    #[cfg(feature = "opentype")]
                    (Value::Integer(-11), Value::String(name)) => {
                        if name.len() > 240 {
                            stack.clear();
                            stack.push_back(Value::Nil);
                            stack.push_back(Value::String(
                                ctx.intern_static(b"font loading failed: invalid filename\n"),
                            ));
                            return Ok(CallbackReturn::Return);
                        }
                        Some(Query::FontFile(name.to_str_lossy().into_owned()))
                    }
                    (Value::Integer(-13), Value::String(path)) if path.as_bytes().len() <= 240 => {
                        match stack.get(2) {
                            Value::Integer(n) => i32::try_from(n)
                                .ok()
                                .map(|size| Query::ReadTfm(path.to_str_lossy().into_owned(), size)),
                            _ => None,
                        }
                    }
                    (Value::Integer(-12), Value::String(name)) if name.as_bytes().len() <= 4096 => {
                        Some(Query::Parameter(name.to_str_lossy().into_owned()))
                    }
                    (Value::Integer(-6), Value::Integer(n @ 0..=32767)) => {
                        Some(Query::Box(n as i32))
                    }
                    (Value::Integer(-5), Value::Integer(key))
                        if (0..=i64::from(super::LAST_REGISTER_KEY)).contains(&key) =>
                    {
                        Some(Query::Register(key as i32))
                    }
                    (Value::Integer(-4), Value::Boolean(expanded)) => {
                        Some(Query::ScanToken(expanded))
                    }
                    (Value::Integer(-1), Value::Nil) => Some(Query::ScanString),
                    (Value::Integer(-2), Value::Nil) => Some(Query::ScanInteger),
                    (Value::Integer(-3), Value::String(key))
                        if !key.is_empty() && key.len() <= 4096 && key.as_bytes().is_ascii() =>
                    {
                        Some(Query::ScanKeyword(key.to_str_lossy().to_ascii_lowercase()))
                    }
                    (Value::Nil, _) if stack.is_empty() => Some(Query::Names),
                    _ => None,
                };
                stack.clear();
                if let Some(q) = request {
                    // A scanner in this same Lua invocation must see earlier
                    // put_next batches. Flush only before a consuming query.
                    if matches!(
                        q,
                        Query::ScanString
                            | Query::ScanToken(_)
                            | Query::ScanInteger
                            | Query::Resume(_)
                            | Query::ScanKeyword(_)
                    ) {
                        let tokens = pending();
                        if !tokens.is_empty()
                            && !matches!(
                                loader.lookup(Query::Insert(tokens.into())),
                                Ok(Reply::Found(true))
                            )
                        {
                            return Err(piccolo::Error::from(Value::String(
                                ctx.intern_static(b"cannot insert TeX tokens"),
                            )));
                        }
                    }
                    match loader.lookup(q) {
                        Ok(Reply::Box(Some(b))) => stack.push_back(Value::Table(b.table(ctx)?)),
                        #[cfg(feature = "opentype")]
                        Ok(Reply::FontFile(report)) => {
                            exec.fuel().consume((report.bytes / 64) as i32);
                            match &report.result {
                                Ok(info) => stack.push_back(Value::Table(info.table(ctx)?)),
                                Err(error) => {
                                    stack.push_back(Value::Nil);
                                    stack.push_back(Value::String(ctx.intern(error.as_bytes())));
                                }
                            }
                        }
                        Ok(Reply::Metrics(Some(metrics))) => {
                            exec.fuel().consume(metrics.size() as i32);
                            stack.push_back(Value::Table(metrics.table(ctx)?));
                        }
                        Ok(Reply::Font(Some(font))) => {
                            exec.fuel().consume(font.size() as i32);
                            stack.push_back(Value::Table(font.table(ctx)?));
                        }
                        Ok(Reply::Glyph(Some(glyph))) => {
                            stack.push_back(Value::Table(glyph.table(ctx)?))
                        }
                        Ok(Reply::CharacterCodes(codes)) => {
                            exec.fuel().consume(codes.len() as i32);
                            let list = Table::new(&ctx);
                            for (i, &code) in codes.iter().enumerate() {
                                list.set(ctx, (i + 1) as i32, code)?;
                            }
                            stack.push_back(Value::Table(list));
                        }
                        Ok(Reply::Invoke(slot)) => {
                            nested(true);
                            stack.push_back(Value::Nil);
                            stack.push_back(Value::Integer(slot.into()));
                        }
                        Ok(Reply::Token(t)) => {
                            let value = Table::new(&ctx);
                            value.set(ctx, "command", t.command)?;
                            value.set(ctx, "cmdname", ctx.intern(t.name.as_bytes()))?;
                            value.set(ctx, "mode", t.mode)?;
                            if let Some(index) = t.index {
                                value.set(ctx, "index", index)?;
                            }
                            stack.push_back(Value::Table(value));
                        }
                        Ok(Reply::Names(names)) => {
                            let values = Table::new(&ctx);
                            for (i, n) in names.iter().enumerate() {
                                values.set(ctx, (i + 1) as i32, ctx.intern(n.as_bytes()))?;
                            }
                            stack.push_back(Value::Table(values));
                        }
                        Ok(Reply::Character(cmd, ch)) => {
                            stack.push_back(Value::Integer(ch.into()));
                            stack.push_back(Value::Integer(cmd.into()));
                        }
                        Ok(Reply::Found(found)) => stack.push_back(Value::Boolean(found)),
                        Ok(Reply::Text(text)) => stack.push_back(Value::String(ctx.intern(&text))),
                        Ok(Reply::Code(Some(code))) => stack.push_back(Value::Integer(code.into())),
                        _ => {}
                    }
                }
                Ok(CallbackReturn::Return)
            });
            ctx.set_global("_fontloader_enabled", cfg!(feature = "opentype"))
                .expect("static key");
            ctx.set_global("_texquery", query).expect("static key");
        });
    }
}
