% Prints what the built-in functions make of every field. Not a style for documents.
ENTRY
  { address author editor journal month note number pages title year }
  { count }
  { label }

INTEGERS { index total }
STRINGS { left right }

MACRO {jan} {"January"}
MACRO {spaces} {"  two  spaces  "}

FUNCTION {show} { "<" swap$ * ">" * write$ }
FUNCTION {show.int} { int.to.str$ show }
FUNCTION {end.line} { newline$ }

FUNCTION {both}
{ duplicate$ show
  duplicate$ purify$ show
  duplicate$ width$ show.int
  duplicate$ text.length$ show.int
  duplicate$ empty$ show.int
  end.line
  duplicate$ "u" change.case$ show
  duplicate$ "l" change.case$ show
  duplicate$ "t" change.case$ show
  end.line
  duplicate$ #1 text.prefix$ show
  duplicate$ #4 text.prefix$ show
  duplicate$ #1 #3 substring$ show
  duplicate$ #2 global.max$ substring$ show
  duplicate$ #-1 #3 substring$ show
  duplicate$ #-3 #4 substring$ show
  duplicate$ add.period$ show
  end.line
  pop$
}

FUNCTION {field}
{ left write$
  duplicate$ missing$
    { pop$ " is missing" write$ end.line }
    { both }
  if$
}

FUNCTION {format.list}
{ 'right :=
  right num.names$ 'total :=
  total show.int end.line
  #1 'index :=
  { index total > { #0 } { #1 } if$ }
    { right index "{ff}|{vv}|{ll}|{jj}" format.name$ show
      right index "{ff~}{vv~}{ll}{, jj}" format.name$ show
      right index "{vv~}{ll}{, jj}{, f.}" format.name$ show
      right index "{f{}}{v{}}{l{}}{j{}}" format.name$ show
      right index "{ll }{ff{-}}{: j~~}{(v{+}) }" format.name$ show
      end.line
      index #1 + 'index :=
    }
  while$
}

FUNCTION {names}
{ duplicate$ missing$ 'pop$ 'format.list if$ }

FUNCTION {default.type}
{ "-- " cite$ * " (" * type$ * ")" * write$ end.line
  "address" 'left := address field
  "author" 'left := author field
  "editor" 'left := editor field
  "journal" 'left := journal field
  "month" 'left := month field
  "note" 'left := note field
  "number" 'left := number field
  "pages" 'left := pages field
  "title" 'left := title field
  "year" 'left := year field
  "crossref" 'left := crossref field
  author names
  editor names
  count show.int label show end.line
}

FUNCTION {article} { default.type }
FUNCTION {book} { default.type }

FUNCTION {key}
{ title missing$ { "" } 'title if$
  purify$ "l" change.case$ #1 entry.max$ substring$ 'sort.key$ :=
  sort.key$ text.length$ 'count :=
  sort.key$ #1 #5 substring$ 'label :=
}

FUNCTION {short} { cite$ write$ " " write$ sort.key$ write$ end.line }

READ
FUNCTION {print.preamble} { preamble$ show end.line }
EXECUTE {print.preamble}
ITERATE {call.type$}
ITERATE {key}
SORT
ITERATE {short}
REVERSE {short}
