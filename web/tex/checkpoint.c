/* Lets the system copy an engine between two input lines, and start such a copy.
   `between_lines.sed` puts the calls into the main loop of TeX. There, TeX keeps everything in
   global variables, so a copy of the memory is all that a later run needs. */

/* The next run of the main loop continues an earlier one. */
int latexd_continues;

#ifndef LATEXD_MAIN_BODY
#define LATEXD_MAIN_BODY mainbody
#endif
void LATEXD_MAIN_BODY(void);

__attribute__((export_name("latexd_continue"))) void latexd_continue(void) {
  latexd_continues = 1;
  LATEXD_MAIN_BODY();
}
