% Every kind of error in a style.
SORT

ENTRY {author title author} {} {}

ENTRY {author title year} {number} {label}

INTEGERS {index 2nd}

INTEGERS {title}

STRINGS {text}

MACRO {jan} {January}

MACRO {jan} {"January"}

MACRO {jan} {"February"}

DO {something}

FUNCTION {show} {top$ stack$}

FUNCTION {itself} {itself}

FUNCTION {bad.tokens} { unknown #x #1a "open
  "closed"after 'unknown '1 }

FUNCTION {skip$} {}

FUNCTION {types}
{ #1 "a" =
  "a" #1 +
  #1 #2 *
  "a" "b" >
  #1 'text :=
  "a" 'index :=
  "a" 'show :=
  "a" "b" :=
  #1 add.period$ pop$
  #1 cite$
  "ab" chr.to.int$ pop$
  "a" "x" change.case$ pop$
  "a" #1 change.case$ pop$
  #300 int.to.chr$ pop$
  "a" int.to.str$ pop$
  #1 empty$ pop$
  #1 missing$ pop$
  #1 num.names$ pop$
  "a and b" #3 "{ll}" format.name$ pop$
  "a, b, c, d," #1 "{ll}{x}" format.name$ pop$
  "a}" #1 "{ll" format.name$ pop$
  "a" "b" "c" format.name$ pop$
  #1 #2 "abc" substring$ pop$
  #1 "abc" text.prefix$ pop$
  #1 text.length$ pop$
  #1 purify$ pop$
  #1 width$ pop$
  #1 write$
  #1 warning$
  #1 'skip$ 'skip$ while$
  "a" 'skip$ 'skip$ if$
  { "a" } 'pop$ while$
  #1 "a" "b" if$
  call.type$
  type$
  pop$ pop$ pop$ pop$
}

ITERATE {show}

READ

READ

EXECUTE {types}

EXECUTE {unknown}

EXECUTE {title}

FUNCTION {fields}
{ title #1 + title pop$ title show cite$ missing$ show
  title 'label := label show year empty$ show "left"
}

ITERATE {fields}

REVERSE {types}

ITERATE % a comment is not shown
