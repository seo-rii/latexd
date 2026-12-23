/* Declarations that WASI leaves out. The definitions are in stubs.c. */
#ifndef LATEXD_COMPAT_H
#define LATEXD_COMPAT_H
#include <stdio.h>
#ifdef __cplusplus
extern "C" {
#endif
FILE *popen(const char *command, const char *mode);
int pclose(FILE *stream);
int mkstemp(char *name);
int dup(int descriptor);
int dup2(int from, int to);
int pipe(int ends[2]);
int system(const char *command);
unsigned getuid(void);
#ifdef __cplusplus
}
#endif
#define flockfile(stream) ((void)0)
#define funlockfile(stream) ((void)0)
#endif
