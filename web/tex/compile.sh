#!/usr/bin/env bash
# Compiles pdfTeX and BibTeX for WebAssembly from the sources of TeX Live. The only change is a call
# in the main loop of TeX, where a system can copy the engine.
#
#   compile.sh <sources> <output>
#
# <sources> holds what `apt-get source texlive-bin zlib libpng1.6` unpacks. It needs clang and lld
# with wasi-libc, binaryen, and a native C and C++ compiler for the programs that write C code.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
sources=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
jobs=$(nproc)

only() {
  if [ $# -ne 1 ] || [ ! -d "$1" ]; then
    echo "expected exactly one source directory, found: $*" >&2
    return 1
  fi
  echo "$1"
}
texlive=$(only "$sources"/texlive-bin-*/)
texlive=${texlive%/}
zlib=$(only "$sources"/zlib-*/)
libpng=$(only "$sources"/libpng1.6-*/ 2>/dev/null || only "$sources"/libpng-*/)
xpdf=$texlive/libs/xpdf/xpdf-src
web2c=$texlive/texk/web2c

# The Pascal sources of the engines are translated to C by programs that run here.
native=$out/native
mkdir -p "$native/texk/kpathsea" "$native/texk/web2c"
if [ ! -f "$native/done" ]; then
  (
    cd "$native/texk/kpathsea"
    "$texlive/texk/kpathsea/configure" --disable-shared --enable-static
    make -j"$jobs"
    cd ../web2c
    others=(tex etex aleph ptex eptex uptex euptex luatex luatex53 luahbtex luajittex luajithbtex
      xetex mf mf-nowin mflua mfluajit mp pmp upmp hitex)
    "$web2c/configure" --disable-shared --enable-pdftex "${others[@]/#/--disable-}" \
      --with-system-zlib --with-system-libpng --without-x
    make pdftexini.c pdftex0.c pdftex-pool.c bibtex.c
  ) > "$native/log" 2>&1 || { tail -40 "$native/log" >&2; exit 1; }
  touch "$native/done"
fi

objects=$out/objects
include=$out/include
rm -rf "$objects" "$include"
mkdir -p "$objects"/{source,pdftex,bibtex,web2c,kpathsea} "$include"/{kpathsea,w2c,png}

# The configuration is that of this machine, apart from what differs in WebAssembly.
absent='IPC|HAVE_PWD_H|HAVE_SYS_WAIT_H|HAVE_SYS_TIMEB_H|HAVE_FTIME|HAVE_MKSTEMP|HAVE_MKDTEMP|HAVE_MKTEMP|HAVE_GETWD|HAVE_SETLOCALE'
adapt() {
  sed -E "s/^#define (SIZEOF_LONG|SIZEOF_VOID_P) 8/#define \\1 4/; s/^#define ($absent) .*//" "$1"
}
adapt "$native/texk/kpathsea/c-auto.h" > "$include/kpathsea/c-auto.h"
adapt "$native/texk/web2c/w2c/c-auto.h" > "$include/w2c/c-auto.h"
cp "$native/texk/kpathsea/paths.h" "$include/kpathsea/"
cp "$libpng/scripts/pnglibconf.h.prebuilt" "$include/png/pnglibconf.h"
cat > "$include/aconf.h" <<'HEADER'
#include <aconf2.h>
#define HAVE_DIRENT_H 1
#define HAVE_FSEEKO 1
HEADER

base=(--target=wasm32-wasi -DNDEBUG -w -ffunction-sections -fdata-sections
  -isystem "$here/include" -include latexd-compat.h
  -D_WASI_EMULATED_SIGNAL -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_GETPID)
kpathsea=(-DHAVE_CONFIG_H -I"$include" -I"$include/kpathsea" -I"$texlive/texk" -I"$texlive/texk/kpathsea")
tex=("${kpathsea[@]}" -I"$include/w2c" -I"$include/png" -I"$native/texk/web2c" -I"$web2c"
  -I"$web2c/pdftexdir" -I"$web2c/libmd5" -I"$web2c/synctexdir" -I"$zlib" -I"$libpng" -I"$xpdf")
engine=("${tex[@]}" -DpdfTeX -D__SyncTeX__ '-DSYNCTEX_ENGINE_H="synctex-pdftex.h"')
pdf=(-I"$include" -I"$xpdf" -I"$xpdf/goo" -I"$xpdf/fofi" -I"$xpdf/xpdf" -I"$xpdf/splash"
  -DPDF_PARSER_ONLY -fno-exceptions -fno-rtti)

running=0
failed=$objects/failed
compile() { # <compiler> <optimization> <object> <source> <flags...>
  local compiler=$1 level=$2 object=$3 source=$4
  shift 4
  { "$compiler" "$level" "${base[@]}" "$@" -c "$source" -o "$objects/$object.o" 2>> "$objects/log" \
    || echo "$source" >> "$failed"; } &
  running=$((running + 1))
  if [ "$running" -ge "$jobs" ]; then
    wait -n
    running=$((running - 1))
  fi
}

# TeX itself is compiled for speed and everything else for size.
for name in pdftexini pdftex0; do
  sed -f "$here/between_lines.sed" "$native/texk/web2c/$name.c" > "$objects/source/$name.c"
  if ! grep -q latexd_continues "$objects/source/$name.c"; then
    echo "$name.c does not have the expected form" >&2
    exit 1
  fi
  compile clang -O2 "pdftex/$name" "$objects/source/$name.c" "${engine[@]}"
done
compile clang -O2 pdftex/pdftex-pool "$native/texk/web2c/pdftex-pool.c" "${engine[@]}"
compile clang -O2 pdftex/checkpoint "$here/checkpoint.c"
compile clang -O2 pdftex/pdftexextra "$web2c/pdftexdir/pdftexextra.c" "${engine[@]}"
compile clang -Oz pdftex/synctex "$web2c/synctexdir/synctex.c" "${engine[@]}"
compile clang -Oz pdftex/md5 "$web2c/libmd5/md5.c" "${tex[@]}"
for name in avl avlstuff epdf mapfile pkin subfont tounicode utils vfpacket writeenc writefont \
  writeimg writejbig2 writejpg writepng writet1 writet3 writettf writezip; do
  compile clang -O2 "pdftex/$name" "$web2c/pdftexdir/$name.c" "${tex[@]}"
done
compile clang++ -Oz pdftex/pdftoepdf "$web2c/pdftexdir/pdftoepdf.cc" "${tex[@]}" "${pdf[@]}"
for name in $(grep -o 'XPDF_TREE@/[A-Za-z0-9/]*\.cc' "$texlive/libs/xpdf/Makefile.am" | grep -v splash/ \
  | sed 's#XPDF_TREE@/##' | sort -u); do
  compile clang++ -Oz "pdftex/xpdf-$(basename "$name" .cc)" "$xpdf/$name" "${pdf[@]}"
done
for name in adler32 compress crc32 deflate infback inffast inflate inftrees trees uncompr zutil \
  gzclose gzlib gzread gzwrite; do
  compile clang -O2 "pdftex/zlib-$name" "$zlib/$name.c" -DHAVE_UNISTD_H -I"$zlib"
done
for name in png pngerror pngget pngmem pngpread pngread pngrio pngrtran pngrutil pngset pngtrans \
  pngwio pngwrite pngwtran pngwutil; do
  compile clang -O2 "pdftex/libpng-$name" "$libpng/$name.c" -I"$zlib" -I"$libpng" -I"$include/png"
done
compile clang -Oz bibtex/bibtex "$native/texk/web2c/bibtex.c" "${tex[@]}"
for name in basechsuffix chartostring coredump eofeoln fprintreal input2int inputint main openclose \
  printversion setupvar uexit usage version zround; do
  compile clang -Oz "web2c/$name" "$web2c/lib/$name.c" "${tex[@]}"
done
for name in $(sed -n '/^libkpathsea_la_SOURCES = /,/^$/p' "$texlive/texk/kpathsea/Makefile.am" \
  | grep -o '[a-z0-9-]*\.c') xfseeko.c xftello.c; do
  compile clang -O2 "kpathsea/${name%.c}" "$texlive/texk/kpathsea/$name" "${kpathsea[@]}" -DMAKE_KPSE_DLL
done
compile clang -Oz kpathsea/system "$here/system.c"
compile clang -O2 kpathsea/images "$here/images.c" -I"$here/../../crates/tex-native-session/shim"
wait
if [ -f "$failed" ]; then
  echo "cannot compile:" >&2
  cat "$failed" "$objects/log" >&2
  exit 1
fi

for library in web2c kpathsea; do
  llvm-ar-18 rcs "$objects/$library.a" "$objects/$library"/*.o 2>/dev/null \
    || llvm-ar rcs "$objects/$library.a" "$objects/$library"/*.o
done
link() { # <name> <flags...>
  local name=$1
  shift
  clang++ --target=wasm32-wasi -o "$objects/$name.wasm" "$objects/$name"/*.o "$objects/kpathsea/system.o" "$@" \
    "$objects/web2c.a" "$objects/kpathsea.a" -mmutable-globals \
    -Wl,--gc-sections -Wl,-z,stack-size=4194304 -Wl,--export=__stack_pointer \
    -lwasi-emulated-signal -lwasi-emulated-process-clocks -lwasi-emulated-getpid
}
# Pictures that were compressed in an earlier run are not compressed again.
images=("$objects/kpathsea/images.o")
for name in deflate deflateInit_ deflateReset deflateEnd compress2 png_read_update_info png_read_row \
  png_read_image png_set_gamma png_destroy_read_struct png_get_image_height; do
  images+=("-Wl,--wrap=$name")
done
link pdftex "${images[@]}" -Wl,--export=totalpages
link bibtex
features=(--enable-mutable-globals --enable-bulk-memory --enable-sign-ext --enable-nontrapping-float-to-int)
wasm-opt "${features[@]}" -O2 --strip-debug --strip-producers -o "$out/pdftex.wasm" "$objects/pdftex.wasm" &
wasm-opt "${features[@]}" -Oz --strip-debug --strip-producers -o "$out/bibtex.wasm" "$objects/bibtex.wasm" &
wait
ls -l "$out"/*.wasm
