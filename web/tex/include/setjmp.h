/* Errors that libpng reports by jumping back are fatal for the engine. */
#ifndef LATEXD_SETJMP_H
#define LATEXD_SETJMP_H
#include <stdlib.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef int jmp_buf[1];
#define setjmp(environment) ((void)(environment), 0)
__attribute__((noreturn)) void longjmp(jmp_buf environment, int value);
#ifdef __cplusplus
}
#endif
#endif
