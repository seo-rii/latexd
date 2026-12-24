/* Runs biber. Perl first loads the modules that every run needs. A copy of the memory after that is
   the start of the next runs. */
#include <EXTERN.h>
#include <perl.h>
#include <XSUB.h>
#include <wasi/api.h>

int latexd_continues;
__attribute__((import_module("latexd"), import_name("checkpoint"))) void latexd_checkpoint(int, int);

static PerlInterpreter *my_perl;

#define MODULE(name, start) XS(start);
#include "modules.h"
#undef MODULE
/* Modules use their compiled part only if this exists. Nothing is left to do for it. The same is true
   for `re`, of which only the part that shows how expressions are compiled is not in Perl itself. */
static XS(start_nothing) {
  dXSARGS;
  PERL_UNUSED_VAR(cv);
  XSRETURN_EMPTY;
}

static void start_modules(pTHX) {
  newXS("DynaLoader::boot_DynaLoader", start_nothing, __FILE__);
  newXS("re::bootstrap", start_nothing, __FILE__);
#define MODULE(name, start) newXS(name "::bootstrap", start, __FILE__);
#include "modules.h"
}

/* The arguments are those of this run, not of the one that loaded the modules. */
static void run(void) {
  size_t count, size;
  if (chdir("/work")) exit(2);
  if (__wasi_args_sizes_get(&count, &size)) exit(2);
  char **arguments = malloc(count * sizeof(*arguments) + 1), *text = malloc(size + 1);
  if (__wasi_args_get((uint8_t **)arguments, (uint8_t *)text)) exit(2);
  AV *list = get_av("ARGV", GV_ADD);
  av_clear(list);
  for (size_t index = 1; index < count; index++) av_push(list, newSVpv(arguments[index], 0));
  perl_run(my_perl);
  exit(perl_destruct(my_perl));
}

int main(int count, char **arguments) {
  char *start[] = {arguments[0], "/perl/start.pl", NULL};
  PERL_SYS_INIT3(&count, &arguments, &environ);
  my_perl = perl_alloc();
  perl_construct(my_perl);
  PL_exit_flags |= PERL_EXIT_DESTRUCT_END;
  if (perl_parse(my_perl, start_modules, 2, start, environ)) return perl_destruct(my_perl);
  latexd_checkpoint(-1, 0);
  run();
  return 0;
}

__attribute__((export_name("latexd_continue"))) void latexd_continue(void) {
  latexd_continues = 1;
  run();
}
