# LuaTeX with HarfBuzz, Lua 5.3, MetaPost and pplib. There are no sockets and no foreign functions.
translate mp.c mpmath.c mpmathdouble.c mpmathdecimal.c mpstrings.c psout.c tfmin.c
use pplib
use harfbuzz
use zziplib
luatexdir=$web2c/luatexdir
fontforge=$luatexdir/luafontloader/fontforge
lua_source=$texlive/libs/lua53/lua53-src/src
lua=(-I"$lua_source" -DLUA_COMPAT_MODULE -DLUA_COMPAT_5_2 -DLUAI_HASHLIMIT=6
  '-Dl_kpse_popen(L,c,m)=(fflush(NULL),popen(c,m))' '-Dl_kpse_pclose(L,f)=((void)L,pclose(f))')
luatex=("${tex[@]}" "${pplib[@]}" "${shaping[@]}" "${lua[@]}" -I"$luatexdir" -I"$luatexdir/unilib"
  -I"$web2c/mplibdir" -I"$fontforge/inc" -I"$fontforge/fontforge" -DLUA_FF_LIB=1 -D_NO_PYTHON=1
  -DX_DISPLAY_MISSING=1 -D__linux -DUSE_OUR_MEMORY=1 -DpdfTeX -DLUATEX_HARFBUZZ_ENABLED
  -Dextra_version_info= '-DSYNCTEX_ENGINE_H=<synctex-luatex.h>')

# The main loop tells the system when it has read a line. A loop that Lua starts is another function,
# and is not continued: the calls that led to it are not in the memory that a checkpoint keeps.
sed -E '/^#include "ptexlib.h"$/a\
#include "latexd-lines.h"
/^void main_control\(void\)$/,/^\}$/{
  s/^    init_main_control\(\) ;$/    int latexd_continued = latexd_continues;\n    latexd_continues = 0;\n&/
  s/^    if \(equiv\(every_job_loc\) != null\) \{$/    if (!latexd_continued \&\& equiv(every_job_loc) != null) {/
  s/^            get_x_token\(\);$/            latexd_between_lines();\n&/
}' "$luatexdir/tex/maincontrol.c" > "$objects/source/maincontrol.c"
sed -E '/^void main_body\(void\)$/,/^\}$/{
  s/^    int bad = main_initialize\(\);$/    extern int latexd_continues;\n    int bad;\n    if (latexd_continues) goto CONTINUED;\n    bad = main_initialize();/
  s/^    main_control\(\);$/  CONTINUED:\n&/
}' "$luatexdir/tex/mainbody.c" > "$objects/source/mainbody.c"
if [ "$(grep -c 'latexd[-_]' "$objects/source/maincontrol.c")" != 5 ] || [ "$(grep -c CONTINUED "$objects/source/mainbody.c")" != 2 ]; then
  echo "the main loop of LuaTeX does not have the expected form" >&2
  exit 1
fi

for name in $(sed -nE 's#^\tluatexdir/(.*)\.c[ \]*$#\1#p' "$luatexdir"/am/{libluatex,luamisc,luaharfbuzz,libunilib,luafontforge}.am \
  | grep -v -E '^lua/texluajitc$|luazip|^font/mapfile$|^tex/(maincontrol|mainbody)$|/src/makeutype$|slnudata$' | sort -u); do
  level=-O2
  [[ $name != luafontloader/* && $name != unilib/* ]] || level=-Oz
  case $name in
    image/writepng) extra=("${jumps[@]}") ;;
    *) extra=() ;;
  esac
  compile "luahbtex/${name//\//-}" "$luatexdir/$name.c" "$level" "${luatex[@]}" "${extra[@]}"
done
ask_for_fonts "$luatexdir/font/mapfile.c" luatex-map 2
compile luahbtex/font-mapfile "$objects/source/luatex-map.c" -O2 "${luatex[@]}"
for name in maincontrol mainbody; do
  compile "luahbtex/tex-$name" "$objects/source/$name.c" -O2 "${luatex[@]}"
done
compile luahbtex/luatex "$luatexdir/luatex.c" -O2 "${luatex[@]}"
compile luahbtex/checkpoint "$here/checkpoint.c" -O2 -DLATEXD_MAIN_BODY=main_body
compile luahbtex/setjmp "$here/setjmp.c" -O2 "${jumps[@]}"
compile luahbtex/absent "$here/luatex.c" -Oz "${lua[@]}"
compile luahbtex/synctex "$web2c/synctexdir/synctex.c" -Oz "${luatex[@]}"
compile luahbtex/md5 "$web2c/libmd5/md5.c" -Oz "${tex[@]}"
compile luahbtex/luazip "$luatexdir/luazip/src/luazip.c" -Oz "${lua[@]}" "${zzip[@]}"
for name in compat mime lua_preload; do
  compile "luahbtex/socket-$name" "$luatexdir/luasocket/src/$name.c" -Oz "${lua[@]}"
done
# MetaPost puts names and strings into its tables inside of `assert`.
for name in mp mpmath mpmathdouble mpmathdecimal mpstrings psout tfmin; do
  compile "luahbtex/$name" "$native/texk/web2c/$name.c" -Oz "${luatex[@]}" "${jumps[@]}" -UNDEBUG
done
for name in lmplib avl decContext decNumber; do
  compile "luahbtex/mplib-$name" "$web2c/mplibdir/$name.c" -Oz "${luatex[@]}"
done
for file in "$lua_source"/*.c; do
  name=$(basename "$file" .c)
  [[ $name == lua || $name == luac ]] || compile "lua/$name" "$file" -O2 "${lua[@]}" "${jumps[@]}"
done

link_luahbtex() {
  link luahbtex -O2 "${images[@]}" "${base_libraries[@]}" $(archives lua harfbuzz pplib zziplib libpng zlib) \
    -Wl,--export=total_pages -Wl,--wrap=stat
}
links+=(link_luahbtex)
