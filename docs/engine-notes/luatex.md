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

## Native OpenType text

Build with `--features luatex,opentype` for explicit OpenType and TrueType
requests. For example, a restored LuaLaTeX format can typeset

```tex
\documentclass{article}
\begin{document}
\font\sample="file:lmroman10-regular.otf:mode=node;script=latn;+liga;+kern" at 16pt
\sample AV office café ffi
\par
\font\second="name:LMRoman10-Regular:mode=node;script=latn;+tlig" at 16pt
\second Test---yes
\end{document}
```

Requests can use a file name, `file:`, `name:` or brackets. With the
ordinary budget, the native shaper handles both `mode=node` and
`mode=harf` with the supported script, language, mapping and feature
switches. This path uses PDF output.
It does not run Lua font processors or implement a separate HarfBuzz API.
A DVI job cannot represent these glyph runs.

`font.id`, `max`, `each`, `getparameters` and `getfont` expose loaded
faces. Lua receives copies. `characters` looks up glyph IDs, advances and
ink extents lazily. `fontloader.info` reads SFNT metadata, including
collections. An installed face with a host path gets a job-local name
like `@font/1/face.otf` for querying the already loaded data.

`font.read_tfm(name, size)` reads an independent snapshot of classic font
metrics. It uses the TeX metric reader and scaled-point arithmetic in
temporary storage. The name may include the `.tfm` extension. Reading
a font does not register it or change `font.current()`. The snapshot
includes character dimensions and font parameters. Ligature and kerning
tables and virtual font packets remain open. The supported `define_font`
results are described below.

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
  `tex.get` reads integer and dimension parameters by primitive name,
  the input line, category code table and horizontal direction.
- `\attribute` and `\attributedef` have scoped register values. Lua can
  use `tex.attribute`, `getattribute` and `setattribute` across all 65,536
  registers, including the unset value of −2147483647. The format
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
  This covers classic and native horizontal glyphs, kerns, penalties and
  ordinary glue with finite stretch and shrink. `tex.getbox` reads a copy
  of a register's dimensions and box type. Packed lines and explicit hboxes
  report the same subtype. No live TeX memory addresses
  are exported. `node.types`, `subtypes`, `values` and `whatsits` expose
  the public 1.17 identifiers. Lua-owned nodes support properties, direct
  access and traversal by type or glyph. `is_char`, `is_glyph`,
  `has_glyph` and `uses_font` query these lists. `protect_glyphs` and
  `unprotect_glyphs` take an inclusive range. Only the four supported
  kinds can be written to TeX. Lua can also create a temporary list head
  (`temp`, type 41) and join or detach links with `node.direct.setlink`.
  `getboth` and `setboth` read or replace a node's two links without
  walking the chain. Freeing a temporary head returns its successor and
  leaves that node's links alone, as observed with LuaHBTeX 1.17.
- `callback.register`, `find` and `list` cover `start_page_number`,
  `finish_pdfpage(true)`, `stop_page_number`, `pre_dump` and `stop_run`. Page and job
  callbacks can log and change registers. They cannot insert text or nodes.
  `process_jobname` supplies `tex.jobname` and `\jobname` without changing
  file names on disk. `input_level_string` supplies macro trace prefixes.
  `pdf.getcreationdate()` uses the configured job epoch in UTC.
- `pre_linebreak_filter` and `hpack_filter` receive linked snapshots of
  paragraphs and explicit horizontal boxes. They can adjust kern widths
  and penalties. The engine validates changes against the original list.
  It rejects relinking, replacement lists and changes to read-only fields.
  A snapshot is limited to 4,096 nodes and 256 KiB. Native words arrive
  in visual order after shaping. These glyphs have subtype 256, so
  `traverse_glyph` sees them and `traverse_char` skips them. A glyph keeps
  the first source character of its cluster when the character maps to
  that glyph. After substitution the filter uses the lowest matching cmap
  entry, then a private slot, then the source character if neither exists.
  The reverse maps for a snapshot may hold up to 262,144 entries.
  In a LuaHBTeX 1.17 packing callback, Latin Modern `AV ffi Café` produced
  seven protected glyphs, with U+FB03 for the ligature.
  A filter may mark already shaped glyphs as protected for the rest
  of that call. The mark is local to the linked snapshot. A direct
  assignment to the glyph subtype is still rejected.
- `define_font` can return a loaded font number or the requested TFM
  snapshot with descriptive metadata. The engine checks the character
  set, glyph metrics and parameters against the file before installing
  it. Changed TFM metrics and arbitrary new Lua fonts are unsupported.
- With `opentype`, `define_font` can also return a real horizontal
  OpenType or TrueType face. The callback chooses the logical filename,
  one-based subfont, size, design size and first eight font dimensions.
  The request still controls script, language and layout features.
  The worker copies and sorts at most 32,768 character records, charging
  the output and replay limits. The engine checks the face format, units,
  PostScript name when present, cmap and glyph metrics before committing
  a font number. The Lua path scales in double precision before rounding
  to scaled points. For example, 918 units of a 1000-unit em at 10 pt
  give 601620 sp. XeTeX retains its existing rounding.
  A new private-use slot must select an existing glyph and give a single
  Unicode scalar for extraction. A synthetic face
  checks advances, non-BMP extraction, layout features and PDF embedding.
  Virtual commands, extra ligature or kerning programs and changed glyph
  dimensions are rejected.
  The interpreter can register and retrieve a
  `glyph_stream_provider`. No supported font requests custom streams.
  `pdfe.new` registers basic metadata for small, stream-free UTF-8 PDFs
  with classic cross references. `pdfe.open` accepts only such job-local
  identifiers. Its limit is 64 KiB and 128 object slots per document.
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
rules. `kpse.find_file` and `kpse.lookup` can find TeX inputs, Unicode
data files and TFM metrics. With `opentype` they also recognize logical
names for OpenType and TrueType fonts. The latter use the metadata reader.
The job sees a relative working directory and no host search path.
Lookup returns at most one match.
`io.open` permits read-only access to relative TeX and Lua inputs, with
whole-file reads, byte counts, lines with or without line endings, and seeks.
`lfs.attributes` reports their size and mode. With both `opentype` and
`--lua-large-modules`, these operations also support logical names for
`.otf`, `.ttf`, `.otc` and `.ttc` files up to 1 MiB. The host must supply
a font whose first face parses. The `@font/` aliases still support
metadata queries only. The interpreter has no
native module loader, shell, environment search path or general file API.
The engine records successful and missing reads for dependency tracking.
A snapshot replays those reads from the original bytes. Each call permits
256 file requests. Files are limited to 1 MiB each, or 4 MiB for `.txt` data.
Only `.lua` files can be loaded as code. Loaded sources
count toward the job transcript budget.

Lua initializers see earlier lexical bindings. For example, when `x` holds
a table, `local x,y=42,x` binds `y` to the table. A parallel assignment
saves indexed destinations and all results before storing right to left.
The LuaHBTeX 1.17 probes include a swap, `i,t[i]=2,3` and `x,x=11,22`.
Omitted parameters are nil in fixed and variadic functions. A function
with named parameters still sees only the remaining arguments in `...`.

Modules can use byte-oriented string patterns and captures, string method
calls, arithmetic metamethods, `xpcall`, a subset of LPeg parsing expressions
including byte ranges and function captures, UTF-8
helpers and checksums. `utf8.codes` and `utf8.codepoint` use one-based
byte indices. `utf8.len` returns the byte position of a malformed
sequence. `kpse.var_value` reads virtual configuration and job-local
overrides, including the case-folding setting for project files. Dates use the configured UTC job epoch. Elapsed time
uses deterministic logical ticks. The host clock is never consulted by Lua.

`os.getenv` and `os.setenv` operate on a private table. The writable
`/texmf-cache` directory is memory-only and lasts for one job. Limits
are 4 MiB per file, 8 MiB in total and 256 entries. Neither search for
source modules nor the TeX host consults those files. `string.dump` on a
text-loaded function yields a handle usable by `load` in the same job.
Custom `_ENV` tables, `bit32`, bounded zlib streams and recursive LPeg
rules are supported. LPeg retains up to 131,072 intermediate captures.
Individual argument lists and returned captures remain limited to 128.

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
output and 16,384 events. Bare INITEX runs and jobs with a saved
source of at least 1 MiB use a larger execution budget to construct
the distribution's Unicode tables (4,096 steps of 8,192 fuel and 128 MiB
instead of 256 steps and 32 MiB). `--lua-large-modules` permits 32,768
steps and 128 MiB per call for packages that build Unicode lookup tables.
When the job restores a format with a saved source of at least 1 MiB,
this option permits 524,288 steps for non-callback chunks outside the
function table. The 128 MiB limit still applies. `collectgarbage("count")`
reports VM storage in KiB. A call can request up to 32 full collections.
Set `Config::lua_large_modules` in the library.
Packages see `status.safer_option` as 0 in this mode and 1 by default.
Shell execution, native libraries and host file writes remain disabled.
Execution checks fuel and VM memory between steps. These checks do not bound parsing, every individual
allocation or process memory. Use the experimental profile with trusted
inputs. The interpreter and built-in libraries implement a subset of the
Lua runtime used by TeX Live.

## Checks and open work

```sh
cargo test --locked -p tex-engine --features luatex --test luatex --test luatex_catcodes --test luatex_attributes --test luatex_files --test luatex_cache --test luatex_bit32
cargo test --locked -p tex-engine --features luatex --lib luatex
cargo test --locked -p tex-engine --features luatex,opentype --test luatex_opentype --test luatex_font_table
cargo build --locked -p tex-engine --features luatex,opentype --example texrun
python3 ../latexd-tests/scripts/run_luatex_checks.py --texrun target/debug/examples/texrun --plain --dvi --modules --luatex-format --ltluatex --scanners --expl3 --bare --lualatex-format --opentype --luaotfload
```

On TeX Live 2023, 14 jobs matched LuaTeX 1.17 across 19 PDF pages. The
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
General token and node access, broader Lua library support and browser
execution of the LuaTeX profile remain open.

A second `article` loads a project-local Lua module, uses inline math
and refers back to a labelled section from page two. The harness starts
each engine twice. The module counter must produce 41 and 42 on successive
pages and the second pass must resolve the section and page numbers.
The final auxiliary files matched byte for byte. Both pages passed the
same 50 dpi ink comparison. These two LuaLaTeX jobs are additional to
the 14 LuaTeX jobs above.

The optional `--opentype` check adds a one-page article with an
explicitly selected Latin Modern Roman face. It checks the active ID,
size, character width, glyph index, quad, embedded font type and text.
At 50, 96, 150 and 300 dpi the page matched LuaHBTeX pixel for pixel.

The separate `--luaotfload` check uses `--lua-large-modules` for an
INITEX job. It imports the installed `luaotfload`, `luaotfload-main`,
`lualibs` and `luaotfload-parsers` modules. It runs the installed LPeg
grammar on file, name and bracketed path requests and compares the
resulting lookup methods and features with LuaTeX. It also loads
`lua-uni-case` and checks case folding of the font family and Greek
sigma forms. To try the file lookup, save this input as
`requests.tex`.

```tex
\catcode123=1 \catcode125=2
\directlua{
  require("luaotfload")
  require("luaotfload-main")
  require("lualibs")
  require("luaotfload-parsers")()
  local r=lpeg.match(luaotfload.parsers.font_request,
                     "file:lmroman10-regular.otf:mode=node;+liga")
  texio.write_nl(r.lookup.." "..r.name.." "..tostring(r.features.liga))
}
\end
```

```sh
texrun --ini --program luatex --lua-large-modules -- requests.tex
```

The log should contain `file lmroman10-regular.otf true`.
This exercises the package parser independently of the native shaper.
With both `--luaotfload` and `--lualatex-format`, the harness also runs a
fresh process that restores the distribution format with
`--lua-large-modules`. On TeX Live 2023, this initializes the installed
loader. The test checks the global font and parser tables, looks up
`pre_linebreak_filter`, `hpack_filter`, `glyph_stream_provider` and
`define_font` with `callback.find`, and runs a file request through the
installed grammar. It then selects `cmr10` at 12 pt through the installed
`define_font` callback. The width and height of A are 589825 and 537394
scaled points and the quad is 786434, matching LuaHBTeX. The installed
`hpack_filter` processes `AV office`, including a kern and a ligature.
The box measures 3102043 scaled points on both engines. A second test
uses the paragraph primitive with a 64 pt line width and three copies
of the same text. With `pre_linebreak_filter` installed, both engines
produce three lines, height 1638399 and depth zero in scaled points.
The job ends before loading a document class.

With `--opentype` as well, the same job calls the installed `define_font`
with `file:lmroman10-regular.otf:mode=node;script=latn;+liga` at 10 pt.
It matches LuaHBTeX on the PostScript name, format, size, 821 character
entries and glyph indices and rounded dimensions of A, V, U+00E9 and
U+FB03. The package reads the font through the job's binary data channel.

A second process restores the format and makes this file the first
`\font` request. It does not prime the loader with a TFM or call
`define_font` from the input. The installed callback returns a table
which the engine validates and registers. `font.getfont` agrees with
LuaHBTeX on all 794 ordinary and 27 private-use slots, including the
glyph index, width, height and depth in scaled points. Earlier first
requests could return `nil` when overwriting a table entry during
iteration skipped other entries. The runtime now preserves traversal
when the keys stay the same. A separate run calling `define_font`
directly as the first request also returned a table with all 821 entries
matching LuaHBTeX.

The installed `hpack_filter` sees the protected glyphs of `AV ffi Café`.
Both engines produce a box of width 3185050, height 469238 and depth
14418 in scaled points. The job finishes with history zero. The test
checks the embedded Latin Modern Roman design, extracted Unicode text,
page dimensions and ink. LuaTeX rounds each native text run's origin to
`\pdfvariable decimaldigits` precision while preserving relative glyph
positions within the run. The first glyph's horizontal position rounds
from 71.99999 bp to 72 bp. The PDF containing this box matched LuaHBTeX
pixel for pixel at 50, 96, 150 and 300 dpi.

Automatic family selection through the installed font database and
general OpenType node processing remain open. The ordinary article
checks retain their default budget. The kernel uses OT1 for the default
family and the native shaper for explicit requests.
