# Changes how pdfTeX, LuaTeX and xdvipdfmx look for a font in their font map. The one on the site has tens
# of thousands of lines, and each run would read them all. With `include/latexd-map.h`, the programs ask the
# host for the lines of a font before they look for it, replace it or remove it.
1i\
static void latexd_ask(const char *name);
/^ *fm = (fm_entry \*) avl_find(tfm_tree, &tmp);/i latexd_ask(tmp.tfm_name);
/^ *fm = (fm_entry \*) avl_t_find(&t, ps_tree, &tmp);/i latexd_ask(tmp.ps_name);
/^ *p = (fm_entry \*) avl_find(tfm_tree, fm);/i latexd_ask(fm->tfm_name);
/^ *p = (fm_entry \*) avl_find(ps_tree, fm);/i latexd_ask(fm->ps_name);
/^  if (fontmap && tfm_name)$/i latexd_ask(tfm_name);
/^  if (dpx_conf.verbose_level > 3)$/{
  N
  s/.*fontmap>> \(append\|remove\).*/latexd_ask(kp);\n&/
}
$a\
#include <latexd-map.h>
