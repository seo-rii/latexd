/* What the TeX programs need from a system but WASI does not have. */
#include <errno.h>
#include <pwd.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

/* Programs cannot be started. TeX then behaves as if shell escape were off. A daemon that has other
   engines installed asks for this status instead, and lets one of them do the run. */
#define EXIT_PROGRAM_NEEDED 96
static void need_program(void) {
  const char *wanted = getenv("LATEXD_PROGRAMS");
  if (wanted && !strcmp(wanted, "stop")) {
    _exit(EXIT_PROGRAM_NEEDED);
  }
  errno = ENOSYS;
}
int system(const char *command) { (void)command; need_program(); return -1; }
FILE *popen(const char *command, const char *mode) { (void)command; (void)mode; need_program(); return NULL; }
int pclose(FILE *stream) { (void)stream; return -1; }
int pipe(int ends[2]) { (void)ends; need_program(); return -1; }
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

__attribute__((constructor)) static void enter_project(void) {
  const char *directory = getenv("LATEXD_DIRECTORY");
  if (chdir(directory ? directory : "/work")) {
    exit(2);
  }
}
