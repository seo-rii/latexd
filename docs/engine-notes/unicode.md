# The XeTeX profile of tex-engine: Unicode core

`Config::program` chooses between `Program::PdfTex` and `Program::XeTex`. This file
describes the state of the XeTeX profile below the level of fonts: characters, tokens,
tables, input, messages, primitives and the page file. The reference is
`xetex -no-pdf -ini -etex` of TeX Live 2023 (XeTeX 0.999995).

The profile reads, stores and prints Unicode text and sets text in TFM fonts.
It builds and reloads the installed plain and LaTeX formats.

## What works

- **Tokens** are `command << 21 | character` in both profiles. `MAX_CHAR` is 0x10FFFF.
- **Input**: UTF-8 with the replacement of invalid bytes and its warning, byte order
  marks, UTF-16, raw bytes, 8-bit encodings by name, NFC and NFD
  (`\XeTeXinputnormalization`), a change of the encoding from the next line on
  (`\XeTeXinputencoding`) and for later files (`\XeTeXdefaultencoding`).
- **`^^` notation** with two to six marks, in text and in names.
- **Names**: control sequences and active characters with characters above 255.
- **Codes**: `\catcode`, `\lccode`, `\uccode`, `\sfcode`, `\mathcode`, `\delcode` and
  `\XeTeXcharclass` for all characters, with grouping and `\global`.
- **Printing** to terminal, log, `\write` files and strings, with the line lengths, the
  context lines and the length of long token lists of XeTeX.
- **Primitives**: the shared ones under their XeTeX names (`\strcmp`, `\mdfivesum`,
  `\filesize`, `\creationdate`, `\ifprimitive`, `\XeTeXprotrudechars` ...), and
  `\XeTeXversion`, `\XeTeXrevision`, `\Uchar`. Those of pdfTeX that XeTeX lacks are
  undefined.
- **Page file**: XDV with identification byte 7, the comment `XeTeX output` and the
  special `pdf:pagesize` on every page. In the recorded programs it has the same bytes as
  the file of xetex.
- **Hyphenation** keeps the 256 byte codes and ranks the other letters of the
  patterns in sorted order. A letter outside this alphabet stops a match. Exception
  keys use the original lowercase codes. Each language can save its lowercase
  mapping with `\savinghyphcodes`, including sparse runs above 255.
- **Formats** store these tables and the codes above 255. The 8-bit format has
  no extra alphabet and retains its pattern limit. Both profiles allocate the
  construction hash table in proportion to the number of nodes.
- `\Ucharcat` expands to a token of the requested category. `\Umathcode` and
  `\Umathcodenum` and their XeTeX aliases support the extended math code, including
  the active marker. Defining these lets the kernel load Unicode data.
- A session test replaces a Korean control sequence with one of a different UTF-8
  length and compares pages and source positions with a clean run.
- `texrun --program xetex --ini` and `compare_tex_engine.py --program xetex [--record]`;
  the test `transcripts_and_xdv_files_equal_those_of_xetex` runs the programs in
  `tests/programs/xetex`.

## Checking the installed formats

    cargo build -p tex-engine --features opentype --example texrun
    python3 scripts/compare_xetex_formats.py --opentype --fontspec --math

The script builds plain and LaTeX with each engine, starts a fresh process with
each saved format and checks the Cyrillic lowercase and Hangul category codes.
Both two-page XDV files matched the local reference byte for byte with TeX Live
2023 and again with TeX Live 2025 including 51 additional language definitions.
The first LaTeX fixture requests OT1 before loading the class. With
`--opentype` the script adds default TU fonts, accents, a ligature and math.
`--fontspec` tests family selection by name. The reference uses a private
fontconfig index of the Latin Modern Roman directory located by kpsewhich.
`--math` loads `unicode-math` and checks scripts, sums, fractions, radicals
and accents across two pages. The five XDV files matched all 468, 532,
2,800, 1,748 and 3,228 bytes respectively against TeX Live 2023. Twelve INITEX programs also
match XeTeX 0.999995, including diagnostics for invalid categories and codes.

Unicode math characters can be given directly or as definitions, with
separate class, family and character fields or a signed packed integer.
This covers `\Umathchar`, `\Umathcharnum`, `\Umathchardef`, `\Umathcharnumdef`
and their XeTeX aliases, including scripts and the value read by `\the`.
A Unicode definition remains distinct from a classic `\mathchardef` even
when both name the same character. `\Udelcode` stores the marker
`1 << 30` plus `family << 21` and the character. `\Udelcodenum` reads
and writes the full signed value. `\Udelimiter`, `\Uradical` and
`\Umathaccent` work with TFM and native glyphs. The corresponding XeTeX names
are aliases. The OpenType profile builds tall delimiters and radicals and
wide upper and lower accents from the available MATH parts. All three style
sizes accept families 0–255 in XeTeX. Tests use TFM and native fonts, including
a supplementary character in family 255 and a scripted character in family 16.

When `\XeTeXinterchartokenstate` is positive, a transition between two
`\XeTeXcharclass` values inserts the corresponding `\XeTeXinterchartoks`
before the right character. Class 4095 marks the edges of a run and 4096
does not replace the previous class. A deferred character resumes once
after the inserted tokens. Both TFM and native tests compare XDV and logs
with XeTeX, including a transition across an ignored character, a macro,
`\char` and local register changes.

## What is missing, most important first

1. **Remaining primitives.** Variation axes and
   AAT feature selectors are separate from the [OpenType queries](opentype.md).
2. **Mathematics.** Device and variation adjustments for scripts still
   need reference checks. See [corner kerns](opentype.md#mathematical-fonts).
3. **Parameters without effect.** These can be set and read, but nothing uses them:
   `\XeTeXtracingfonts`,
   `\XeTeXinterwordspaceshaping`,
   `\XeTeXupwardsmode`.
4. **Native fonts.** The optional OpenType feature shapes single-direction
   words. With `\XeTeXlinebreaklocale`, the default Unicode rules supply
   paragraph breaks. Locale-specific tailoring and mixed directions remain open.
5. **Speed.** The additional instruction count is below 2% on the three
   follow-up fixtures below. Other workloads can differ.
6. **Small differences**: two surrogates in a row (`^^^^d800^^^^dc00`) are printed as
   two characters; xetex prints the character U+10000. Characters above 0xFFFF do not fit
   into character nodes; that has no effect with TFM fonts, which lack them.
7. The 8-bit programs in `tests/programs` have not been run through xetex.

## Design decisions

- **One token layout for both programs.** The same code serves both, and the pdfTeX
  profile needs no second build. `CS_TOKEN_FLAG` is `(16 << 21) - 1`. Format files store
  short tokens, so formats became smaller, not larger.
- **The input buffer holds bytes.** `get_next` decodes UTF-8 when `Engine::unicode` is
  set. Source positions stay byte offsets of the file. For lines that were converted or
  normalized, `InFile::converted` keeps the origin of every byte.
- **Codes above 255 are in `CharCodes`** (`charcodes.rs`), behind the last place of the
  table of equivalents, with pages of 512 characters that exist only if a code was set.
  `define`, the save stack and grouping work with such places like with all others.
  `Engine::code(base, c)`, `entry` and `set_entry` are the access functions, and
  `code_place(base, c)` gives the place. A table of 1.1 million entries for each kind
  would have cost memory in every snapshot.
- **Names of one character above 255** are in the hash table as UTF-8; active characters
  have the byte 0xFF in front, which UTF-8 never contains. `character_of(p)` tells what a
  control sequence stands for.
- **Strings are UTF-8** in the pool, with surrogates allowed. `append_char` adds a
  character, `append_byte` a byte of a file name; `pool_character` reads one.
- **Encodings are the cargo feature `encodings`** (default), with `encoding_rs` and
  `unicode-normalization`. Both are pure Rust. Without it, only UTF-8, UTF-16, bytes and
  the tables in `encoding.rs` remain.
- **Every program has its own list of primitives** (`extended_primitives` in
  `xetexcodes.rs`), made from the shared list by names to change, to keep and to drop. A
  primitive that is not implemented is not in the list: "Undefined control sequence" is
  better than a wrong answer.
- **Format files** use version 4 for the byte profile, version 8 for XeTeX and
  version 9 for XeTeX with OpenType, which also stores the line break mode.
  `format_key` covers both versions and primitive lists. `Engine::from_format` takes
  the program from the file.

### Mathematics and planned extensions

- The code tables hold the
  number of `\Umathcodenum` (`family << 24 | class << 21 | character`); a noad field keeps
  the low 16 bits of the character in `b1` and `family | plane << 8` in `b0`; `\Umathcode`
  and `\Umathcodenum` have separate assignment and lookup semantics.
- Native words use whatsit nodes with an index into a table of shared words.
- The sparse table after the character codes stores inter-character token
  registers followed by the extra 240 fonts per style. Classic slots stay in
  `eqtb`. Tail comparison checks the tokens by value and maps font numbers
  across snapshots, including saved entries for active groups.

## Facts measured with xetex

All were found by running small programs with `xetex -no-pdf -ini -etex`.

### Primitives

- INITEX with e-TeX has 498 control sequences of several letters, pdfTeX 549. Without
  `-etex` there are 379 and 480.
- `\meaning` of the `\XeTeXmath...` and `\XeTeXdel...` synonyms shows the `\U...` name.
- Shared with pdfTeX under the same name: `\pdfsavepos`, `\pdflastxpos`, `\pdflastypos`,
  `\pdfpagewidth`, `\pdfpageheight`, `\expanded`, `\ifincsname`, `\lpcode`, `\rpcode`,
  `\leftmarginkern`, `\rightmarginkern`. Absent: `\efcode`, `\kn..code`, `\stbscode`,
  `\shbscode`, `\tagcode`, `\letterspacefont`, `\quitvmode`, all others with `pdf`.
- `\ignoreprimitiveerror` is in neither program.

### Codes

| Input | Result |
| --- | --- |
| initial values from 256 on, also U+FEFF, U+FFFF, U+D800 | `\catcode` 12, `\lccode` and `\uccode` 0, `\sfcode` 1000, `\Umathcodenum` the character, `\delcode` -1, class 0 |
| `\the\Umathcodenum` of `a` and `1` | "1E00061 and "E00031 |
| `\mathcode256="8000`, then `\Umathcodenum` | "1FFFFF |
| `\the\mathcode256` | "Extended mathchar used as mathchar (256)." help: "A mathchar number must be between 0 and "7FFF.", "I changed this one to zero." |
| `\the\Umathcode256` | "Can't use \Umathcode as a number (try \Umathcodenum)." help: "\Umathcode is for setting a mathcode from separate values;", "use \Umathcodenum to access them as single values."; the value is 0. The same for `\Udelcode` |
| `\catcode"110000` | "Bad character code (1114112)." help: "A Unicode scalar value must be between 0 and "10FFFF.", "I changed this one to zero." |
| `\lccode"4E00="110000` | "Invalid code (1114112), should be in the range 0..1114111." |
| `` \XeTeXcharclass`a=4097 `` | "Bad character class (4097)." help: "A character class must be between 0 and 4096.", "I changed this one to zero." 4096 is accepted |
| `\textfont256` | "Bad math family (256)." help: "Since I expected to read a number between 0 and 255," ... |
| `\mathchardef` with 32768 | "Bad mathchar (32768)." help: "A mathchar number must be between 0 and 32767." |
| `\Umathchardef\g=1 2 "1F600 \show\g` | `\Umathchar"1"2"1F600`; `\the\g` is 35780096 |
| `\chardef\g="1F600 \show\g` | `\char"1F600` |

### Characters in names and in `^^` notation

- One-character names from 256 to 0xFFFF behave like those below 256. From 0x10000 on
  they behave like longer names: in token lists a space follows, and `` `\X `` is an "Improper
  alphabetic constant".
- The number of equal marks (category 7), up to six, tells how many lowercase hexadecimal
  digits follow. If they do not follow, the rule for two marks applies. A value above
  10FFFF is not a character; the first mark stays.
- `\endlinechar` has an effect only up to 255, `\escapechar` and `\newlinechar` for all
  characters.

### Printing

- In `^^` form: 0 to 31 and 127 to 159. All others are written as UTF-8.
- Lines are broken after 79 characters, whatever their width or length in bytes. Lines of
  `\write` files are not broken.
- The limit for a long token list ("Runaway argument", `\ETC.`) counts bytes of UTF-8;
  context lines count characters (`tests/programs/xetex/runaway.tex`).
- Context lines keep 16 bits of a character: U+1F600 is shown as U+F600.
- "Missing character: There is no é ("E9) in font cmr10!" has the code at every value of
  `\tracinglostchars`, also for ASCII; pdfTeX has it only in the error of value 3.

### Input encodings

- Without a declaration, FE FF and FF FE mean UTF-16, EF BB BF is skipped, all else is
  UTF-8. `utf16` means little endian. An explicit `utf16` keeps the mark as U+FEFF.
- Invalid UTF-8: a continuation byte alone is the character with this number, without a
  warning. F8 to FF give U+FFFD. A sequence that ends early gives U+FFFD for the bytes
  so far, one above 10FFFF gives one U+FFFD. Overlong forms and surrogates are accepted.
  Each U+FFFD has the message "Invalid UTF-8 byte or sequence at line N replaced by
  U+FFFD."; other encodings have no message.
- An unknown name gives "Unknown encoding `nonsense'; reading as raw bytes" and has that
  effect. `auto` is an error for `\XeTeXinputencoding`.
- The name is read like a file name, with an optional `=`, quotes or braces.
- `cp949` maps the backslash to a won sign, `windows-949` does not.
- `\XeTeXinputnormalization`: 1 is NFC, 2 is NFD, all other values change nothing and
  are stored as they are.

### Others

- `\strcmp` compares UTF-16: U+FFFF is greater than U+10000. `\mdfivesum` uses UTF-8.
- XDV: `F7 07`, the numbers of DVI, then `XeTeX output 2026.12.29:0335`. After each `bop`
  comes the special `pdf:pagesize default`, or `pdf:pagesize width 100.0pt height 200.0pt`
  if `\pdfpagewidth` and `\pdfpageheight` are both set. The numbers do not depend on
  `\mag`. The last identification byte is 7 as well.

## Earlier checks before the format tests

Passed, on the last state:

- `cargo test -p tex-engine`: 153 unit tests, the programs of pdfTeX and of XeTeX, the
  TRIP test and the test of the formats; none failed or ignored.
- `compare_tex_engine.py` against the installed pdftex: 76 of 76 programs give the same
  transcript and DVI file.
- `compare_tex_engine.py --program xetex`: 5 of 5 (`encodings`, `hyphens`, `runaway`,
  `tfm-text`, `unicode-input`). Further unrecorded programs about names, printing, 8-bit
  and UTF-16 encodings and normalization also agree, except for the pair of surrogates
  above.
- `cargo fmt --check`; `cargo check` of `latexd` and `tex-engine-wasi`, of
  `tex-engine-wasi` for `wasm32-wasip1`, and of `tex-engine` without default features.
- The pdfTeX profile typesets a LaTeX document of 512 pages to the same PDF file, byte for
  byte, and the same transcript as before.

Speed of the pdfTeX profile, before the change of the tokens and now:

| | before | now |
| --- | --- | --- |
| instructions, empty LaTeX document (cachegrind) | 889.8 million | 920.1 million (+3.4 %) |
| instructions, medium LaTeX document | 2089.4 million | 2152.8 million (+3.0 %) |
| user time, 512 pages, best of 5 | 1.366 s | 1.395 s (+2.1 %) |
| user time, LaTeX format, best of 3 | 4.364 s | 4.586 s (+5.1 %) |
| LaTeX format file | 6,914,084 bytes | 6,867,383 bytes |

Other programs ran at the same time, so the user times are uncertain: an earlier pair of
measurements had 6.076 s and 4.592 s for the format, 1.463 s and 1.421 s for the document.
Of the instructions, 23.3 million come from the new tokens, all of them in the loading of
the format; the rest comes from the Unicode profile.

### Follow-up on byte-profile startup

Cachegrind instruction counts with Rust 1.94.0, one build per revision.
The fixtures were made for this comparison. Their absolute counts are
not comparable with the preceding table.

| LaTeX input | Before 21-bit tokens (1a8cff79) | Wide tokens (8d64ffb9) | Fast integer reader on 8d64ffb9 | e475df55 | Change vs first |
| --- | ---: | ---: | ---: | ---: | ---: |
| Hi | 891,365,483 | 915,351,964 | 868,860,576 | 869,014,461 | −2.51% |
| 220 paragraphs | 1,022,054,935 | 1,048,138,774 | 1,001,558,144 | 1,002,281,554 | −1.93% |
| 2,200 paragraphs, 74 pages | 2,227,829,763 | 2,278,185,449 | 2,231,557,985 | 2,236,012,119 | +0.37% |

With the family, script and line breaking changes at `c03f6750`,
the three counts were 872,015,199 (−2.17%), 1,006,329,600 (−1.54%) and
2,251,291,347 (+1.05%) relative to `1a8cff79`. The byte-profile format
and both shorter PDFs still matched the optimized baseline byte for byte.

With the optional Lua profile disabled at `989244c6`, the same fixtures
took 871,391,151, 1,005,613,132 and 2,250,524,338 instructions, respectively.
The largest increase over `1a8cff79` was 1.02%. With the same font map
location and existing auxiliary files, the format and all three PDFs and
logs matched the previous run byte for byte.

The optimization in 3b63f22d reads short integers in a single checked
slice. PDFs and transcripts were identical with and without this change
at the same base. The final recheck compared the format and the first
two PDFs byte for byte. The new transcript lists map and font files.
The 74-page fixture was rechecked for instruction count only.
XeTeX speed and the cost of adding optional encodings and OpenType to
the browser module are still unmeasured.
