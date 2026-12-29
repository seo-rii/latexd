# Indexes and glossaries: the crate `tex-index`

`crates/tex-index` does what the program MakeIndex does, as a library without file access. Both
the daemon and the browser call it when using the TeX-compatible engine.

## What works

- The library `tex_index::run(&Files, &Options, Limits, &mut Read) -> Output`. The caller gives file
  contents through the callback `Read` (`FileKind::{Index, Style, Log}`). `Output` has the index
  (`ind`), the transcript (`ilg`), `messages` with file and line, the worst severity, all `reads`
  (missing files too) and the numbers of accepted and rejected entries.
- `Command::parse` reads the options of the command line: `-c -g -i -l -q -r -L -T -s -o -t -p`, also
  in one word (`-cgl`) and behind file names. A text with options from a package can go through it.
- All keys of style files, three levels, `@`, `|`, quoting, encapsulators, ranges, merged pages,
  Roman, alphabetic and composite page numbers, word, letter and German order, headings, line
  breaks, and the transcript with its counts and warnings.
- `cargo run -p tex-index --example indexrun -- ARGUMENTS` works like `makeindex`. Styles come from
  the current directory and the directories in `INDEXSTYLE`; `kpsewhich` is not asked.
- `scripts/compare_tex_index.py` compares it with an installed MakeIndex: recorded cases
  (`--record`), installed styles (`--styles`) and random files (`--fuzz COUNT --seed N`).

## In the daemon and the browser

The [session](../../crates/tex-engine/src/session.rs) runs the [index
adapter](../../crates/tex-engine/src/indexes.rs) after each TeX pass. The adapter
selects inputs among that pass's written files. Generated results stay in memory.
When TeX has read a different version of a result, the session makes another pass.

| Written | Style and options | Result |
| --- | --- | --- |
| `NAME.idx` | Default style, or `gind.ist` for `ltxdoc` | `NAME.ind` |
| `NAME.nlo` | `nomencl.ist` | `NAME.nls` |
| `NAME.glo` without a glossary style | `gglo.ist` | `NAME.gls` |
| `NAME.IN` from `\@newglossary{TYPE}{LOG}{OUT}{IN}` in `NAME.aux` | `\@istfilename` selects the style and `\@glsorder{letter}` enables `-l` | `NAME.OUT` |

The engine recognizes options such as `-s other.ist` from an `imakeidx` reminder
or a refused `\write18` in the transcript. A single line may name multiple
`.idx` files written in this pass. Single or double quotes may enclose a whole
argument, including spaces. For example, `makeindex -o "all terms.ind" a.idx b.idx`
combines two indexes. The generated file follows the first input unless the
request specifies a relative `.ind` output. A relative `.ilg` transcript name
is also accepted. No shell command runs.

The adapter rejects missing or duplicate inputs, conflicting output paths,
standard input and shell syntax. Changing an input, its position or its
assignment to a combined output invalidates the result. Xindy styles (`.xdy`)
produce a diagnostic.

An unchanged request keeps the last result when all inputs read by the tool still
agree. These include a missing style and the TeX transcript for page numbering
options that depend on it. The document may itself write a style. Otherwise,
the host tries the project and then `makeindex/` in the TeX trees. The daemon
watches for newly added styles. Both frontends show MakeIndex diagnostics, with
source positions for project styles. If an input disappears or MakeIndex cannot
produce the result, a finished file supplied by the project is visible again.

## Remaining work

- Handle reminders that span lines. A package may still print its rerun reminder.
  Escapes and shell substitutions are outside the supported literal arguments.
- Compare other locales and measure more large indexes with real styles.
- Keep reference failures separate from differences. See [known differences](#known-differences)
  for the cases where a single reference output cannot serve as a stable oracle.

## Design decisions

- **A library first, like `tex-bibtex`.** The same code runs in the daemon, on the command line and
  in the browser, and the list of `reads` tells when an index must be made again.
- **Independent implementation.** It follows the manual page and runs of the installed program with
  test files. No source code of MakeIndex was opened. The manual page itself is not installed on the
  machine used, so the keys and defaults were confirmed by such runs.
- **The sorting algorithm is copied in its behaviour, not only in its result.** The transcript has the
  number of comparisons, and entries that compare as equal stay in the order that the algorithm
  leaves. `sort.rs` is a quicksort whose limits were found from the counts.
- **Bytes, not characters.** MakeIndex works on bytes, and a UTF-8 text sorts by its bytes.
- **Limits.** `Limits::output` bounds the index and the messages. Broken files end with messages.
- **Differences on purpose.** `-L` and `-T` use the order of bytes, as MakeIndex does in the locale
  `C`. After a page number with more than ten parts MakeIndex stops splitting entries at `!`, `@` and
  `|`; that is not copied. An empty `page_precedence` crashes MakeIndex; here it does not.

## Facts measured with MakeIndex 2.17 (TeX Live 2023, locale C)

`1( 2 3)b` means entries of one key on the pages 1, 2 and 3 with `|(`, nothing and `|)b`.

### Transcript

- Dots: one for each accepted key of a style; before entry 1, 1001, 2001, ... when reading and when
  writing; at comparison 1, 1501, 3001, ...
- Comparisons for n entries in order, n = 1 to 16: 0 2 4 9 11 15 17 22 27 30 33 38 43 46 49 55; 99: 577;
  1001: 9019; 5002: 57755. Reversed, 16: 56.
- A message starts with a line end unless another message came directly before. Only dots and
  comparisons end this state: a message after `Generating output file x.ind...` can stand on that line.
- "accepted" for a style is the number of keys minus errors and can be -1.
- The number of lines written does not count line ends in `delim_0/1/2/n/t` and `indent_space`. It
  does count those in items, headings, `group_skip`, preamble, postamble and before `indent_space`.
- A page counter written for `-p` adds two lines by default. Both `setpage_prefix` and
  `setpage_suffix` replace this count with the number of line ends in their own value.
  The last assignment wins. Line ends in the page argument have no effect on this count.
- The line number in a warning is that of the output at that moment. For "Conflicting entries",
  "Illegal range formation" and "Inconsistent page encapsulator" the pages before it are written first.
- Without accepted entries: `Nothing written in x.ind.` and an empty `.ind` file, status 0.

### Styles

- Keys are read without regard to case. The byte behind a key is taken as well, so an unknown key
  directly before a line end also skips the next line.
- `page_precedence` and "Quote and escape symbols must be distinct" are looked at once, at the end of
  the file, in this order. `page_precedence "rnx"` with four line ends gives the error in line 5.
- With `level '>` and a line end instead of the closing quote, that line end is not counted.
- Without a style, the values of page kinds start at r 0, R 10000, n 20000, a 20026, A 30026. With any
  style, even one without `page_precedence`, they follow the order `rnaRA`: r 0, n 10000, a 20000,
  R 20026, A 30026. So `V` stands before `1` without a style and behind `c` with one.
- After an error in `page_precedence` the offsets without a style count, but the whole text appears in
  messages: `Illegal page number ? or page_precedence rnx.`
- `item_01` and `item_12` are used only if the entry before is a single one: with `a` on page 1, `a!b`
  starts with `item_01`; with `a` on pages 1 and 2 it starts with `item_1`.
- `suffix_2p`, `suffix_3p` and `suffix_mp` replace `delim_r` and the last number for a distance of 1, 2
  and more. With only `suffix_mp`, `1 2` stays and `1 2 3` is `1mp`.

### Entries

- `"` protects the next character and vanishes; `\"` is no quote; `\\"!` is one. `\!` does not protect.
- `a@`, `a!`, `a!!`, `a!@`, `a!b!` lose their empty parts. `!a`, `@b`, `|b`, `a!@b` are "Illegal null
  field". `a!b!c!` is "Extra `!' at position 6".
- The first argument can have 10239 bytes, the second 98.
- A last line without line end inside an argument gives "First argument too long (max 10240)" or
  "Second argument too long (max 99)", not "Incomplete".
- `-c` makes one space of blanks and removes them at the ends of each field, also behind `\` (`a\ `
  gives `a\`), but not blanks protected by `"`.

### Order

- Symbols, then keys that start with a digit but are no numbers, then numbers, then everything else;
  with `-g` numbers come last. All bytes from 128, spaces and control characters are "everything else".
- Word order compares lower-case bytes; equal texts compare as they are, so `A` stands before `a`.
- Letter order skips one space on each side before each comparison, not all of them. Tabs count.
- German order expands umlauts in the sort key and keeps the original spelling for
  display unless an explicit display field is supplied. In `-gl` order a space
  against a lower-case letter can keep the left entry first in either direction.
- In the C locale both `-L` and `-T` compare bytes. Only `-T` separates headings
  for initials of opposite case.
- A short top-level key with a trailing blank can follow its child in letter
  order. When this happens the writer emits an empty subitem.
- Entries with the same texts compare by page, then by encapsulator if neither is a range, else by
  their line.

### Pages

- A run of three pages is a range; two are `1, 2`. With `|(` at the first of them or anything inside
  the range it is `1--2`. `1 2(` is `1, 2`; `1 2( 2)` is `1--2`; `1( 2) 3( 4)` is `1--4`.
- With `-r` only ranges of the document: `1( 1) 2` is `1, 2`, and `1b 2b` is `\b{1}, \b{2}`.
- `1( 2b 4)`: `\b{2}, 1--4` and a warning. The page also makes the range longer: `1( 3b` is
  `\b{3}, 1--3`. An extra `|(` does not: `1( 2(` is `1`.
- Duplicate entries are marked when compared during sorting. A range marker
  can separate the pair in the resulting list. Equal entries that were never
  compared can both survive.
- Single-letter Roman page numbers use the preceding page context across files.
  A composite page takes its type from the first field.
- `1 1b`: both, "Conflicting entries". `1b 1)`: "Conflicting entries", then "Unmatched range closing".
- `i( 3)`: "are of different types"; `1-1( 2-1)` and `1-1( 1-1-1)`: "cross chap/sec breaks". The range
  goes on at the new page: `i( 2 3)` is `i, 2--3` with one warning. Only the first part decides about
  the type, and it is compared with the entry before: `i( 2( 3)` is `i--3`.

### Line breaks

- The length counts from the first byte of the item text, its line end included. After a break it is
  `indent_length` plus the bytes of `indent_space`, 18 by default.
- The terminator `delim_t` is printed after an item and its length counts towards the next
  item in the same group. The count resets at a group boundary, even with no heading
  and an empty `group_skip`. It also resets between levels of the same new entry.
- Pages move to the next line if the length would exceed `line_max` (72). Count the printed
  page text, including the encapsulator and any suffix that replaces the end of a range.

### The option `-p`

- The start page goes behind the preamble as `setpage_prefix`, the argument, `setpage_suffix`; any text
  is accepted. `any`, `odd` and `even` take the number behind the last `[` of the `.log` file:
  `[7] [8a` gives 9, 9 and 10. Without a number nothing is written.

## Known differences

- The implementation deliberately bounds composite page numbers to ten parts.
- In the 5,000-case run, 17 MakeIndex invocations did not finish normally.
  The comparison still fails incomplete runs and never records their partial files.
- In one independent rerun, seed 278 had a different range. On 32 repeats of
  that input, MakeIndex 2.17 printed `\bf{8--5}` 31 times and `\bf{8}` once.
  The Rust writer produced the first form 32 times.
- In another independent rerun, seed 4354 differed. In a separate series
  of 512 runs, MakeIndex wrote `\see{x}{a1}` and 20 warnings 509 times,
  and `\see{x}{a1--m}` and 18 warnings three times. The Rust writer produced
  the first form in all 512 runs.
- Each of those two fresh comparisons matched 4,982 of the 4,983 completed
  inputs. The comparator always requires equality and does not retry a mismatch.
- With a named transcript, `indexrun` prints elapsed time on the terminal.
  MakeIndex echoes progress and diagnostics there. Compare the saved `.ilg`
  after discarding the program banner.

## Checks

| Check | Result |
| --- | --- |
| `cargo test -p tex-index` | 37 tests pass |
| `TEX_INDEX_FUZZ=0,20000 cargo test -p tex-index` | no panic |
| `cargo clippy -p tex-index --all-targets`, `cargo fmt --check` | no warnings from this crate |
| Recorded cases with `compare_tex_index.py` | 9 of 9 the same |
| `compare_tex_index.py --styles` | All 205 trials in a TeX Live 2023 installation and all 235 in a TeX Live 2025 installation agree, including all five option sets for `tikzpingus/indexstyle.ist` |
| `compare_tex_index.py --fuzz 5000` | At `835a7afe`, 4,886 agreed, 75 differed in `.ind` and 22 only in `.ilg`. After `0816c2ef`, all 4,983 completed cases matched the saved reference outputs. The 17 incomplete references are excluded from this count. |
| `compare_tex_index.py --seeds crates/tex-index/tests/regression-seeds.txt` | All 97 previous differences matched in a fresh TeX Live 2023 comparison. The file lists only seeds from completed comparisons. |
| Standard input with `indexrun` | Eight checks in the C locale, including `-i` with named files, empty input and a 100,000-entry index, matched the exit status, index and transcript after banner removal. |
| Order of two random keys, 20,000 pairs for each of ten sets of options | no difference |
| 300 random page lists with styles | no difference |

The last two used short programs that are not in the repository.

## Integration checks

- `cargo test -p tex-engine -p tex-engine-wasi --lib -- index glossary`
  checks the session and browser module. It covers changed page numbers, default
  and custom styles, fallback files, style edits, invalid paths and Xindy.
- `cargo test -p latexd --lib engine_backend::tests::index_entries_follow_the_page_of_their_write`
  uses the installed LaTeX format inputs and `makeidx`. The test moves an
  entry to another page and compares the result with a fresh project.
- A three-page article with `imakeidx`, `nomencl`, `glossaries` and acronyms
  settled in two passes. On TeX Live 2025 with English hyphenation and
  Computer Modern fonts, the generated `.ind`, `.nls`, `.gls` and `.acr`
  matched the files produced by MakeIndex 2.17 byte for byte. The final
  text and all three 72 dpi page rasters matched pdfTeX. Both programs
  reported the three unused `lethead_` keys of `nomencl.ist`.
- The WASI module built with Rust 1.94 ran the same article in the viewer's
  WebAssembly adapter under Node. The text and three rasters matched pdfTeX.
  An edit to the project style changed the index page and kept the first
  page. The style of the nomenclature came from the packed TeX files.
