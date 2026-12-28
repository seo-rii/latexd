% Functions without a body. BibTeX runs the first body of the style in their place.
READ

ENTRY {title} {} {}

READ

FUNCTION {first} { "first" write$ newline$ }

FUNCTION {second} { "second" write$ newline$ }

FUNCTION {no.body}

FUNCTION {wrong.body} text

FUNCTION {uses.them} { no.body second wrong.body }

EXECUTE {no.body}

EXECUTE {uses.them}

FUNCTION {last
