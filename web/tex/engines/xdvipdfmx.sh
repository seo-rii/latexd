# The program that makes PDF from the output of XeTeX.
dvipdfmx=$texlive/texk/dvipdfm-x
mkdir -p "$include/dvipdfmx"
cat > "$include/dvipdfmx/config.h" <<'HEADER'
#define HAVE_GETENV 1
#define HAVE_INTTYPES_H 1
#define HAVE_LIBPNG 1
#define HAVE_MKSTEMP 1
#define HAVE_STDINT_H 1
#define HAVE_SYS_TYPES_H 1
#define HAVE_SYS_WAIT_H 1
#define HAVE_TM_GMTOFF 1
#define HAVE_ZLIB 1
#define HAVE_ZLIB_COMPRESS2 1
#define PACKAGE "dvipdfm-x"
#define SIZEOF_INT 4
#define SIZEOF_LONG 4
HEADER
sed -nE 's/^AC_INIT\(\[[^]]*\], *\[([^]]*)\].*/#define VERSION "\1"/p' "$dvipdfmx/configure.ac" >> "$include/dvipdfmx/config.h"
# A figure that cannot be converted does not end the document.
sed 's/ERROR("Image inclusion failed/WARN("Image inclusion failed/' "$dvipdfmx/pdfximage.c" \
  > "$objects/source/pdfximage.c"
# There are no processes, but the host can convert figures.
sed 's/error = exec_spawn(cmd);/error = system(cmd);/' "$dvipdfmx/dpxfile.c" > "$objects/source/dpxfile.c"
# The end of an object in a stream is counted from the start of the stream.
sed 's/q = p + (index == n-1 ? length : first+data\[2\*index+3\]);/q = p - first - data[2*index+1] + (index == n-1 ? length : first+data[2*index+3]);/' \
  "$dvipdfmx/pdfobj.c" > "$objects/source/pdfobj.c"
ask_for_fonts "$dvipdfmx/fontmap.c" fontmap 3
for file in "$dvipdfmx"/*.c; do
  name=$(basename "$file" .c)
  [ ! -f "$objects/source/$name.c" ] || file=$objects/source/$name.c
  compile "xdvipdfmx/$name" "$file" -O2 -I"$include/dvipdfmx" -I"$dvipdfmx" "${kpathsea[@]}" "${png[@]}" "${jumps[@]}"
done
compile xdvipdfmx/setjmp "$here/setjmp.c" -O2 "${jumps[@]}"

link_xdvipdfmx() {
  link xdvipdfmx -O2 "${images[@]}" "${base_libraries[@]}" $(archives libpng zlib)
}
links+=(link_xdvipdfmx)
