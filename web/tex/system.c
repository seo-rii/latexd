/* What the TeX programs need from a system but WASI does not have. */
#include <errno.h>
#include <fcntl.h>
#include <pwd.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#include <wasi/libc.h>

/* Programs cannot be started, but the host may know what a command does. TeX otherwise behaves as if
   shell escape were off. A daemon that has other engines installed asks for this status instead, and
   lets one of them do the run. The host answers -1 when it does not know a command. */
__attribute__((import_module("latexd"), import_name("system"))) int latexd_system(const char *command);
#define EXIT_PROGRAM_NEEDED 96
void latexd_need_program(void) {
  const char *wanted = getenv("LATEXD_PROGRAMS");
  if (wanted && !strcmp(wanted, "stop")) {
    _exit(EXIT_PROGRAM_NEEDED);
  }
  errno = ENOSYS;
}
int system(const char *command) {
  int status = command ? latexd_system(command) : -1;
  if (status == -1) latexd_need_program();
  return command ? status : 0;
}
/* The host can leave what a command prints in a file, whose name comes before the command. */
static int latexd_ask(const char *command) {
  static unsigned count;
  char name[32];
  snprintf(name, sizeof name, "latexd-output-%u.txt", count);
  size_t length = strlen(name) + strlen(command) + 3;
  char *request = malloc(length);
  snprintf(request, length, "\1%s\1%s", name, command);
  int status = latexd_system(request);
  free(request);
  if (status == -1) {
    latexd_need_program();
    return -1;
  }
  count++;
  return open(name, O_RDONLY);
}
FILE *popen(const char *command, const char *mode) {
  if (*mode != 'r') {
    latexd_need_program();
    return NULL;
  }
  int answer = latexd_ask(command);
  return answer < 0 ? NULL : fdopen(answer, "r");
}
/* For `latexd-scripts.h`. The arguments have no spaces or other characters that a shell would change. */
int latexd_start(char *const arguments[]) {
  char command[512];
  size_t length = 0;
  for (char *const *word = arguments; *word; word++) {
    int written = snprintf(command + length, sizeof command - length, length ? " %s" : "%s", *word);
    if (written < 0 || (length += written) >= sizeof command) return -1;
  }
  return latexd_ask(command);
}
int pclose(FILE *stream) { return stream ? fclose(stream) : -1; }
int pipe(int ends[2]) { (void)ends; latexd_need_program(); return -1; }
int fork(void) { errno = ENOSYS; return -1; }
int wait(int *status) { (void)status; errno = ECHILD; return -1; }
int waitpid(int process, int *status, int options) { (void)process; (void)options; return wait(status); }
int execvp(const char *file, char *const arguments[]) { (void)file; (void)arguments; errno = ENOSYS; return -1; }
int execv(const char *file, char *const arguments[]) { return execvp(file, arguments); }
int execve(const char *file, char *const arguments[], char *const environment[]) { (void)environment; return execvp(file, arguments); }

char *getpass(const char *question) { (void)question; return ""; }
int mkstemp(char *name) {
  static unsigned count;
  char *end = name + strlen(name) - 6;
  snprintf(end, 7, "%06u", count++ % 1000000);
  return open(name, O_RDWR | O_CREAT | O_EXCL, 0600);
}
char *mktemp(char *name) { *name = 0; errno = ENOSYS; return name; }
/* luaotfload writes the colored pictures of emoji into such files. */
char *tmpnam(char *name) {
  static char own[L_tmpnam];
  static unsigned count;
  if (!name) name = own;
  snprintf(name, L_tmpnam, "latexd-tmp-%05u", count++ % 100000);
  return name;
}
FILE *tmpfile(void) { errno = ENOSYS; return NULL; }

/* WASI has no second descriptor for an open file. The browser offers one under this name. */
int dup(int descriptor) {
  char name[24];
  snprintf(name, sizeof(name), "/dev/fd/%d", descriptor);
  return open(name, O_RDWR);
}
int dup2(int from, int to) {
  if (from == to) return to;
  int copy = dup(from);
  return copy < 0 || __wasilibc_fd_renumber(copy, to) ? -1 : to;
}

unsigned getuid(void) { return 0; }
struct passwd *getpwnam(const char *name) { (void)name; return NULL; }
struct passwd *getpwuid(unsigned id) { (void)id; return NULL; }

/* libpng jumps back when an image is damaged. Here the engine ends, as pdfTeX does right after that.
   Programs with `setjmp.c` can go on. */
__attribute__((weak)) void longjmp(jmp_buf environment, int value) { (void)environment; exit(value ? value : 1); }

/* C++ code only throws when there is no memory left. */
void *__cxa_allocate_exception(unsigned long size) { (void)size; abort(); }
void __cxa_throw(void *object, void *type, void (*destroy)(void *)) { (void)object; (void)type; (void)destroy; abort(); }

/* `malloc` asks for 64 KiB at a time. Each time the memory grows takes browsers a while, so it grows by at
   least 1 MiB. */
void *sbrk(intptr_t increment) {
  static size_t given;
  size_t size = __builtin_wasm_memory_size(0) * 65536;
  if (!given) given = size;
  size_t start = given;
  if (increment < 0) abort();
  if (start + increment > size) {
    size_t pages = (start + increment - size + 65535) / 65536;
    if (__builtin_wasm_memory_grow(0, pages < 16 ? 16 : pages) == (size_t)-1
        && __builtin_wasm_memory_grow(0, pages) == (size_t)-1) {
      errno = ENOMEM;
      return (void *)-1;
    }
  }
  given += increment;
  return (void *)start;
}

__attribute__((constructor)) static void enter_project(void) {
  const char *directory = getenv("LATEXD_DIRECTORY");
  if (chdir(directory ? directory : "/work")) {
    exit(2);
  }
}
