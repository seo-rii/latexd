# Native LuaTeX profile

Build the optional native profile and run a small job from a directory where
the engine can find the TeX tree.

```sh
cargo build --locked -p tex-engine --features luatex --example texrun
target/debug/examples/texrun --ini --program luatex example.tex
```

A minimal `example.tex` needs the INITEX brace categories. Its PDF uses a
classic TFM font.

```tex
\catcode123=1 \catcode125=2
\outputmode=1
\pagewidth=240bp \pageheight=180bp
\pdfvariable horigin=12pt
\pdfvariable vorigin=12pt
\font\rm=cmr10 at 18pt \rm
\count17=6
\directlua{tex.count[17]=tex.count[17]*7}
\shipout\hbox{Answer \the\count17}
\end
```

In the library select `Program::LuaTex`. Programs using an existing format
inherit its profile. The feature adds no Lua interpreter to the default
builds or to the two browser modules. There is no change to the daemon's
default engine.

## What is implemented

- LuaTeX 1.17 INITEX is the comparison target. The version primitives report
  that target. The profile uses the Unicode input and code tables of the
  engine, its TeX expansion machinery, and the optional pure Rust Piccolo VM.
  Extended commands are available at startup. `tex.enableprimitives` can
  install aliases for known primitives. `tex.extraprimitives()` lists the
  extensions offered here.
- `\directlua` expands a balanced token list, including in `\edef`. It
  accepts optional numeric labels and `name`. `\luaescapestring` quotes
  expanded strings. `\luafunction` calls a slot installed through
  `lua.get_functions_table()`. `\luadef` binds a control sequence to a slot
  with local, global or protected scope. `\luafunctioncall` invokes a slot
  without expansion. Lua globals and closures live for one job.
  `\latelua` holds its unexpanded tokens until the containing box is shipped.
  A copied box runs the chunk on each output using that page's register values.
- `tex.sprint` and `tex.print` feed text back to the TeX scanner. Adjacent
  fragments share the current category codes. The special table number
  `-2` produces literal characters and spaces. Other user-defined category
  tables and all line-ending edge cases remain open. `texio.write` and
  `texio.write_nl` support the terminal, the log, or both.
- Numeric count and dimension registers can be read and assigned through
  `tex.count`, `tex.dimen`, their getters and their setters. Dimensions
  are in scaled points. Changes follow the group stack. Setters accept a
  leading `"global"`. The current font number is available as `font.current()`.
- `node.new`, `id`, `type`, `copy`, `free` and `write` handle a small set of
  ordinary nodes. Lua builds tables and can link them with `next`. The engine
  copies the validated values into its current list when the chunk succeeds.
  This covers horizontal glyphs from classic fonts, kerns, penalties and
  ordinary glue with finite stretch and shrink. No live TeX memory addresses
  are exported. Full userdata identity, arbitrary list editing and paragraph
  filter callbacks remain open.
- `callback.register`, `find` and `list` cover `start_page_number`,
  `finish_pdfpage(true)`, `stop_page_number` and `stop_run`. Page and job
  callbacks can log and change registers. They cannot insert text or nodes.
- `\outputmode=0` emits standard DVI. Mode 1 uses the existing PDF writer.
  `\pagewidth`, `\pageheight` and a subset of `\pdfvariable` are supported.
  The backend variables expand to assignable registers so definitions
  made with `\edef` still respect grouping. The INITEX PDF origin is zero.

## External Lua modules

`require("example.helper")` asks the existing TeX host for
`example/helper.lua` and then `example/helper/init.lua`. Names use ASCII
letters, digits, underscores and hyphens separated by dots. The native host
checks the project before the TeX tree. A module can return a value or set
its `package.loaded` entry. The cache and `package.preload` last for one job.
Circular loads without a pre-populated entry are errors.

`loadfile` and `dofile` accept relative `.lua` source paths under the same
rules. `kpse.find_file` can check for those files. The interpreter has no
native module loader, shell, environment search path or general file API.
The engine records successful and missing reads for dependency tracking.
A snapshot replays those reads from the original bytes. Each call permits
256 file requests and each source file is limited to 1 MiB. Loaded sources
count toward the job transcript budget.

## State and limits

The interpreter runs on a worker created on first use. The core VM has no
file or process library. Each invocation receives the current font and a
snapshot of nonzero registers. A successful call records its source, inputs
and effects. Failed calls discard pending output and retire the interpreter.
An engine clone replays the shared transcript on a new worker, comparing
effects before accepting new calls. A job that has executed Lua cannot
splice in later pages from another run. A format saves TeX definitions and
registers. Reloading starts a fresh Lua interpreter.

A job accepts up to 4,096 calls, with up to 256 KiB of source per call.
Pending output is limited to 1 MiB and 16,384 events per call. Retained
transcript data has a 16 MiB accounting limit. Execution checks fuel and
VM memory between steps. These checks do not bound parsing, every individual
allocation or process memory. Use the experimental profile with trusted
inputs. The interpreter and built-in libraries implement a subset of the
Lua runtime used by TeX Live.

## Checks and open work

```sh
cargo test --locked -p tex-engine --features luatex --test luatex
cargo test --locked -p tex-engine --features luatex --lib luatex
python3 ../latexd-tests/scripts/run_luatex_checks.py --texrun target/debug/examples/texrun --plain --dvi --modules
```

On TeX Live 2023 the comparison matched nine jobs containing fourteen PDF pages,
their text, writes and selected log markers. A copied box exercised
`\latelua` on two pages after a protected `\luadef` command changed a
register. The module test loaded two files and checked that both pages
shared the same nested table. A separate 188-byte DVI file matched.
The format check builds and restores `plain.tex`
independently in each engine and verifies that a Lua global disappears
while a TeX macro and register persist.

The distribution's `luatex.ini` still needs the language loader. LuaLaTeX,
`luaotfload`, broad token and node interfaces, native libraries, broader Lua
standard library support and browser execution are open.
