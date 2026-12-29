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
  Extended commands are available at startup by default. When building a
  distribution format, pass `--lua-bare` (library option `Config::lua_bare`)
  to start with `\directlua` and let the format activate the other extensions.
  `tex.enableprimitives` can install aliases for known primitives.
  `tex.extraprimitives()` lists the extensions offered here.
- `\directlua` expands a balanced token list, including in `\edef`. It
  accepts optional numeric labels and `name`. `\luaescapestring` quotes
  expanded strings. `\luafunction` calls a slot installed through
  `lua.get_functions_table()`. `\luadef` binds a control sequence to a slot
  with local, global or protected scope. `\luafunctioncall` invokes a slot
  without expansion. Lua globals and captured closures live for one job.
  `\latelua` holds its unexpanded tokens until the containing box is shipped.
  A copied box runs the chunk on each output using that page's register values.
- `tex.sprint` and `tex.print` feed text back to the TeX scanner. Adjacent
  fragments share the current category codes. The special table number
  `-2` produces literal characters and spaces. The engine supports
  `\initcatcodetable`, `\savecatcodetable`, `\catcodetable` and scoped
  `tex.getcatcode` and `tex.setcatcode` across Unicode. Passing arbitrary
  table numbers directly to the print functions remains open. `texio.write` and
  `texio.write_nl` support the terminal, the log, or both.
- Count and dimension registers can be read and assigned by number or name through
  `tex.count`, `tex.dimen`, their getters and their setters. Dimensions
  are in scaled points. Changes follow the group stack. Setters accept a
  leading `"global"`. The current font number is available as `font.current()`.
- `\attribute` and `\attributedef` have scoped register values. The format
  stores TeX attributes and category code tables. Rebuild older Lua formats
  after upgrading. The default 8-bit format is unchanged.
- `token.create`, `new`, `is_defined`, `command_id` and `commands` expose token
  information. The numeric IDs follow LuaTeX 1.17. The engine can inspect a
  subset of these commands. `token.set_lua` and `set_char` define scoped
  commands. `tex.runtoks` accepts a function producing a restricted `\let`
  assignment. `token.get_next` reads a raw token and `scan_token` expands
  macros. `scan_int`, `scan_string` and `scan_keyword` read TeX arguments.
  `token.put_next` inserts batches in stack order with their original
  categories. `\lastnamedcs` expands to the result of a name lookup.
  Registered Lua functions can expand inside another scanner. They use
  the same Lua state, with at most 16 nested scans. Nested `\directlua`
  source chunks remain unsupported. `token.set_macro` defines a parameterless
  macro from literal text and groups, optionally using a specified category
  table. It does not parse commands or parameter markers in replacement text.
- `node.new`, `id`, `type`, `copy`, `free` and `write` handle a small set of
  ordinary nodes. Lua builds tables and can link them with `next`. The engine
  copies the validated values into its current list when the chunk succeeds.
  This covers horizontal glyphs from classic fonts, kerns, penalties and
  ordinary glue with finite stretch and shrink. `tex.getbox` reads a copy
  of a register's dimensions and box type. Packed lines and explicit hboxes
  report the same subtype. No live TeX memory addresses
  are exported. Full userdata identity, arbitrary list editing and paragraph
  filter callbacks remain open.
- `callback.register`, `find` and `list` cover `start_page_number`,
  `finish_pdfpage(true)`, `stop_page_number`, `pre_dump` and `stop_run`. Page and job
  callbacks can log and change registers. They cannot insert text or nodes.
  `process_jobname` supplies `tex.jobname` and `\jobname` without changing
  file names on disk. `input_level_string` supplies macro trace prefixes.
  `pdf.getcreationdate()` uses the configured job epoch in UTC.
- `\outputmode=0` emits standard DVI. Mode 1 uses the existing PDF writer.
  `\pagewidth`, `\pageheight` and subsets of `\pdfvariable` and
  `\pdfextension` are supported, including immediate objects and literals.
  The backend variables expand to assignable registers so definitions
  made with `\edef` still respect grouping. The INITEX PDF origin is zero.

## External Lua modules

`require("example.helper")` asks the existing TeX host for
`example/helper.lua` and then `example/helper/init.lua`. Names use ASCII
letters, digits, underscores and hyphens separated by dots. A trailing
`.lua` is an optional extension. The native host
checks the project before the TeX tree. A module can return a value or set
its `package.loaded` entry. The cache and `package.preload` last for one job.
Circular loads without a pre-populated entry are errors.

`loadfile` and `dofile` accept relative `.lua` source paths under the same
rules. `kpse.find_file` can also find TeX input and Unicode data files.
`io.open` permits read-only access to these relative input names, with
whole-file reads, byte counts, lines with or without line endings, and seeks. `lfs.attributes`
reports their size and mode. The interpreter has no
native module loader, shell, environment search path or general file API.
The engine records successful and missing reads for dependency tracking.
A snapshot replays those reads from the original bytes. Each call permits
256 file requests. Files are limited to 1 MiB each, or 4 MiB for `.txt` data.
Only `.lua` files can be loaded as code. Loaded sources
count toward the job transcript budget.

Modules can use byte-oriented string patterns and captures, string method
calls, arithmetic metamethods, `xpcall`, a subset of LPeg parsing expressions
including byte ranges and function captures, UTF-8
helpers and checksums. Dates use the configured UTC job epoch. Elapsed time
uses deterministic logical ticks. The host clock is never consulted by Lua.

## State and limits

The interpreter runs on a worker created on first use. Each invocation
receives the current font. The worker requests individual register values
from the engine as needed. A successful call records its source, inputs
and effects. Failed calls discard pending output and retire the interpreter.
An engine clone replays the shared transcript on a new worker, comparing
effects before accepting new calls. A job that has executed Lua cannot
splice in later pages from another run. A format saves TeX definitions and
registers. Reloading starts a fresh Lua interpreter. A `pre_dump` callback
can save a function created by `load(text)` in `lua.bytecode`. The format
stores the UTF-8 source and compiles it lazily on first use. A slot accepts
up to 4 MiB of source and the table accepts 16 MiB in total. Slots holding
other closures must be cleared before dumping. Binary bytecode is unsupported.
The VM keeps the source association for loaded functions until job end.
Snapshot replay uses the recorded results of TeX scanners. A failed call
cannot undo input that a scanner already consumed.

Ordinary jobs accept 4,096 calls and account for up to 16 MiB of retained
transcript data. INITEX allows 65,536 calls and 64 MiB. Bare INITEX allows
524,288 calls and 256 MiB to build distribution tables. A single call
accepts up to 256 KiB of source and can produce up to 1 MiB of pending
output and 16,384 events. Bare INITEX callbacks and jobs with a saved
source of at least 1 MiB use a larger execution budget to construct
the distribution's Unicode tables. Execution checks fuel and
VM memory between steps. These checks do not bound parsing, every individual
allocation or process memory. Use the experimental profile with trusted
inputs. The interpreter and built-in libraries implement a subset of the
Lua runtime used by TeX Live.

## Checks and open work

```sh
cargo test --locked -p tex-engine --features luatex --test luatex --test luatex_catcodes --test luatex_attributes --test luatex_files
cargo test --locked -p tex-engine --features luatex --lib luatex
python3 ../latexd-tests/scripts/run_luatex_checks.py --texrun target/debug/examples/texrun --plain --dvi --modules --luatex-format --ltluatex --scanners --expl3 --bare --lualatex-format
```

On TeX Live 2023, 13 jobs matched LuaTeX 1.17 across 18 PDF pages. The
checks compare extracted text, writes, selected log markers, page dimensions
and ink at 50 dpi. A separate 188-byte DVI file matched byte for byte.
The module case exercises a nested package and shared state on two pages.
The scanner case reads a keyword, an expanded group and a signed integer
inside an `\edef` and checks local and global assignments.

The checks build `plain.tex` and the distribution's `luatex.ini` independently
in each engine and reload each engine's own dump in a fresh process.
The installed format loads `luatex-hyphen.lua` and `language.dat.lua`.
Other restored jobs load `ltluatex.tex`, allocate an attribute and a Lua
command, and execute the installed `expl3.lua` string comparator for three
different argument pairs.

The separate `--lualatex-format` comparison builds the distribution's
`lualatex.ini` in texrun and LuaHBTeX. Each boots its own format in a new
process, checks the LaTeX kernel date (2023-11-01) and computes 42.
A second process typesets an `article` using the installed class and
`l3backend-luatex`. Put the built `texrun` on the command path and make
the TeX tree available to the host before running these commands.

```sh
texrun --ini --program luatex --lua-bare --epoch 1000000000 -- lualatex.ini
texrun --fmt lualatex.fmt --epoch 1000000000 -- article.tex
```

The one-page article matched the reference text, page number, page size
and ink proximity. The PDFs use different fonts. The engine log reports
`Error in luaotfload: reverting to OT1`. The kernel selects Latin Modern
Type 1 while LuaHBTeX uses the OpenType font. At 50 dpi, 15 grayscale
pixels differed. This check does not establish Unicode font support.
`luaotfload`, general token and node access, broader Lua library support
and browser execution remain open.

A second `article` loads a project-local Lua module, uses inline math
and refers back to a labelled section from page two. The harness starts
each engine twice. The module counter must produce 41 and 42 on successive
pages and the second pass must resolve the section and page numbers.
The final auxiliary files matched byte for byte. Both pages passed the
same 50 dpi ink comparison. These two LuaLaTeX jobs are additional to
the 13 LuaTeX jobs above.
