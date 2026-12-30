//! Piccolo has string functions, but indexing a string is not supported.
//! Lower method receivers in the parsed chunk. Keep the method operation for
//! tables, including its lookup order and single evaluation of the receiver.
//! Binary arithmetic also needs explicit table metamethod dispatch.
use piccolo::compiler::{LineNumber, interning::BasicInterner, parse_chunk, parser::*};
use piccolo::{Closure, Context, FunctionPrototype, PrototypeError};
use std::rc::Rc;

mod wide;

type Name = Rc<[u8]>;

// Helpers are lexical locals with names that cannot occur as Lua identifiers.
// They capture the libraries before the chunk declares its own locals.
const RECEIVER: &[u8] = br#"
local receiver = (function(kind, library)
    return function(value, key)
        if kind(value) ~= "string" then return value end
        local method = library[key]
        return {[key]=function(_, ...) return method(value, ...) end}
    end
end)(type, string)
"#;

// Evaluate both keys and values just once. Native array growth remains
// available for numeric keys. Varargs also cover an empty last result.
const ASSIGN: &[u8] = br#"
local assign = (function(prepare)
    return function(t, k, ...)
        prepare(t,k,(...))[k] = (...)
    end
end)(_prepare)
"#;

// Parsed separately so ordinary arithmetic in the fallback stays native.
// Metamethods are looked up directly, first on the left, then on the right.
// Each operator produces exactly one value, even if the method returns many.
const ARITHMETIC: &[u8] = br#"
local arithmetic = (function(kind, meta, get)
    local function lookup(value, key)
        local t = kind(value)
        if t == "table" or t == "userdata" then
            local mt = meta(value)
            if mt then return get(mt, key) end
        end
    end
    return function(a, b, key)
        local f = lookup(a, key)
        if f == nil then f = lookup(b, key) end
        if f ~= nil then
            local result = f(a, b)
            return result
        end
        if key == "__unm" then return -a end
        if key == "__mul" then return a * b end
        if key == "__add" then return a + b end
        if key == "__sub" then return a - b end
        if key == "__div" then return a / b end
        if key == "__pow" then return a ^ b end
        if key == "__mod" then return a % b end
        return a // b
    end
end)(type, getmetatable, rawget)
"#;

fn metamethod(op: BinaryOperator) -> Option<&'static [u8]> {
    use BinaryOperator::*;
    Some(match op {
        Add => b"__add",
        Sub => b"__sub",
        Mul => b"__mul",
        Div => b"__div",
        Mod => b"__mod",
        Pow => b"__pow",
        IDiv => b"__idiv",
        _ => return None,
    })
}

pub(super) fn load<'gc>(
    ctx: Context<'gc>,
    name: &str,
    bytes: &[u8],
) -> Result<Closure<'gc>, PrototypeError> {
    compile(ctx, name, bytes, false)
}

/// With a caller-supplied environment, return a factory for a function
/// whose first parameter is _ENV. The helpers retain the job libraries
/// even in an environment with no global functions.
pub(super) fn compile<'gc>(
    ctx: Context<'gc>,
    name: &str,
    bytes: &[u8],
    environment: bool,
) -> Result<Closure<'gc>, PrototypeError> {
    let has_goto = bytes.windows(4).any(|word| word == b"goto");
    if !environment
        && !bytes.iter().any(|c| b":+-*/%^.[,".contains(c))
        && !bytes.windows(8).any(|word| word == b"function")
        && !has_goto
    {
        return Closure::load(ctx, Some(name), bytes);
    }
    let mut names = BasicInterner::default();
    let mut chunk = parse_chunk(bytes, &mut names)?;
    let mut methods = Methods {
        helper: Rc::from(&b"<method receiver>"[..]),
        used: false,
        arithmetic: Rc::from(&b"<binary arithmetic>"[..]),
        arithmetic_used: false,
        prepare: Rc::from(&b"<assignment receiver>"[..]),
        has_goto,
        guard_maps: matches!(ctx.get_global("_prepare"), piccolo::Value::Function(_)),
        prepare_used: false,
        tail: Rc::from(&b"<vararg tail>"[..]),
        tail_used: false,
        values: Rc::from(&b"<initializer values>"[..]),
        values_used: false,
        named_args: 0,
        depth: 0,
        line: LineNumber(0),
    };
    methods.block(&mut chunk.block)?;
    if environment {
        // Nest the *parsed* block. Interpolating source in a Lua wrapper can
        // change its lexical boundaries and run code during compilation.
        let mut factory = parse_chunk(&b"return function(_ENV, ...) end"[..], &mut names)?;
        let value = &mut factory
            .block
            .return_statement
            .as_mut()
            .unwrap()
            .inner
            .returns[0];
        let HeadExpression::Simple(SimpleExpression::Function(function)) = &mut *value.head else {
            unreachable!()
        };
        function.body = chunk.block;
        chunk = factory;
    }
    for (used, source, name) in [
        (methods.tail_used, &b"local tail = select"[..], methods.tail),
        (
            methods.values_used,
            &b"local values = function(...) return ... end"[..],
            methods.values,
        ),
        (methods.used, RECEIVER, methods.helper),
        (methods.prepare_used, ASSIGN, methods.prepare),
        (methods.arithmetic_used, ARITHMETIC, methods.arithmetic),
    ] {
        if !used {
            continue;
        }
        let helper = parse_chunk(source, &mut names)?;
        let mut declaration = helper.block.statements.into_iter().next().unwrap();
        let Statement::LocalStatement(local) = &mut declaration.inner else {
            unreachable!()
        };
        local.names[0] = name;
        chunk.block.statements.insert(0, declaration);
    }
    let compiled = wide::compile(chunk, names, environment)?;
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
    arithmetic: Name,
    arithmetic_used: bool,
    prepare: Name,
    has_goto: bool,
    guard_maps: bool,
    prepare_used: bool,
    tail: Name,
    tail_used: bool,
    values: Name,
    values_used: bool,
    named_args: usize,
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
                Statement::Function(s) => self.function(&mut s.definition)?,
                Statement::LocalFunction(s) => self.function(&mut s.definition)?,
                Statement::LocalStatement(s) => {
                    self.list(&mut s.values)?;
                    // Piccolo introduces each name before evaluating the
                    // following initializer. Pass the list as a single call
                    // so every initializer sees the previous lexical scope.
                    if s.values.len() > 1 {
                        self.values_used = true;
                        let args = std::mem::take(&mut s.values);
                        s.values
                            .push(simple(SimpleExpression::Suffixed(SuffixedExpression {
                                primary: PrimaryExpression::Name(self.values.clone()),
                                suffixes: vec![SuffixPart::Call(CallSuffix::Function(args))],
                            })));
                    }
                }
                Statement::FunctionCall(s) => {
                    self.suffixed(&mut s.head)?;
                    self.call(&mut s.head, &mut s.call)?;
                }
                Statement::Assignment(s) if s.targets.len() > 1 || s.values.len() > 1 => {
                    let mut scope = parallel_assignment(s, self.line);
                    self.block(&mut scope)?;
                    statement.inner = Statement::Do(scope);
                }
                Statement::Assignment(s) => {
                    for target in &mut s.targets {
                        if let AssignmentTarget::Field(head, field) = target {
                            self.suffixed(head)?;
                            self.field(field)?;
                        }
                    }
                    self.list(&mut s.values)?;
                    if self.guard_maps
                        && s.values.len() == 1
                        && matches!(s.targets.as_slice(), [AssignmentTarget::Field(..)])
                    {
                        self.prepare_used = true;
                        let Some(AssignmentTarget::Field(t, field)) = s.targets.pop() else {
                            unreachable!()
                        };
                        let key = match field {
                            FieldSuffix::Named(k) => simple(SimpleExpression::String(k)),
                            FieldSuffix::Indexed(e) => e,
                        };
                        let value = s.values.pop().unwrap();
                        statement.inner = Statement::FunctionCall(FunctionCallStatement {
                            head: SuffixedExpression {
                                primary: PrimaryExpression::Name(self.prepare.clone()),
                                suffixes: vec![],
                            },
                            call: CallSuffix::Function(vec![
                                simple(SimpleExpression::Suffixed(t)),
                                key,
                                value,
                            ]),
                        });
                    }
                }
                Statement::Label(_) | Statement::Break | Statement::Goto(_) => {}
            }
        }
        // Piccolo releases hidden iterator registers after it propagates
        // a pending goto out of a for loop. An explicit lexical scope
        // closes those registers before an outer label resolves the jump.
        if self.has_goto {
            for statement in &mut block.statements {
                if matches!(statement.inner, Statement::For(_)) {
                    let line = statement.line_number;
                    let for_loop = std::mem::replace(&mut statement.inner, Statement::Break);
                    statement.inner = Statement::Do(Block {
                        statements: vec![LineAnnotated::new(line, for_loop)],
                        return_statement: None,
                        closed_on: line,
                    });
                }
            }
        }
        if let Some(ret) = &mut block.return_statement {
            self.line = ret.line_number;
            self.list(&mut ret.inner.returns)?;
        }
        Ok(())
    }

    fn function(&mut self, f: &mut FunctionDefinition<Name>) -> ResultOfVisit {
        // Piccolo can leave a temporary in a missing argument slot. Receive
        // the actual argument list and let Lua's multiple assignment pad
        // it with nil. In a variadic function, only the original uses of
        // ... must skip the named parameters. Visit them before inserting
        // the assignment and restore the enclosing function's binding.
        let line = self.line;
        let named = if f.has_varargs { f.parameters.len() } else { 0 };
        let outer = std::mem::replace(&mut self.named_args, named);
        self.block(&mut f.body)?;
        self.named_args = outer;
        if !f.parameters.is_empty() {
            let params = Statement::LocalStatement(LocalStatement {
                names: std::mem::take(&mut f.parameters),
                values: vec![simple(SimpleExpression::VarArgs)],
            });
            f.has_varargs = true;
            f.body
                .statements
                .insert(0, LineAnnotated::new(line, params));
        }
        Ok(())
    }

    fn list(&mut self, expressions: &mut [Expression<Name>]) -> ResultOfVisit {
        expressions.iter_mut().try_for_each(|e| self.expr(e))
    }

    fn expr(&mut self, expr: &mut Expression<Name>) -> ResultOfVisit {
        use HeadExpression::{Simple, UnaryOperator};
        use SimpleExpression::{Function, Suffixed, TableConstructor};
        // The parser represents left-associative sequences as a flat tail.
        // Limit the extra nesting before building any helper calls.
        let outer = self.depth;
        self.depth += expr
            .tail
            .iter()
            .filter(|(op, _)| metamethod(*op).is_some())
            .count();
        if self.depth > 64 {
            return Err(ParseError {
                kind: ParseErrorKind::RecursionLimit,
                line_number: self.line,
            });
        }
        match &mut *expr.head {
            UnaryOperator(op, value) => {
                self.expr(value)?;
                if matches!(op, piccolo::compiler::parser::UnaryOperator::Minus) {
                    self.arithmetic_used = true;
                    let operand = std::mem::replace(value, simple(SimpleExpression::Nil));
                    *expr.head = Simple(Suffixed(SuffixedExpression {
                        primary: PrimaryExpression::Name(self.arithmetic.clone()),
                        suffixes: vec![SuffixPart::Call(CallSuffix::Function(vec![
                            operand,
                            simple(SimpleExpression::Nil),
                            simple(SimpleExpression::String(Rc::from(&b"__unm"[..]))),
                        ]))],
                    }));
                }
            }
            Simple(SimpleExpression::VarArgs) if self.named_args != 0 => {
                self.tail_used = true;
                *expr.head = Simple(Suffixed(SuffixedExpression {
                    primary: PrimaryExpression::Name(self.tail.clone()),
                    suffixes: vec![SuffixPart::Call(CallSuffix::Function(vec![
                        simple(SimpleExpression::Integer((self.named_args + 1) as i64)),
                        simple(SimpleExpression::VarArgs),
                    ]))],
                }));
            }
            Simple(Function(f)) => self.function(f)?,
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
        for (op, mut rhs) in std::mem::take(&mut expr.tail) {
            self.expr(&mut rhs)?;
            if let Some(key) = metamethod(op) {
                self.depth -= 1;
                self.arithmetic_used = true;
                // The trailing key adjusts both operands to one value and
                // keeps the original left-to-right evaluation order.
                let lhs = std::mem::replace(expr, simple(SimpleExpression::Nil));
                *expr = simple(Suffixed(SuffixedExpression {
                    primary: PrimaryExpression::Name(self.arithmetic.clone()),
                    suffixes: vec![SuffixPart::Call(CallSuffix::Function(vec![
                        lhs,
                        rhs,
                        simple(SimpleExpression::String(Rc::from(key))),
                    ]))],
                }));
            } else {
                expr.tail.push((op, rhs));
            }
        }
        debug_assert_eq!(self.depth, outer);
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

// Freeze table references and keys before evaluating the right hand side.
// All results are known before the first store. LuaTeX's Lua writes the
// targets right to left, which also determines repeated-target behavior.
fn parallel_assignment(s: &mut AssignmentStatement<Name>, line: LineNumber) -> Block<Name> {
    fn temporary(n: usize) -> Name {
        Rc::from(format!("<assignment {n}>").into_bytes())
    }
    fn variable(name: Name) -> SuffixedExpression<Name> {
        SuffixedExpression {
            primary: PrimaryExpression::Name(name),
            suffixes: Vec::new(),
        }
    }
    fn binding(
        line: LineNumber,
        names: Vec<Name>,
        values: Vec<Expression<Name>>,
    ) -> LineAnnotated<Statement<Name>> {
        LineAnnotated::new(
            line,
            Statement::LocalStatement(LocalStatement { names, values }),
        )
    }
    let mut statements = Vec::new();
    for target in &mut s.targets {
        if let AssignmentTarget::Field(head, field) = target {
            let name = temporary(statements.len());
            let table = std::mem::replace(head, variable(name.clone()));
            statements.push(binding(
                line,
                vec![name],
                vec![simple(SimpleExpression::Suffixed(table))],
            ));
            if let FieldSuffix::Indexed(key) = field {
                let name = temporary(statements.len());
                let index = std::mem::replace(
                    key,
                    simple(SimpleExpression::Suffixed(variable(name.clone()))),
                );
                statements.push(binding(line, vec![name], vec![index]));
            }
        }
    }
    let names: Vec<_> = (0..s.targets.len())
        .map(|n| temporary(n + statements.len()))
        .collect();
    statements.push(binding(line, names.clone(), std::mem::take(&mut s.values)));
    for (target, name) in s.targets.drain(..).zip(names).rev() {
        statements.push(LineAnnotated::new(
            line,
            Statement::Assignment(AssignmentStatement {
                targets: vec![target],
                values: vec![simple(SimpleExpression::Suffixed(variable(name)))],
            }),
        ));
    }
    Block {
        statements,
        return_statement: None,
        closed_on: line,
    }
}

fn simple(value: SimpleExpression<Name>) -> Expression<Name> {
    Expression {
        head: Box::new(HeadExpression::Simple(value)),
        tail: Vec::new(),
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
    fn jumping_out_of_a_loop_releases_hidden_registers() {
        run(r#"
            local function visit()
                local sum = 0
                for i=1,3 do
                    sum=sum+i
                    if i==2 then goto found end
                end
                error("missed jump")
                ::found::
                for k,v in pairs({a=4}) do
                    sum=sum+v
                    goto done
                end
                error("missed second jump")
                ::done::
                return sum
            end
            assert(visit()==7)
        "#);
    }

    #[test]
    fn arithmetic_uses_raw_methods_and_single_values() {
        run(r#"
            local trace = ""
            local mt = { __mul = function(a,b) return a.x*b.x, 999 end }
            local function term(x)
                trace = trace .. x
                return setmetatable({x=x},mt), 999
            end
            local a,b = term(2) * term(3)
            assert(trace=="23" and a==6 and b==nil)
            local t=setmetatable({},{__add=function(a,b) return a+8 end})
            local u=setmetatable({},{__add=function() return 4 end})
            local type,rawget,getmetatable=0,0,0
            assert(3+t==11 and u+t==4)
            assert(1+2*3-4==3 and 3-2-1==0 and 2^3^2==512)
            assert(21/7==3 and 7//3==2 and 7%3==1)
            assert(true or t*t)
            assert(not pcall(function() return {}+1 end))
        "#);
    }

    #[test]
    fn operators_compose_and_retain_precedence() {
        run(r#"
            local mt = {}
            local function atom(s) return setmetatable({s=s},mt) end
            function mt.__mul(x,y) return atom(x.s..y.s) end
            function mt.__add(x,y) return atom(x.s.."|"..y.s) end
            function mt.__pow(x,y) return atom(x.s..y) end
            function mt.__div(x,y) return y(x.s) end
            local a,b,c=atom("a"),atom("b"),atom("c")
            local p = a + b * c^2
            assert(p.s=="a|bc2")
            assert((p / function(s) return s:upper() end)=="A|BC2")
        "#);
    }

    #[test]
    fn deeply_nested_chains_are_rejected_before_compiling() {
        let calls = ":upper()".repeat(33);
        let mut lua = Lua::core();
        for source in [
            format!(r#"return (("a"){calls}){calls}"#),
            format!("return a{}", " * b".repeat(65)),
            format!(r#"return (("a"){calls}){}"#, " * b".repeat(32)),
        ] {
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
    fn calls_pad_omitted_fixed_parameters_with_nil() {
        run(r#"
            local function test(k, v, default)
                assert(k=="abc" and v==2 and default==nil)
            end
            local t = { {"abc",2}, {"def",3} }
            test(t[1][1], t[1][2])
            local obj = {}
            function obj:check(key, value)
                assert(self==obj and value==nil and key==2)
            end
            obj:check(t[1][2])
            local count = function(a,b,...) return a,b,select('#',...) end
            local a,b,n = count(1,2,3,4)
            assert(a==1 and b==2 and n==2)
        "#);
    }

    #[test]
    fn variadic_functions_pad_missing_parameters_and_preserve_the_tail() {
        run(r#"
            local function read(a,b,c,d,...)
                return a,b,c,d,select('#',...),...
            end
            do local p,q,r,s,t,u = 100,200,300,400,500,600 end
            local a,b,c,d,n = read(7)
            assert(a==7 and b==nil and c==nil and d==nil and n==0)
            local a,b,c,d,n,x,y,z = read(7,8,9,10,nil,12,nil)
            assert(a==7 and b==8 and c==9 and d==10)
            assert(n==3 and x==nil and y==12 and z==nil)
            local count,select = select,false
            local obj={}
            function obj:method(key,value,...)
                local function inner(a,...) return count('#',...),... end
                local n,x,y = inner(key,3,4)
                assert(self==obj and n==2 and x==3 and y==4)
                return key,value,count('#',...),(...)
            end
            local k,v,n,x = obj:method(1)
            assert(k==1 and v==nil and n==0 and x==nil)
            local k,v,n,x = obj:method(2,3,4,nil)
            assert(k==2 and v==3 and n==2 and x==4)
        "#);
    }

    #[test]
    fn initializers_and_parallel_assignments_observe_the_old_bindings() {
        run(r#"
            local x={z=10}
            do
                local x,y,f=69502,x,function() return x.z end
                assert(x==69502 and type(y)=="table" and f()==10)
            end
            local a,b=1,x
            a,b=b,a
            assert(a==x and b==1)
            local function more() return 2,nil,4 end
            local a,b,c,d,e=1,more()
            assert(a==1 and b==2 and c==nil and d==4 and e==nil)
            a,b,c,d,e=more()
            assert(a==2 and b==nil and c==4 and d==nil and e==nil)
            a,a=11,22
            assert(a==11)
            local t,i={},1
            local original=t
            local trace=""
            local function step(v) trace=trace..v return v end
            t,i,t[step(i)],t.key={},3,step(7),step(8)
            assert(i==3 and original[1]==7 and original.key==8 and t[1]==nil and trace=="178")
            a=step(9),step(0)
            assert(a==9 and trace=="17890")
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
