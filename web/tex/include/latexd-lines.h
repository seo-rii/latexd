/* Included by the main loop of LuaTeX. It tells the system when a line of a file has been read, and
   again when nothing of it is left. `between_lines.sed` does the same for the other engines. */
extern int latexd_continues;
__attribute__((import_module("latexd"), import_name("checkpoint"))) void latexd_checkpoint(int, int);

static void latexd_between_lines(void)
{
    static int known;
    static int finished;
    in_state_record *where = &cur_input;
    int level = input_ptr;
    int fresh = line != known;
    int rest = !fresh && finished;
    while (where->state_field == token_list && (fresh || !rest)) {
        rest = rest || where->loc_field != null;
        where = &input_stack[--level];
    }
    rest = rest || (where->loc_field <= where->limit_field && buffer[where->loc_field] != '%'
        && (where->loc_field < where->limit_field || where->state_field != skip_blanks));
    if (fresh || !rest) {
        known = line;
        finished = !rest;
        if (where->name_field > 21 && input_file[where->index_field] != NULL)
            latexd_checkpoint(fileno(input_file[where->index_field]), !rest);
    }
}
