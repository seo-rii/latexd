//! Piccolo has string functions, but indexing a string is not supported.
//! Lower method receivers in the parsed chunk. Keep the method operation for
//! tables, including its lookup order and single evaluation of the receiver.
use piccolo::compiler::{
    LineNumber, compile_chunk, interning::BasicInterner, parse_chunk, parser::*,
};
use piccolo::{Closure, Context, FunctionPrototype, PrototypeError};
use std::rc::Rc;

type Name = Rc<[u8]>;

// This helper is a lexical local. Its actual name cannot occur as a Lua
// identifier. It closes over the libraries before the chunk declares locals.
const RECEIVER: &[u8] = br#"
local receiver = (function(kind, library)
    return function(value, key)
        if kind(value) ~= "string" then return value end
        local method = library[key]
        return {[key]=function(_, ...) return method(value, ...) end}
    end
end)(type, string)
"#;

pub(super) fn load<'gc>(
    ctx: Context<'gc>,
    name: &str,
    bytes: &[u8],
) -> Result<Closure<'gc>, PrototypeError> {
    if !bytes.contains(&b':') {
        return Closure::load(ctx, Some(name), bytes);
    }
    let mut names = BasicInterner::default();
    let mut chunk = parse_chunk(bytes, &mut names)?;
    let mut methods = Methods {
        helper: Rc::from(&b"<method receiver>"[..]),
        used: false,
        depth: 0,
        line: LineNumber(0),
    };
    methods.block(&mut chunk.block)?;
    if methods.used {
        let helper = parse_chunk(RECEIVER, &mut names)?;
        let mut declaration = helper.block.statements.into_iter().next().unwrap();
        let Statement::LocalStatement(local) = &mut declaration.inner else {
            unreachable!()
        };
        local.names[0] = methods.helper;
        chunk.block.statements.insert(0, declaration);
    }
    let compiled = compile_chunk(&chunk, names)?;
    let proto = FunctionPrototype::from_compiled_map_strings(
        &ctx,
        ctx.intern(name.as_bytes()),
        &compiled,
        |s| ctx.intern(s),
    );
    Ok(Closure::new(&ctx, proto, Some(ctx.globals())).expect("top-level chunk"))
}

struct Methods {
    helper: Name,
    used: bool,
    depth: usize,
    line: LineNumber,
}

type ResultOfVisit = Result<(), ParseError>;

impl Methods {
    fn block(&mut self, block: &mut Block<Name>) -> ResultOfVisit {
        for statement in &mut block.statements {
            self.line = statement.line_number;
            match &mut statement.inner {
                Statement::If(s) => {
                    for (test, branch) in
                        std::iter::once(&mut s.if_part).chain(&mut s.else_if_parts)
                    {
                        self.expr(test)?;
                        self.block(branch)?;
                    }
                    if let Some(other) = &mut s.else_part {
                        self.block(other)?;
                    }
                }
                Statement::While(s) => {
                    self.expr(&mut s.condition)?;
                    self.block(&mut s.block)?;
                }
                Statement::Do(body) => self.block(body)?,
                Statement::For(ForStatement::Numeric {
                    initial,
                    limit,
                    step,
                    body,
                    ..
                }) => {
                    self.expr(initial)?;
                    self.expr(limit)?;
                    if let Some(step) = step {
                        self.expr(step)?;
                    }
                    self.block(body)?;
                }
                Statement::For(ForStatement::Generic {
                    arguments, body, ..
                }) => {
                    self.list(arguments)?;
                    self.block(body)?;
                }
                Statement::Repeat(s) => {
                    self.block(&mut s.body)?;
                    self.expr(&mut s.until)?;
                }
                Statement::Function(s) => self.block(&mut s.definition.body)?,
                Statement::LocalFunction(s) => self.block(&mut s.definition.body)?,
                Statement::LocalStatement(s) => self.list(&mut s.values)?,
                Statement::FunctionCall(s) => {
                    self.suffixed(&mut s.head)?;
                    self.call(&mut s.head, &mut s.call)?;
                }
                Statement::Assignment(s) => {
                    for target in &mut s.targets {
                        if let AssignmentTarget::Field(head, field) = target {
                            self.suffixed(head)?;
                            self.field(field)?;
                        }
                    }
                    self.list(&mut s.values)?;
                }
                Statement::Label(_) | Statement::Break | Statement::Goto(_) => {}
            }
        }
        if let Some(ret) = &mut block.return_statement {
            self.line = ret.line_number;
            self.list(&mut ret.inner.returns)?;
        }
        Ok(())
    }

    fn list(&mut self, expressions: &mut [Expression<Name>]) -> ResultOfVisit {
        expressions.iter_mut().try_for_each(|e| self.expr(e))
    }

    fn expr(&mut self, expr: &mut Expression<Name>) -> ResultOfVisit {
        use HeadExpression::{Simple, UnaryOperator};
        use SimpleExpression::{Function, Suffixed, TableConstructor};
        match &mut *expr.head {
            UnaryOperator(_, value) => self.expr(value)?,
            Simple(Function(f)) => self.block(&mut f.body)?,
            Simple(Suffixed(head)) => self.suffixed(head)?,
            Simple(TableConstructor(table)) => {
                for field in &mut table.fields {
                    match field {
                        ConstructorField::Array(value) => self.expr(value)?,
                        ConstructorField::Record(key, value) => {
                            if let RecordKey::Indexed(index) = key {
                                self.expr(index)?;
                            }
                            self.expr(value)?;
                        }
                    }
                }
            }
            Simple(_) => {}
        }
        for (_, value) in &mut expr.tail {
            self.expr(value)?;
        }
        Ok(())
    }

    fn field(&mut self, field: &mut FieldSuffix<Name>) -> ResultOfVisit {
        if let FieldSuffix::Indexed(index) = field {
            self.expr(index)?;
        }
        Ok(())
    }

    fn suffixed(&mut self, head: &mut SuffixedExpression<Name>) -> ResultOfVisit {
        // A suffix list is flat in the parser. Wrapping receivers nests one
        // extra expression per method, including chains in grouped receivers.
        let outer = self.depth;
        self.depth += head
            .suffixes
            .iter()
            .filter(|part| matches!(part, SuffixPart::Call(CallSuffix::Method(..))))
            .count();
        if self.depth > 64 {
            return Err(ParseError {
                kind: ParseErrorKind::RecursionLimit,
                line_number: self.line,
            });
        }
        if let PrimaryExpression::GroupedExpression(expr) = &mut head.primary {
            self.expr(expr)?;
        }
        for mut part in std::mem::take(&mut head.suffixes) {
            match &mut part {
                SuffixPart::Field(field) => self.field(field)?,
                SuffixPart::Call(call) => {
                    if matches!(call, CallSuffix::Method(..)) {
                        self.depth -= 1;
                    }
                    self.call(head, call)?;
                }
            }
            head.suffixes.push(part);
        }
        debug_assert_eq!(self.depth, outer);
        Ok(())
    }

    fn call(
        &mut self,
        head: &mut SuffixedExpression<Name>,
        call: &mut CallSuffix<Name>,
    ) -> ResultOfVisit {
        let args = match call {
            CallSuffix::Function(args) => args,
            CallSuffix::Method(key, args) => {
                // obj:f(...) becomes receiver(obj,"f"):f(...). The key in
                // second position adjusts multi-valued receivers to one value.
                self.used = true;
                let original = std::mem::replace(
                    head,
                    SuffixedExpression {
                        primary: PrimaryExpression::Name(self.helper.clone()),
                        suffixes: Vec::new(),
                    },
                );
                let simple = |value| Expression {
                    head: Box::new(HeadExpression::Simple(value)),
                    tail: Vec::new(),
                };
                head.suffixes
                    .push(SuffixPart::Call(CallSuffix::Function(vec![
                        simple(SimpleExpression::Suffixed(original)),
                        simple(SimpleExpression::String(key.clone())),
                    ])));
                args
            }
        };
        self.list(args)
    }
}

#[cfg(test)]
mod tests {
    use super::load;
    use piccolo::{Executor, Lua};

    fn run(program: &str) {
        let mut lua = Lua::core();
        let exec = lua.enter(|ctx| {
            let f = load(ctx, "calls", program.as_bytes()).unwrap();
            ctx.stash(Executor::start(ctx, f.into(), ()))
        });
        lua.execute::<()>(&exec).unwrap();
    }

    #[test]
    fn deeply_nested_chains_are_rejected_before_compiling() {
        let calls = ":upper()".repeat(33);
        let source = format!(r#"return (("a"){calls}){calls}"#);
        let mut lua = Lua::core();
        lua.enter(|ctx| {
            assert!(matches!(
                load(ctx, "depth", source.as_bytes()),
                Err(piccolo::PrototypeError::Parser(
                    piccolo::compiler::ParseError {
                        kind: piccolo::compiler::ParseErrorKind::RecursionLimit,
                        ..
                    }
                ))
            ));
        });
    }

    #[test]
    fn method_chains_evaluate_receivers_once() {
        run(r#"
            local n = 0
            local function object()
                n = n + 1
                return "Hello", "ignored"
            end
            assert(object():lower():sub(2):upper()=="ELLO" and n == 1)
            local function first() return ("a"):upper(), ("b"):lower() end
            local a,b = first()
            assert(a=="A" and b=="b")
        "#);
    }

    #[test]
    fn table_methods_and_calls_keep_their_arguments_and_lookup_order() {
        run(r#"
            local obj = {n=1}
            function obj:add(x,y)
                assert(self == obj)
                self.n = self.n + x + y
                return self
            end
            local function args() return 2,3 end
            obj:add(args()):add(4,5)
            assert(obj.n == 15)
            local function change()
                obj.add = false
                return 1,2
            end
            obj:add(change())
            assert(obj.n == 18)
            local receiver, type, string = 123, false, false
            assert(("Hi"):lower() == "hi" and receiver == 123)
        "#);
    }

    #[test]
    fn method_calls_in_nested_expressions_and_statement_positions() {
        run(r#"
            local record = {}
            local value = "AB"
            record[value:lower()] = { [value:reverse()] = value:sub(2) }
            local function test(s)
                if s:len() == 2 then
                    for i=1,s:len() do
                        if i == 2 then return s:upper() end
                    end
                end
            end
            assert(record.ab.BA=="B" and test("hi")=="HI")
            local called = 0
            function string.bump(s) called=called+#s end
            value:bump()
            assert(called==2)
        "#);
    }
}
