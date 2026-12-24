#ifndef LATEXD_PWD_H
#define LATEXD_PWD_H
struct passwd { char *pw_name; char *pw_dir; };
#ifdef __cplusplus
extern "C" {
#endif
struct passwd *getpwnam(const char *name);
struct passwd *getpwuid(unsigned id);
#ifdef __cplusplus
}
#endif
#endif
