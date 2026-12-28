% A small style with labels like [Ant90a], in the usual structure of a style:
% format, sort, count, number, write.
ENTRY
  { author booktitle editor journal pages publisher title year }
  { }
  { label suffix }

STRINGS { list last.label next.suffix longest }
INTEGERS { index count width counter }

FUNCTION {not} { { #0 } { #1 } if$ }

FUNCTION {field.or.empty}
{ duplicate$ empty$ { pop$ "" } 'skip$ if$ }

FUNCTION {comma}
{ duplicate$ empty$
    { pop$ "" }
    { ", " swap$ * }
  if$
}

FUNCTION {format.names}
{ 'list :=
  list num.names$ 'count :=
  #1 'index :=
  ""
  { index count > not }
    { list index "{ff~}{vv~}{ll}{, jj}" format.name$
      duplicate$ "others" =
        { pop$ " et~al." * }
        { index #1 >
            { index count = { " and " } { ", " } if$ swap$ * }
            'skip$
          if$
          *
        }
      if$
      index #1 + 'index :=
    }
  while$
}

FUNCTION {who}
{ author empty$
    { editor empty$
        { cite$ }
        { editor format.names }
      if$
    }
    { author format.names }
  if$
}

FUNCTION {make.label}
{ author empty$ { editor } { author } if$
  duplicate$ empty$
    { pop$ cite$ }
    { #1 "{v{}}{ll}" format.name$ }
  if$
  purify$ #3 text.prefix$
  year field.or.empty purify$ #-1 #2 substring$ * 'label :=
}

FUNCTION {presort}
{ make.label
  label "    " * who * "    " * year field.or.empty * "    " * title field.or.empty *
  purify$ "l" change.case$ #1 entry.max$ substring$ 'sort.key$ :=
}

FUNCTION {begin}
{ "" 'last.label :=  "" 'next.suffix :=  "" 'longest :=
  #0 'width :=  #0 'counter :=
}

FUNCTION {forward}
{ label last.label =
    { counter #1 + 'counter := }
    { "a" chr.to.int$ 'counter :=  label 'last.label := }
  if$
  counter int.to.chr$ 'suffix :=
}

FUNCTION {backward}
{ next.suffix "b" = { "a" } { suffix "a" = { "" } { suffix } if$ } if$
  suffix 'next.suffix :=
  'suffix :=
  label suffix * 'label :=
  label width$ width >
    { label 'longest := label width$ 'width := }
    'skip$
  if$
}

FUNCTION {start.entry}
{ newline$ "\bibitem[" label * "]{" * cite$ * "}" * write$ newline$
  who write$ "." write$ newline$
}

FUNCTION {end.entry} { add.period$ write$ newline$ }

FUNCTION {article}
{ start.entry
  "\newblock " title "t" change.case$ * add.period$ write$ newline$
  "\newblock {\em " journal field.or.empty * "}" * year comma * end.entry
}

FUNCTION {book}
{ start.entry
  "\newblock {\em " title * "}" *
  publisher missing$
    { "no publisher in " cite$ * warning$ }
    { publisher comma * }
  if$
  year comma * end.entry
}

FUNCTION {inproceedings}
{ start.entry
  "\newblock " title "t" change.case$ * add.period$ write$ newline$
  "\newblock In " booktitle field.or.empty *
  crossref missing$ 'skip$ { "~\cite{" * crossref * "}" * } if$
  pages empty$
    'skip$
    { ", page" *
      pages #1 #10 substring$ "-" swap$ pop$ pages text.length$ #2 > { "s~" } { "~" } if$
      swap$ pop$ * pages *
    }
  if$
  end.entry
}

FUNCTION {proceedings} { book }
FUNCTION {default.type} { book }

MACRO {jan} {"January"}

READ
ITERATE {presort}
SORT
EXECUTE {begin}
ITERATE {forward}
REVERSE {backward}

FUNCTION {start}
{ preamble$ empty$ 'skip$ { preamble$ write$ newline$ } if$
  "\begin{thebibliography}{" longest * "}" * write$ newline$
}

FUNCTION {stop} { newline$ "\end{thebibliography}" write$ newline$ }

EXECUTE {start}
ITERATE {call.type$}
EXECUTE {stop}
