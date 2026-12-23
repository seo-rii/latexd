# Ghostscript turns PostScript figures into PDF. Its own build system knows best what belongs to it.
ghostscript=$(only "$sources"/ghostscript-*/)
gs=$objects/gs
if [ ! -d "$gs" ]; then
  mkdir -p "$gs"
  cp -r "$ghostscript"/. "$gs/"
  rm -rf "$gs"/{cups,doc,leptonica,tesseract}
  cp -r "$(only "$sources"/libjpeg9-*/)" "$gs/jpeg"
  cp -r "$(only "$sources"/freetype-*/)" "$gs/freetype"
  cp -r "$zlib" "$gs/zlib"
  cp -r "$libpng" "$gs/libpng"
fi
cp "$here/ghostscript/arch.h" "$gs/arch/wasm.h"
# In WebAssembly, a function can only be called with the type that it has.
sed -i 's/^typedef int (\*gs_fapi_get_server_param_callback)/typedef void (*gs_fapi_get_server_param_callback)/' \
  "$gs/base/gxfapi.h"
# This version of FreeType has no such file any more.
sed -i '/^\t\$(FTOBJ)ttsubpix\.\$(OBJ)$/d' "$gs/base/freetype.mak"
compile gs-host/system "$here/system.c" -Oz
compile gs-host/setjmp "$here/setjmp.c" -O2 "${jumps[@]}"

link_gs() {
  local flags="${base[*]} -Oz -DCMS_NO_PTHREADS ${jumps[*]}"
  local libraries="-lwasi-emulated-signal -lwasi-emulated-process-clocks -lwasi-emulated-getpid"
  (
    cd "$gs"
    # The two functions are the ones that `configure` gets wrong.
    ./configure --host=wasm32-wasi --build="$(gcc -dumpmachine)" CC="clang --target=wasm32-wasi" CCAUX=gcc \
      CPP="clang --target=wasm32-wasi -E" CFLAGS="$flags" \
      LDFLAGS="-Wl,--gc-sections -Wl,-z,stack-size=4194304 $libraries" \
      ac_cv_func_mkstemp=yes ac_cv_func_fopen64=no \
      --with-arch_h="$gs/arch/wasm.h" --with-drivers=pdfwrite --with-libiconv=no \
      --disable-{compile-inits,contrib,cups,dbus,fontconfig,gtk,openjpeg,threading} \
      --without-{cal,gpdl,ijs,jbig2dec,libidn,libpaper,libtiff,pcl,pdf,pdftoraster,so,tesseract,urf,x,xps}
    # The reader for PDF is left out, and with it one of the functions in this table.
    sed -i '/zPDFSetParams}/d' "$gs/psi/zpdfops.c"
    sed -i "s|^EXTRALIBS=.*|& $objects/gs-host/system.o $objects/gs-host/setjmp.o|" Makefile
    make -j"$jobs"
  ) > "$gs/log" 2>&1 || { grep -E "error|\*\*\*" "$gs/log" >&2 || tail -40 "$gs/log" >&2; exit 1; }
  wasm-opt "${features[@]}" -Oz --strip-debug --strip-producers -o "$out/gs.wasm" "$gs/bin/gs"
  # The parts that are written in PostScript, fonts and color profiles.
  rm -rf "$out/gs"
  mkdir -p "$out/gs"
  cp -r "$gs/Resource" "$gs/iccprofiles" "$ghostscript/doc/COPYING" "$out/gs/"
}
links+=(link_gs)
