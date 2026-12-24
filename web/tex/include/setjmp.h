#ifndef LATEXD_SETJMP_H
#define LATEXD_SETJMP_H
#ifdef __cplusplus
extern "C" {
#endif
#ifdef LATEXD_JUMPS
/* Compiled to exceptions of WebAssembly with the help of setjmp.c. */
typedef unsigned long jmp_buf[4];
int setjmp(jmp_buf environment) __attribute__((returns_twice));
#else
/* Errors that libpng reports by jumping back are fatal for pdfTeX. */
#include <stdlib.h>
typedef int jmp_buf[1];
#define setjmp(environment) ((void)(environment), 0)
#endif
__attribute__((noreturn)) void longjmp(jmp_buf environment, int value);
#ifdef __cplusplus
}
#endif
#endif
