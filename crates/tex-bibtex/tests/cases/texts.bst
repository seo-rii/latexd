% Strange texts, for which the manuals do not say what happens.
ENTRY { title } { } { label }

FUNCTION {show} { "<" swap$ * ">" * write$ newline$ }

READ

FUNCTION {texts}
{
  % Ties at the end of a group.
  "Hansen, B H" #1 "{f~}" format.name$ show
  "Hansen, B H" #1 "{f.~}" format.name$ show
  "Hansen, B H" #1 "{ff~}" format.name$ show
  "Hansen, B H" #1 "{ff~~}" format.name$ show
  "Hansen, B H" #1 "{~~}" format.name$ show
  "Hansen, B H" #1 "{f}{~}" format.name$ show
  "Hansen, B H" #1 "{f.}{ll~}x" format.name$ show
  "Hansen, B H #" #1 "{f}" format.name$ show
  "Hansen, B H #" #1 "{f~}" format.name$ show
  "Hansen, #1-2" #1 "{f.}{ll{}}" format.name$ show
  % Words of a name.
  "a {b}~{" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "{b},d{" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "a},b" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "a}{b,c}d,e" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "/\-} b" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "A{-}B c{-}D" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "Jean-{\'E}-luc de-la-Tour" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "," #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "{\ae b} C" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "C {\AE b} D" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "1 2 b 3" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "A-b-C" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "von" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "Von der B" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  "a b C d E" #1 "{ff}|{vv}|{ll}|{jj}" format.name$ show
  % Braces that BibTeX still counts later.
  "{{\'A}}lvarez, {{\'I}}" #1 "{ll~}{l~}" format.name$ show
  "{{\'A}}lvarez, {{\'I}}" #1 "{l~}" format.name$ show
  "{{\'A}}lvarez, {{\'I}}" #1 "{f~}{ll~}{l~}" format.name$ show
  "a{\a" #1 "{ll~}" format.name$ show
  "{\ab}{\" #1 "{ll~}" format.name$ show
  % A colon before the next title.
  "Colon: And More:" "t" change.case$ show
  " And Again" "t" change.case$ show
  "X:" "t" change.case$ show
  "{}" "u" change.case$ show
  " And Again" "t" change.case$ show
  ": {B} C" "t" change.case$ show
  "{:} B" "t" change.case$ show
  "A:B" "t" change.case$ show
  % Special characters without an end.
  "{\L" "l" change.case$ show
  "{\L" "u" change.case$ show
  "{\L" purify$ show
  "{\L" #3 text.prefix$ show
  "{\L" text.length$ int.to.str$ show
  "{\L" width$ int.to.str$ show
  "{\L X" "l" change.case$ show
  "{\L X" "u" change.case$ show
  "{\L X" purify$ show
  "{\L X" #3 text.prefix$ show
  "{\L X" text.length$ int.to.str$ show
  "{\L X" width$ int.to.str$ show
  "{\OE" "l" change.case$ show
  "{\OE" "u" change.case$ show
  "{\OE" purify$ show
  "{\OE" #3 text.prefix$ show
  "{\OE" text.length$ int.to.str$ show
  "{\OE" width$ int.to.str$ show
  "{\'e" "l" change.case$ show
  "{\'e" "u" change.case$ show
  "{\'e" purify$ show
  "{\'e" #3 text.prefix$ show
  "{\'e" text.length$ int.to.str$ show
  "{\'e" width$ int.to.str$ show
  "a}b{" "l" change.case$ show
  "a}b{" "u" change.case$ show
  "a}b{" purify$ show
  "a}b{" #3 text.prefix$ show
  "a}b{" text.length$ int.to.str$ show
  "a}b{" width$ int.to.str$ show
  "{\relax AB C" "l" change.case$ show
  "{\relax AB C" "u" change.case$ show
  "{\relax AB C" purify$ show
  "{\relax AB C" #3 text.prefix$ show
  "{\relax AB C" text.length$ int.to.str$ show
  "{\relax AB C" width$ int.to.str$ show
  % Substrings.
  "abcdef" #-7 #-1 substring$ show
  "abcdef" #-7 #0 substring$ show
  "abcdef" #-7 #2 substring$ show
  "abcdef" #-7 #99 substring$ show
  "abcdef" #-6 #-1 substring$ show
  "abcdef" #-6 #0 substring$ show
  "abcdef" #-6 #2 substring$ show
  "abcdef" #-6 #99 substring$ show
  "abcdef" #-2 #-1 substring$ show
  "abcdef" #-2 #0 substring$ show
  "abcdef" #-2 #2 substring$ show
  "abcdef" #-2 #99 substring$ show
  "abcdef" #0 #-1 substring$ show
  "abcdef" #0 #0 substring$ show
  "abcdef" #0 #2 substring$ show
  "abcdef" #0 #99 substring$ show
  "abcdef" #1 #-1 substring$ show
  "abcdef" #1 #0 substring$ show
  "abcdef" #1 #2 substring$ show
  "abcdef" #1 #99 substring$ show
  "abcdef" #5 #-1 substring$ show
  "abcdef" #5 #0 substring$ show
  "abcdef" #5 #2 substring$ show
  "abcdef" #5 #99 substring$ show
  "abcdef" #7 #-1 substring$ show
  "abcdef" #7 #0 substring$ show
  "abcdef" #7 #2 substring$ show
  "abcdef" #7 #99 substring$ show
  % Lists.
  "" num.names$ int.to.str$ show
  " " num.names$ int.to.str$ show
  "and" num.names$ int.to.str$ show
  "a and b" num.names$ int.to.str$ show
  "a and and b" num.names$ int.to.str$ show
  " and a and " num.names$ int.to.str$ show
  "a {and} b" num.names$ int.to.str$ show
  "a{ and }b" num.names$ int.to.str$ show
  "a AnD b and" num.names$ int.to.str$ show
  "a  and	b and" num.names$ int.to.str$ show
}

EXECUTE {texts}

INTEGERS { code }

FUNCTION {codes}
{ cite$ "six" = { #0 } { #129 } if$ 'code :=
  { code #129 < }
    { code int.to.chr$ 'label :=
      label "x" * width$ int.to.str$ " " * label empty$ int.to.str$ * show
      code #1 + 'code :=
    }
  while$
  title 'sort.key$ :=
}

ITERATE {codes}
SORT

FUNCTION {list} { cite$ " " * title missing$ { "-" } 'title if$ * show }

ITERATE {list}
REVERSE {list}

% After a comma that is one too many, the separator comes from the names before.
FUNCTION {separators}
{ "Last, Jr, First,Second" #1 "{ff}" format.name$ show
  "One-Two-Three-Four-Five" #1 "{ll}" format.name$ show
  "Last, Jr, First,Second" #1 "{ff}" format.name$ show
  "Last, Jr, First~,Second" #1 "{ff}" format.name$ show
  "Last, Jr, First,-Second" #1 "{ff}" format.name$ show
}

EXECUTE {separators}
