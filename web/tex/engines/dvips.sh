# The program that makes PostScript from the output of LaTeX with dvips. Ghostscript turns it into PDF.
dvips=$texlive/texk/dvipsk
mkdir -p "$include/dvips"
cat > "$include/dvips/c-auto.h" <<'HEADER'
#define HAVE_INTTYPES_H 1
#define HAVE_MEMCPY 1
#define HAVE_MKSTEMP 1
#define HAVE_STDINT_H 1
#define HAVE_SYS_STAT_H 1
#define SIZEOF_INT 4
#define STDC_HEADERS 1
HEADER
sed -nE 's/^AC_INIT\(\[[^]]*\], *\[([^]]*)\].*/#define VERSION "\1"/p' "$dvips/configure.ac" >> "$include/dvips/c-auto.h"
echo "#define TL_VERSION \"TeX Live $(sed -nE 's/.*\(\[tex_live_version\], *\[([0-9]*).*/\1/p' "$texlive/version.ac")\"" \
  >> "$include/dvips/c-auto.h"
for file in $(sed -n '/^dvips_SOURCES = /,/^$/p' "$dvips/Makefile.am" | grep -o '[A-Za-z0-9]*\.c' | sort -u); do
  compile "dvips/${file%.c}" "$dvips/$file" -O2 -DUNIX -DKPATHSEA -DSHIFTLOWCHARS \
    -I"$include/dvips" "${kpathsea[@]}" -I"$dvips"
done

link_dvips() {
  link dvips -O2 "${base_libraries[@]}"
}
links+=(link_dvips)
