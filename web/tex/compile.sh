#!/usr/bin/env bash
# Compiles programs of TeX Live for WebAssembly.
#
#   compile.sh <sources> <output> [<engine>...]
#
# An engine is the name of a script in `engines`; without any, all are compiled. <sources> holds what
# `apt-get source` unpacks for the packages in `sources.txt`. This needs clang and lld with wasi-libc,
# binaryen, the tools of ICU, and a native C and C++ compiler for the programs that write C code. What
# the daemon uses is in <output>/daemon. For that, npm has to fetch a newer binaryen.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
sources=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
shift 2
engines=("$@")
if [ ${#engines[@]} -eq 0 ]; then
  engines=($(cd "$here/engines" && ls -- *.sh | sed 's/\.sh$//'))
fi
jobs=$(nproc)

only() {
  if [ $# -ne 1 ] || [ ! -d "$1" ]; then
    echo "expected exactly one source directory, found: $*" >&2
    return 1
  fi
  echo "${1%/}"
}
texlive=$(only "$sources"/texlive-bin-*/)
zlib=$(only "$sources"/zlib-*/)
libpng=$(only "$sources"/libpng1.6-*/ 2>/dev/null || only "$sources"/libpng-*/)
web2c=$texlive/texk/web2c

# The Pascal sources of the engines are translated to C by programs that run here.
native=$out/native
mkdir -p "$native/texk/kpathsea" "$native/texk/web2c"
if [ ! -f "$native/configured" ]; then
  (
    cd "$native/texk/kpathsea"
    "$texlive/texk/kpathsea/configure" --disable-shared --enable-static
    make -j"$jobs"
    cd ../web2c
    others=(tex etex aleph ptex eptex uptex euptex luatex luatex53 luahbtex luajittex luajithbtex
      xetex mf mf-nowin mflua mfluajit mp pmp upmp hitex)
    "$web2c/configure" --disable-shared --enable-pdftex "${others[@]/#/--disable-}" \
      --with-system-zlib --with-system-libpng --without-x
  ) > "$native/log" 2>&1 || { tail -40 "$native/log" >&2; exit 1; }
  touch "$native/configured"
fi
translate() { # <C files in texk/web2c>
  make -C "$native/texk/web2c" "$@" > "$native/log" 2>&1 || { tail -40 "$native/log" >&2; exit 1; }
}

objects=$out/objects
include=$out/include
# `KEEP_OBJECTS=1` only compiles what is missing, for work on these scripts.
[ -n "${KEEP_OBJECTS:-}" ] || rm -rf "$objects"
rm -rf "$include"
mkdir -p "$objects/source" "$include"/{kpathsea,w2c,png}
failed=$objects/failed
rm -f "$failed" "$objects/log"

# The configuration is that of this machine, apart from what differs in WebAssembly.
absent='IPC|HAVE_PWD_H|HAVE_SYS_WAIT_H|HAVE_SYS_TIMEB_H|HAVE_FTIME|HAVE_MKSTEMP|HAVE_MKDTEMP|HAVE_MKTEMP|HAVE_GETWD|HAVE_SETLOCALE'
adapt() {
  sed -E "s/^#define (SIZEOF_LONG|SIZEOF_VOID_P) 8/#define \\1 4/; s/^#define ($absent) .*//" "$1"
}
adapt "$native/texk/kpathsea/c-auto.h" > "$include/kpathsea/c-auto.h"
adapt "$native/texk/web2c/w2c/c-auto.h" > "$include/w2c/c-auto.h"
cp "$native/texk/kpathsea/paths.h" "$native/texk/kpathsea/kpathsea.h" "$include/kpathsea/"
cp "$libpng/scripts/pnglibconf.h.prebuilt" "$include/png/pnglibconf.h"

base=(--target=wasm32-wasi -DNDEBUG -w -ffunction-sections -fdata-sections
  -isystem "$here/include" -include latexd-compat.h
  -D_WASI_EMULATED_SIGNAL -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_GETPID)
kpathsea=(-DHAVE_CONFIG_H -I"$include" -I"$include/kpathsea" -I"$texlive/texk" -I"$texlive/texk/kpathsea")
png=(-DHAVE_UNISTD_H=1 -I"$include/png" -I"$zlib" -I"$libpng")
tex=("${kpathsea[@]}" "${png[@]}" -I"$include/w2c" -I"$native/texk/web2c" -I"$web2c" -I"$web2c/libmd5"
  -I"$web2c/synctexdir")
# For code that calls `setjmp` and expects to come back.
jumps=(-DLATEXD_JUMPS -mllvm -wasm-enable-sjlj -mexception-handling)

running=0
compile() { # <object> <source> <flags...>
  local object=$1 source=$2 compiler=clang
  shift 2
  [ -z "${KEEP_OBJECTS:-}" ] || [ ! -f "$objects/$object.o" ] || return 0
  mkdir -p "$objects/${object%/*}"
  case $source in *.cc | *.cpp) compiler=clang++ ;; esac
  { "$compiler" "${base[@]}" "$@" -c "$source" -o "$objects/$object.o" 2>> "$objects/log" \
    || echo "$source" >> "$failed"; } &
  running=$((running + 1))
  if [ "$running" -ge "$jobs" ]; then
    wait -n
    running=$((running - 1))
  fi
}
finish() {
  wait
  running=0
  if [ -f "$failed" ]; then
    echo "cannot compile:" >&2
    cat "$failed" "$objects/log" >&2
    exit 1
  fi
}
# The main loop of TeX tells the host when it has read a line.
compile_tex() { # <directory> <name> <flags...>
  local directory=$1 name=$2 file changes
  shift 2
  for file in "${name}ini" "${name}0"; do
    # The program starts in the first file. The main loop is in the second one.
    if [ "$file" = "${name}ini" ]; then changes=2; else changes=3; fi
    sed -f "$here/between_lines.sed" "$native/texk/web2c/$file.c" > "$objects/source/$file.c"
    if [ "$(grep -c latexd_continues "$objects/source/$file.c")" != "$changes" ]; then
      echo "$file.c does not have the expected form" >&2
      exit 1
    fi
    compile "$directory/$file" "$objects/source/$file.c" "$@"
  done
  compile "$directory/$name-pool" "$native/texk/web2c/$name-pool.c" "$@"
  compile "$directory/checkpoint" "$here/checkpoint.c" -O2
}
# Lets a program ask the host for single lines of its font map.
ask_for_fonts() { # <C file> <name of the new file> <number of places>
  sed -f "$here/maps.sed" "$1" > "$objects/source/$2.c"
  if [ "$(grep -c '^latexd_ask' "$objects/source/$2.c")" != "$3" ]; then
    echo "$1 does not have the expected form" >&2
    exit 1
  fi
}
# Compiles a library that several engines have in common.
used=" "
use() { # <name>
  case $used in *" $1 "*) return 0 ;; esac
  used+="$1 "
  source "$here/libraries/$1.sh"
}
archive() { # <name>
  llvm-ar-18 rcs "$objects/$1.a" "$objects/$1"/*.o 2>/dev/null || llvm-ar rcs "$objects/$1.a" "$objects/$1"/*.o
}
archives() { # <name...>
  local name
  for name in "$@"; do
    [ -f "$objects/$name.a" ] || archive "$name"
    echo "$objects/$name.a"
  done
}
features=(--enable-mutable-globals --enable-bulk-memory --enable-sign-ext --enable-nontrapping-float-to-int
  --enable-exception-handling)
link() { # <program> <optimization> <libraries and flags...>
  local name=$1 level=$2
  shift 2
  clang++ --target=wasm32-wasi -o "$objects/$name.wasm" "$objects/$name"/*.o "$@" \
    -mmutable-globals -Wl,--gc-sections -Wl,--error-limit=0 -Wl,-z,stack-size=4194304 -Wl,--export=__stack_pointer \
    -lwasi-emulated-signal -lwasi-emulated-process-clocks -lwasi-emulated-getpid
  { wasm-opt "${features[@]}" "$level" --strip-debug --strip-producers \
    -o "$out/$name.wasm" "$objects/$name.wasm" 2>> "$objects/log" || echo "$name.wasm" >> "$failed"; } &
}

# What all programs share. TeX itself is compiled for speed and most of the rest for size.
for name in basechsuffix chartostring coredump eofeoln fprintreal input2int inputint main openclose \
  printversion setupvar uexit usage version zround; do
  compile "web2c/$name" "$web2c/lib/$name.c" -Oz "${tex[@]}"
done
for name in $(sed -n '/^libkpathsea_la_SOURCES = /,/^$/p' "$texlive/texk/kpathsea/Makefile.am" \
  | grep -o '[a-z0-9-]*\.c') xfseeko.c xftello.c; do
  changes=()
  case $name in
    tex-make.c) changes=(-include latexd-scripts.h) ;;
    db.c) changes=(-include latexd-names.h) ;;
  esac
  compile "kpathsea/${name%.c}" "$texlive/texk/kpathsea/$name" -O2 "${kpathsea[@]}" -DMAKE_KPSE_DLL "${changes[@]}"
done
for name in adler32 compress crc32 deflate infback inffast inflate inftrees trees uncompr zutil \
  gzclose gzlib gzread gzwrite; do
  compile "zlib/$name" "$zlib/$name.c" -O2 -DHAVE_UNISTD_H=1 -I"$zlib"
done
for name in png pngerror pngget pngmem pngpread pngread pngrio pngrtran pngrutil pngset pngtrans \
  pngwio pngwrite pngwtran pngwutil; do
  compile "libpng/$name" "$libpng/$name.c" -O2 "${png[@]}"
done
compile kpathsea/system "$here/system.c" -Oz
compile kpathsea/names "$here/names.c" -O2 "${kpathsea[@]}" -DMAKE_KPSE_DLL
compile kpathsea/images "$here/images.c" -O2 -I"$here/../../crates/tex-native-session/shim"
# Programs that are linked with these do not compress a picture again that they have compressed in an
# earlier run.
images=("$objects/kpathsea/images.o")
for name in deflate deflateInit_ deflateReset deflateEnd compress2 png_read_update_info png_read_row \
  png_read_image png_set_gamma png_destroy_read_struct png_get_image_height; do
  images+=("-Wl,--wrap=$name")
done

# Each script compiles an engine and defines a function that links it.
links=()
for engine in "${engines[@]}"; do
  source "$here/engines/$engine.sh"
done
finish
rm -f "$objects"/*.a
base_libraries=($(archives web2c kpathsea))
for step in "${links[@]}"; do
  "$step"
done
finish

# Clang 18 throws exceptions in a form that browsers run. The runtime of the daemon only knows the
# one that became the standard.
mkdir -p "$out/daemon"
for engine in pdftex xetex xdvipdfmx luahbtex; do
  [ -f "$out/$engine.wasm" ] || continue
  if [ "$engine" = pdftex ]; then
    cp "$out/$engine.wasm" "$out/daemon/"
  else
    npx --yes --package=binaryen@134.0.0 wasm-opt "${features[@]}" --enable-reference-types \
      --translate-to-exnref -O1 -o "$out/daemon/$engine.wasm" "$out/$engine.wasm"
  fi
done
for data in "$out"/icudt*.dat; do
  [ ! -f "$data" ] || mv "$data" "$out/daemon/"
done
ls -l "$out"/*.wasm "$out"/daemon
