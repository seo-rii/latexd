/* Declarations for Perl that WASI leaves out. The definitions are in system.c. */
#ifndef LATEXD_PERL_SYSTEM_H
#define LATEXD_PERL_SYSTEM_H
#include <sys/types.h>
/* MSG_TRUNC is defined as this. */
#define __WASI_RIFLAGS_RECV_DATA_TRUNCATED 2
int fork(void);
int kill(int process, int signal);
int wait(int *status);
int umask(int mask);
int chmod(const char *name, mode_t mode);
int execl(const char *file, const char *first, ...);
int execvp(const char *file, char *const arguments[]);
int setuid(unsigned id);
int setgid(unsigned id);
unsigned geteuid(void);
unsigned getgid(void);
unsigned getegid(void);
int getppid(void);
int fchmod(int file, mode_t mode);
char *ctermid(char *name);
char *ttyname(int file);
char *cuserid(char *name);
int mknod(const char *name, mode_t mode, dev_t device);
int mkfifo(const char *name, mode_t mode);
int nice(int step);
int pause(void);
unsigned alarm(unsigned seconds);
int setpgid(int process, int group);
int setsid(void);
int getpgrp(void);
int tcgetpgrp(int file);
int tcsetpgrp(int file, int group);
void tzset(void);
extern char *tzname[2];

/* There are no signals from outside, so handlers can be set and masks are not needed. */
#include <signal.h>
typedef struct { int si_signo; int si_code; } siginfo_t;
struct sigaction {
  void (*sa_handler)(int);
  void (*sa_sigaction)(int, siginfo_t *, void *);
  sigset_t sa_mask;
  int sa_flags;
};
#define SIG_BLOCK 0
#define SIG_UNBLOCK 1
#define SIG_SETMASK 2
static inline int sigemptyset(sigset_t *set) { (void)set; return 0; }
static inline int sigfillset(sigset_t *set) { (void)set; return 0; }
static inline int sigaddset(sigset_t *set, int signal) { (void)set; (void)signal; return 0; }
static inline int sigdelset(sigset_t *set, int signal) { (void)set; (void)signal; return 0; }
static inline int sigismember(const sigset_t *set, int signal) { (void)set; (void)signal; return 0; }
static inline int sigpending(sigset_t *set) { (void)set; return 0; }
static inline int sigsuspend(const sigset_t *set) { (void)set; return -1; }
static inline int sigprocmask(int how, const sigset_t *set, sigset_t *old) { (void)how; (void)set; (void)old; return 0; }
static inline int sigaction(int number, const struct sigaction *action, struct sigaction *old) {
  (void)number; (void)action; (void)old; return 0;
}
#endif
