/* kpathsea starts scripts for fonts that only Metafont can draw, and reads the name of the new file from a
   pipe. Here, the host does what the script says, and the name is in a file. */
#include <sys/wait.h>
#include <unistd.h>

int latexd_start(char *const arguments[]);
#define pipe(ends) ((ends)[0] = (ends)[1] = -1, 0)
#define fork() ((childout[0] = latexd_start(args)) < 0 ? -1 : 1)
