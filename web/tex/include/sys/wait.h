#ifndef LATEXD_WAIT_H
#define LATEXD_WAIT_H
int wait(int *status);
int fork(void);
int execvp(const char *file, char *const arguments[]);
#define WIFEXITED(status) 0
#define WEXITSTATUS(status) 1
#define WIFSIGNALED(status) 0
#define WTERMSIG(status) 0
#define WCOREDUMP(status) 0
#endif
