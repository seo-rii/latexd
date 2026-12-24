/* What Perl needs from a system but WASI does not have. There is one user who may do everything, and
   there are no other programs. */
#include <errno.h>
#include <stddef.h>

int kill(int process, int signal) { (void)process; (void)signal; errno = ESRCH; return -1; }
int umask(int mask) { (void)mask; return 022; }
int chmod(const char *name, mode_t mode) { (void)name; (void)mode; return 0; }
int execl(const char *file, const char *first, ...) { (void)file; (void)first; errno = ENOSYS; return -1; }
int setuid(unsigned id) { (void)id; return 0; }
int setgid(unsigned id) { (void)id; return 0; }
unsigned geteuid(void) { return 0; }
unsigned getgid(void) { return 0; }
unsigned getegid(void) { return 0; }
int pause(void) { errno = EINTR; return -1; }
int mknod(const char *name, mode_t mode, dev_t device) { (void)name; (void)mode; (void)device; errno = EPERM; return -1; }
char *ttyname(int file) { (void)file; errno = ENOTTY; return NULL; }
void tzset(void) {}
