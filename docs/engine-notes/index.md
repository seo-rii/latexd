# Indexes and glossaries: the crate `tex-index`

`crates/tex-index` does what the program MakeIndex does, as a library without file access. The
engine does not call it yet: today a document shows an index only if a finished `.ind` file comes
with the project.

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

## What is missing, most important first

1. **The engine does not make indexes.** Nothing in `tex-engine`, `latexd` or `tex-engine-wasi` uses
   the crate. The following is a plan; none of it has been tried.
   - *Session.* Add a module next to `crates/tex-engine/src/bibliography.rs` with the same shape:
     `update(...) -> Vec<Change>`, `messages()`, `sources()`. `Session::run` calls it where it calls
     `make_bibliographies()`; the loop goes on while one of them changes a file. Keep the last
     `Output` for each index and compare its `reads`, so that an unchanged index costs nothing.
   - *Which indexes.* Take the written files, not the package names:

     | Written | Style and options | Result |
     | --- | --- | --- |
     | `NAME.idx` | none; for `ltxdoc` `gind.ist` | `NAME.ind` |
     | `NAME.nlo` | `nomencl.ist` | `NAME.nls` |
     | `NAME.glo` of `ltxdoc` | `gglo.ist` | `NAME.gls` |
     | extensions in `\@newglossary{TYPE}{LOG}{OUT}{IN}` of the `.aux` file | style in `\@istfilename`; `-l` if `\@glsorder` is `letter` | as named there |

     A `.glo` file belongs to `glossaries` if the `.aux` file has `\@istfilename`, otherwise to
     `ltxdoc`. If the name in `\@istfilename` ends in `.xdy`, the document wants xindy: write a
     message, because there is no replacement for it. The table comes from the documentation of the
     packages and has not been checked with documents.
   - *imakeidx.* Its options (`options=-s x.ist`) are not in a file that it writes. Look for them in
     the command that it wants to run (`\write18`) or in the text that it puts into the transcript.
     This has not been looked at.
   - *Finished files.* If the project has an `.ind` file and the run writes no `.idx` file, the file
     stays as it is.
   - *Files.* Add a `FileKind` for `.ist` files in `host.rs`, and `makeindex/` in
     `texmf.rs::subtrees`. Styles can also be files that the document writes, as `glossaries` does,
     so look at the written files first.
2. **The daemon.** In `engine_backend.rs`, `collect_inputs` chains `session.bibliography_sources()`;
   chain the sources of the indexes in the same way and watch missing styles too, as for `Tex` and
   `Bib`. Messages need no new code in the daemon if `Session::messages` in `messages.rs` adds them
   with the prefix `MakeIndex: `. Show places only for styles of the project: the lines of an `.idx`
   file mean nothing to an author.
3. **The browser module.** Reruns and messages come with the session. The new kind of file must be
   added in `crates/tex-engine-wasi/src/files.rs` (name of the kind) and `src/bin/tex-files.rs` (list
   of kinds). `web/scripts/tex-files.mjs` needs the directories with styles: at least
   `makeindex/base`, `makeindex/latex` and `makeindex/nomencl`. After that, remove indexes from the
   limits in `web/apps/viewer/README.md`.
4. **Tests of the integration:** sessions with an index, a glossary and a nomenclature; an edit that
   moves an entry to another page and must end with the files of a clean run; whole documents compared
   with `pdflatex; makeindex; pdflatex`.
5. **Rare differences from MakeIndex** (see "Known differences"). Random files still differ in 7 % of
   the cases; the goal was none in 5000.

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
- `-g`: `"a "o "u "A "O "U` are the letter and `e`, `"s` is `ss`; this holds for the key, not for the
  printed text. If the replaced keys are the same, the larger bytes come first (`"a` behind `ae`).
  Otherwise small letters stand before capital ones, and at the first difference that is a blank
  against a small letter (`-gl`) the pages decide.
- Entries with the same texts compare by page, then by encapsulator if neither is a range, else by
  their line.

### Pages

- A run of three pages is a range; two are `1, 2`. With `|(` at the first of them or anything inside
  the range it is `1--2`. `1 2(` is `1, 2`; `1 2( 2)` is `1--2`; `1( 2) 3( 4)` is `1--4`.
- With `-r` only ranges of the document: `1( 1) 2` is `1, 2`, and `1b 2b` is `\b{1}, \b{2}`.
- `1( 2b 4)`: `\b{2}, 1--4` and a warning. The page also makes the range longer: `1( 3b` is
  `\b{3}, 1--3`. An extra `|(` does not: `1( 2(` is `1`.
- A second plain entry with the same page and encapsulator as the entry before is ignored.
- `1 1b`: both, "Conflicting entries". `1b 1)`: "Conflicting entries", then "Unmatched range closing".
- `i( 3)`: "are of different types"; `1-1( 2-1)` and `1-1( 1-1-1)`: "cross chap/sec breaks". The range
  goes on at the new page: `i( 2 3)` is `i, 2--3` with one warning. Only the first part decides about
  the type, and it is compared with the entry before: `i( 2( 3)` is `i--3`.

### Line breaks

- The length counts from the first byte of the item text, its line end included. After a break it is
  `indent_length` plus the bytes of `indent_space`, 18 by default.
- Pages move to the next line if the length would be more than `line_max` (72). For the last pages of
  an item with more than one group, `delim_t` counts too. For other groups with a suffix, the text
  without the suffix counts if it is longer.

### The option `-p`

- The start page goes behind the preamble as `setpage_prefix`, the argument, `setpage_suffix`; any text
  is accepted. `any`, `odd` and `even` take the number behind the last `[` of the `.log` file:
  `[7] [8a` gives 9, 9 and 10. Without a number nothing is written.

## Known differences

Each was seen with random files; the seeds are those of `--fuzz`.

- `tikzpingus/indexstyle.ist`: `\textit{Beta}:~~{` and `\see{x}{2-53}` have 72 bytes together, and
  MakeIndex breaks the line. The rule for `delim_t` above is not complete.
- `-p any` with `[12] [ 13]` gives 13 in MakeIndex and 14 here, although `[ 8]` alone gives 9 there.
  TeX does not write such spaces.
- A line end in `setpage_prefix` of a style is not counted in the lines written (seed 3).
- Numbers above 2147483647, as keys or pages, have another order (seeds 125, 135, 146).
- Entries with the same value but another text, `01` and `4294967297`, can appear with the other text
  (seed 110).
- After a page number with more than ten parts (see "Design decisions"; no longer in the random files).
- MakeIndex skips one more line than this crate after an unknown key before an empty line: with
  `x`, an empty line and `quote '+'`, the quote stays `"` (seed 1155).
- A last line that ends inside the keyword counts as accepted. With no other entry MakeIndex says
  `No valid index entries collected.` and ends with status 1; here the index is empty with status 0
  (seed 309).

## Checks

| Check | Result |
| --- | --- |
| `cargo test -p tex-index` | 11 tests pass: 1 for sorting, 9 cases, 1 with 400 random changes |
| `TEX_INDEX_FUZZ=0,20000 cargo test -p tex-index` | no panic; run before the last change to line breaks |
| `cargo clippy -p tex-index --all-targets`, `cargo fmt --check` | no warnings from this crate |
| Recorded cases with `compare_tex_index.py` | 8 of 8 the same |
| `compare_tex_index.py --styles` | 210 of 215 the same (43 styles with 5 sets of options); all 5 others are `tikzpingus/indexstyle.ist` |
| `compare_tex_index.py --fuzz 1500` | 1397 of 1500 the same (93.1 %). Others: 59 with another `.ind`, 29 with only another `.ilg`, 15 with another status. MakeIndex crashed or hung in 5, which count as the same |
| Order of two random keys, 20,000 pairs for each of ten sets of options | no difference |
| 300 random page lists with styles | no difference |

The last two used short programs that are not in the repository.

Not run: the tests of `tex-engine`, `latexd` and `tex-engine-wasi`, and
`scripts/compare_tex_engine.py`, because none of their files were changed; a build of `tex-index` for
WebAssembly; documents with indexes from beginning to end; `-i` with standard input against MakeIndex;
other locales; speed on large indexes.
