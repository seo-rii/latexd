/* What the TeX programs need from a system but WASI does not have. */
#include <errno.h>
#include <pwd.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>

/* Programs cannot be started. TeX then behaves as if shell escape were off. */
int system(const char *command) { (void)command; return -1; }
FILE *popen(const char *command, const char *mode) { (void)command; (void)mode; errno = ENOSYS; return NULL; }
int pclose(FILE *stream) { (void)stream; return -1; }
int pipe(int ends[2]) { (void)ends; errno = ENOSYS; return -1; }
int fork(void) { errno = ENOSYS; return -1; }
int wait(int *status) { (void)status; errno = ECHILD; return -1; }
int execvp(const char *file, char *const arguments[]) { (void)file; (void)arguments; errno = ENOSYS; return -1; }

int mkstemp(char *name) { (void)name; errno = ENOSYS; return -1; }
int dup(int descriptor) { (void)descriptor; errno = ENOSYS; return -1; }
int dup2(int from, int to) { (void)from; (void)to; errno = ENOSYS; return -1; }
unsigned getuid(void) { return 0; }
struct passwd *getpwnam(const char *name) { (void)name; return NULL; }
struct passwd *getpwuid(unsigned id) { (void)id; return NULL; }

/* libpng jumps back when an image is damaged. Here the engine ends, as it does right after that. */
void longjmp(jmp_buf environment, int value) { (void)environment; exit(value ? value : 1); }

/* C++ code only throws when there is no memory left. */
void *__cxa_allocate_exception(unsigned long size) { (void)size; abort(); }
void __cxa_throw(void *object, void *type, void (*destroy)(void *)) { (void)object; (void)type; (void)destroy; abort(); }

int chdir(const char *path);
__attribute__((constructor)) static void enter_project(void) {
  if (chdir("/work")) {
    exit(2);
  }
}

/* Where Asyncify keeps the calls of an engine that is stopped at a checkpoint. */
#define UNWIND_BYTES (1 << 20)
struct { void *position; void *end; char calls[UNWIND_BYTES]; } latexd_unwind = {
  latexd_unwind.calls, latexd_unwind.calls + UNWIND_BYTES
};
