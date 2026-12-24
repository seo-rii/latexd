/* Declarations that WASI leaves out. The definitions are in stubs.c. */
#ifndef LATEXD_COMPAT_H
#define LATEXD_COMPAT_H
#include <stdio.h>
#ifdef __cplusplus
extern "C" {
#endif
FILE *popen(const char *command, const char *mode);
int pclose(FILE *stream);
char *getpass(const char *question);
int mkstemp(char *name);
char *mktemp(char *name);
char *tmpnam(char *name);
FILE *tmpfile(void);
int execv(const char *file, char *const arguments[]);
int execve(const char *file, char *const arguments[], char *const environment[]);
int waitpid(int process, int *status, int options);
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
#define L_tmpnam 20
#define P_tmpdir "/tmp"
#define F_RDLCK 0
#define F_WRLCK 1
#define F_UNLCK 2
#define F_SETLK 6
#endif
