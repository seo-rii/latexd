//! Piccolo addresses immediate child prototypes with a u8. Merged modules
//! can exceed that limit even though each lexical block fits on its own.
use super::{Name, simple};
use piccolo::compiler::{
    CompileError, CompileErrorKind, CompiledPrototype, compile_chunk, interning::BasicInterner,
    parser::*,
};

type Stmt = LineAnnotated<Statement<Name>>;
type Scope = LineAnnotated<Block<Name>>;
const MAX_CHILDREN: usize = u8::MAX as usize + 1;

pub(super) fn compile(
    mut chunk: Chunk<Name>,
    mut names: BasicInterner,
    environment: bool,
) -> Result<CompiledPrototype<Name>, CompileError> {
    let original = match compile_chunk(&chunk, &mut names) {
        Err(e) if matches!(e.kind, CompileErrorKind::Functions) => e,
        result => return result,
    };

    // A scoped load wraps the original block in a factory. Partition
    // the module's statements, leaving that outer wrapper intact.
    let block = if environment {
        let value = &mut chunk.block.return_statement.as_mut().unwrap().inner.returns[0];
        let HeadExpression::Simple(SimpleExpression::Function(function)) = &mut *value.head else {
            unreachable!()
        };
        &mut function.body
    } else {
        &mut chunk.block
    };
    let mut statements = Vec::new();
    let mut run = Vec::new();
    let mut changed = false;
    for stmt in std::mem::take(&mut block.statements) {
        match stmt.inner {
            Statement::Do(body) if independent(&body, false) => {
                changed = true;
                run.push(LineAnnotated::new(stmt.line_number, body));
            }
            _ => {
                flush(&mut run, &mut statements);
                statements.push(stmt);
            }
        }
    }
    if !changed {
        return Err(original);
    }
    flush(&mut run, &mut statements);
    block.statements = statements;
    compile_chunk(&chunk, names)
}

// A return in a conditional or loop still exits the chunk. Function bodies
// already have their own control flow, so do not descend into them.
fn independent(block: &Block<Name>, in_loop: bool) -> bool {
    block.return_statement.is_none()
        && block.statements.iter().all(|stmt| match &stmt.inner {
            Statement::Goto(_) | Statement::Label(_) => false,
            Statement::Break => in_loop,
            Statement::Do(body) => independent(body, in_loop),
            Statement::While(s) => independent(&s.block, true),
            Statement::Repeat(s) => independent(&s.body, true),
            Statement::For(
                ForStatement::Numeric { body, .. } | ForStatement::Generic { body, .. },
            ) => independent(body, true),
            Statement::If(s) => {
                independent(&s.if_part.1, in_loop)
                    && s.else_if_parts.iter().all(|(_, b)| independent(b, in_loop))
                    && s.else_part.as_ref().is_none_or(|b| independent(b, in_loop))
            }
            _ => true,
        })
}

fn flush(run: &mut Vec<Scope>, statements: &mut Vec<Stmt>) {
    if !run.is_empty() {
        statements.push(group(std::mem::take(run)));
    }
}

// Each original do block has its own scope and child prototype budget.
// Group adjacent calls, preserving order, so hundreds of small blocks
// cannot simply overflow the same index again.
fn group(mut run: Vec<Scope>) -> Stmt {
    let line = run[0].line_number;
    let closed_on = run.last().unwrap().closed_on;
    let body = if run.len() == 1 {
        run.pop().unwrap().inner
    } else {
        let size = run.len().div_ceil(MAX_CHILDREN);
        let mut it = run.into_iter();
        let mut statements = Vec::new();
        while it.len() != 0 {
            statements.push(group(it.by_ref().take(size).collect()));
        }
        Block {
            statements,
            return_statement: None,
            closed_on,
        }
    };
    // (function(...) <body> end)(...) captures the existing locals and _ENV.
    // Do not introduce bindings in the chunk or swallow its varargs.
    let function = SimpleExpression::Function(FunctionDefinition {
        parameters: Vec::new(),
        has_varargs: true,
        body,
    });
    LineAnnotated::new(
        line,
        Statement::FunctionCall(FunctionCallStatement {
            head: SuffixedExpression {
                primary: PrimaryExpression::GroupedExpression(simple(function)),
                suffixes: Vec::new(),
            },
            call: CallSuffix::Function(vec![simple(SimpleExpression::VarArgs)]),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::super::load;
    use super::*;
    use piccolo::{Executor, Lua, PrototypeError};

    fn run(source: &str) -> i64 {
        let mut lua = Lua::core();
        let exec = lua.enter(|ctx| {
            let f = load(ctx, "wide", source.as_bytes()).unwrap();
            ctx.stash(Executor::start(ctx, f.into(), (7, 13)))
        });
        lua.execute::<i64>(&exec).unwrap()
    }

    #[test]
    fn wide_modules_keep_local_captures_environment_and_varargs() {
        let mut source = String::from("local bucket = {}; local _ENV = bucket; local n = 0\n");
        source.push_str(
            &r#"
                do
                    local a,b = ...
                    n = n + 1
                    local i = n
                    current = function() return a + b + i + n end
                    bucket[n] = current
                end
            "#
            .repeat(300),
        );
        source.push_str(
            "if bucket[300] ~= bucket.current then return -1 end\nreturn bucket[1]() + bucket[300]()",
        );
        assert_eq!(run(&source), 941);
    }

    #[test]
    fn wide_modules_without_operators_also_retry() {
        let functions = "function value() return 17 end\n".repeat(150);
        assert_eq!(
            run(&format!(
                "do {functions} end do {functions} end return value()"
            )),
            17
        );
    }

    #[test]
    fn chunk_control_flow_stays_outside_the_wrappers() {
        let blocks = "do function f() end end\n".repeat(MAX_CHILDREN + 1);
        let source = format!(
            "{blocks} do goto skip end return_ = 1 ::skip:: \
             do for i=1,1 do if not return_ then return 71 end end end return 0"
        );
        assert_eq!(run(&source), 71);
    }

    #[test]
    fn a_single_oversized_function_is_still_rejected() {
        let functions = "function f() end\n".repeat(MAX_CHILDREN + 1);
        let source = format!("do local function outer() {functions} end end");
        Lua::core().enter(|ctx| {
            assert!(matches!(
                load(ctx, "wide", source.as_bytes()),
                Err(PrototypeError::Compiler(CompileError {
                    kind: CompileErrorKind::Functions,
                    ..
                }))
            ));
        });
    }
}
