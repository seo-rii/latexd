# XeTeX with ICU, HarfBuzz, Graphite, FreeType, TECkit and pplib, and the program that makes PDF from its
# output. Instead of fontconfig, it reads the list of fonts that comes with them.
translate xetexini.c xetex0.c xetex-pool.c
use pplib
use harfbuzz
icu=$(only "$sources"/icu-*/)/source/common
freetype=$(only "$sources"/freetype-*/)
teckit=$(only "$sources"/teckit-*/)/source
xetexdir=$web2c/xetexdir

unicode=(-I"$icu" -DU_STATIC_IMPLEMENTATION -DU_HAVE_MMAP=0 -DU_HAVE_NL_LANGINFO_CODESET=0
  -DU_DISABLE_RENAMING=0 -DUCONFIG_ONLY_HTML_CONVERSION=0 -DU_CHARSET_IS_UTF8=1
  -DU_ENABLE_DYLOAD=0 -DU_TIMEZONE=0 -DU_HAVE_TZSET=0 -DU_HAVE_TZNAME=0)
mkdir -p "$include/teckit"
cp "$teckit"/Public-headers/*.h "$include/teckit/"
xetex=("${unicode[@]}" "${tex[@]}" "${shaping[@]}" "${pplib[@]}" -I"$xetexdir" -I"$freetype/include"
  -DXeTeX -D__SyncTeX__
  '-DSYNCTEX_ENGINE_H="synctex-xetex.h"')

compile_tex xetex xetex -O2 '-DLATEXD_STREAM(file)=(file)->f' "${xetex[@]}"
compile xetex/xetexextra "$xetexdir/xetexextra.c" -O2 "${xetex[@]}"
compile xetex/synctex "$web2c/synctexdir/synctex.c" -Oz "${xetex[@]}"
compile xetex/md5 "$web2c/libmd5/md5.c" -Oz "${tex[@]}"
compile xetex/setjmp "$here/setjmp.c" -O2 "${jumps[@]}"
compile xetex/fonts "$here/fonts.c" -Oz
# A name that is not in the list does not make it open every font.
sed 's/^        cachedAll = true;$/        break;/' "$xetexdir/XeTeXFontMgr_FC.cpp" \
  > "$objects/source/XeTeXFontMgr_FC.cpp"
compile xetex/XeTeXFontMgr_FC "$objects/source/XeTeXFontMgr_FC.cpp" -O2 "${xetex[@]}"
for name in XeTeXFontInst XeTeXFontMgr XeTeXLayoutInterface XeTeXOTMath hz pdfimage; do
  compile "xetex/$name" "$xetexdir/$name.cpp" -O2 "${xetex[@]}"
done
for name in XeTeX_ext XeTeX_pic trans image/bmpimage image/jpegimage image/mfileio image/numbers image/pngimage; do
  compile "xetex/${name#*/}" "$xetexdir/$name.c" -O2 "${xetex[@]}"
done
for file in "$icu"/*.cpp; do
  compile "icu/$(basename "$file" .cpp)" "$file" -O2 "${unicode[@]}" -DU_COMMON_IMPLEMENTATION \
    -include single-thread.h -fno-exceptions
done
compile icu/stubdata "$icu/../stubdata/stubdata.cpp" -Oz "${unicode[@]}"
compile xetex/hb-icu "$harfbuzz/hb-icu.cc" -O2 "${unicode[@]}" -DHAVE_ICU -DHB_NO_MT -fno-exceptions -fno-rtti
compile teckit/Engine "$teckit/Engine.cpp" -Oz "${png[@]}" -I"$teckit" -I"$teckit/Public-headers"
cat > "$include/freetype-modules.h" <<'HEADER'
FT_USE_MODULE( FT_Driver_ClassRec, tt_driver_class )
FT_USE_MODULE( FT_Driver_ClassRec, t1_driver_class )
FT_USE_MODULE( FT_Driver_ClassRec, cff_driver_class )
FT_USE_MODULE( FT_Driver_ClassRec, t1cid_driver_class )
FT_USE_MODULE( FT_Module_Class, psaux_module_class )
FT_USE_MODULE( FT_Module_Class, psnames_module_class )
FT_USE_MODULE( FT_Module_Class, pshinter_module_class )
FT_USE_MODULE( FT_Module_Class, sfnt_module_class )
HEADER
for name in base/ftsystem base/ftinit base/ftdebug base/ftbase base/ftbbox base/ftbitmap base/ftglyph \
  base/ftmm base/fttype1 truetype/truetype type1/type1 cff/cff cid/type1cid sfnt/sfnt psaux/psaux \
  psnames/psnames pshinter/pshinter gzip/ftgzip; do
  compile "freetype/$(basename "$name")" "$freetype/src/$name.c" -O2 "${jumps[@]}" -I"$include" \
    -I"$freetype/include" -I"$zlib" -DFT_CONFIG_OPTION_SYSTEM_ZLIB -DFT2_BUILD_LIBRARY '-DFT_CONFIG_MODULES_H=<freetype-modules.h>'
done
# Rules for breaking lines, and old encodings of text. The names of currencies and countries are not needed.
rm -rf "$out/icu"
mkdir -p "$out/icu"
icu_data=$(ls "$icu"/../data/in/icudt*l.dat)
icu_package=$(basename "$icu_data" .dat)
mkdir "$out/icu/$icu_package"
icupkg -d "$out/icu/$icu_package" -x '*' "$icu_data"
for name in "$out/icu/$icu_package"/*; do
  case $name in
    */brkitr | *.cnv | */cnvalias.icu | *.nrm) ;;
    *) rm -r "$name" ;;
  esac
done

link_xetex() {
  link xetex -O2 "${base_libraries[@]}" $(archives freetype teckit harfbuzz pplib icu libpng zlib) \
    -Wl,--export=totalpages
}
links+=(link_xetex)
