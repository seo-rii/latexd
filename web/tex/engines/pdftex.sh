translate pdftexini.c pdftex0.c pdftex-pool.c
xpdf=$texlive/libs/xpdf/xpdf-src
cat > "$include/aconf.h" <<'HEADER'
#include <aconf2.h>
#define HAVE_DIRENT_H 1
#define HAVE_FSEEKO 1
HEADER
pdf=(-I"$include" -I"$xpdf" -I"$xpdf/goo" -I"$xpdf/fofi" -I"$xpdf/xpdf" -I"$xpdf/splash"
  -DPDF_PARSER_ONLY -fno-exceptions -fno-rtti)
pdftex=("${tex[@]}" -I"$web2c/pdftexdir" -I"$xpdf")
engine=("${pdftex[@]}" -DpdfTeX -D__SyncTeX__ '-DSYNCTEX_ENGINE_H="synctex-pdftex.h"')

compile_tex pdftex pdftex -O2 '-DLATEXD_STREAM(file)=file' "${engine[@]}"
compile pdftex/pdftexextra "$web2c/pdftexdir/pdftexextra.c" -O2 "${engine[@]}"
compile pdftex/synctex "$web2c/synctexdir/synctex.c" -Oz "${engine[@]}"
compile pdftex/md5 "$web2c/libmd5/md5.c" -Oz "${tex[@]}"
for name in avl avlstuff epdf mapfile pkin subfont tounicode utils vfpacket writeenc writefont \
  writeimg writejbig2 writejpg writepng writet1 writet3 writettf writezip; do
  compile "pdftex/$name" "$web2c/pdftexdir/$name.c" -O2 "${pdftex[@]}"
done
compile pdftex/pdftoepdf "$web2c/pdftexdir/pdftoepdf.cc" -Oz "${pdftex[@]}" "${pdf[@]}"
for name in $(grep -o 'XPDF_TREE@/[A-Za-z0-9/]*\.cc' "$texlive/libs/xpdf/Makefile.am" | grep -v splash/ \
  | sed 's#XPDF_TREE@/##' | sort -u); do
  compile "pdftex/xpdf-$(basename "$name" .cc)" "$xpdf/$name" -Oz "${pdf[@]}"
done

link_pdftex() {
  # Pictures that were compressed in an earlier run are not compressed again.
  local images=("$objects/kpathsea/images.o") name
  for name in deflate deflateInit_ deflateReset deflateEnd compress2 png_read_update_info png_read_row \
    png_read_image png_set_gamma png_destroy_read_struct png_get_image_height; do
    images+=("-Wl,--wrap=$name")
  done
  link pdftex -O2 "${images[@]}" "${base_libraries[@]}" $(archives libpng zlib) \
    -Wl,--export=totalpages
}
links+=(link_pdftex)
