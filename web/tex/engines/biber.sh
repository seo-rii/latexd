# Biber: Perl with the modules that have parts in C, all in one program. The parts in Perl are packed
# by `build-tex.mjs`. Perl is first built for this machine, because it takes part in its own build.
perl_source=$(only "$sources"/perl-5*/)
perl_native=$native/perl
perl=$out/perl-source
xml=$(only "$sources"/libxml2-*/)
sombok=$(only "$sources"/sombok-*/)

# The modules of Perl itself, with their directories.
core_modules=(List/Util:cpan/Scalar-List-Utils Fcntl:ext/Fcntl POSIX:ext/POSIX IO:dist/IO Socket:cpan/Socket
  Time/HiRes:dist/Time-HiRes Cwd:dist/PathTools Sys/Hostname:ext/Sys-Hostname Encode:cpan/Encode
  Storable:dist/Storable B:ext/B mro:ext/mro PerlIO/encoding:ext/PerlIO-encoding
  PerlIO/scalar:ext/PerlIO-scalar Digest/MD5:cpan/Digest-MD5 Data/Dumper:dist/Data-Dumper
  File/Glob:ext/File-Glob Unicode/Normalize:dist/Unicode-Normalize Unicode/Collate:cpan/Unicode-Collate
  I18N/Langinfo:ext/I18N-Langinfo attributes:ext/attributes MIME/Base64:cpan/MIME-Base64
  Math/BigInt/FastCalc:cpan/Math-BigInt-FastCalc)
if [ ! -f "$perl_native/configured" ]; then
  rm -rf "$perl_native"
  mkdir -p "$perl_native"
  (
    cd "$perl_native"
    sh "$perl_source/Configure" -des -Dmksymlinks -Dcc=cc -Uusethreads -Duse64bitint -Uusedl -Dprefix=/perl \
      -Dman1dir=none -Dman3dir=none -Donlyextensions="$(printf '%s ' "${core_modules[@]%%:*}")"
    make -j"$jobs" perl
  ) > "$native/log" 2>&1 < /dev/null || { tail -40 "$native/log" >&2; exit 1; }
  touch "$perl_native/configured"
fi
# The tables of old encodings for Chinese, Japanese and Korean are larger than everything else together.
for part in Byte Symbol Unicode; do
  core_modules+=("Encode/$part:cpan/Encode/$part")
done

# The configuration of this machine, with changes for WebAssembly.
rm -rf "$perl" "$out/perl"
mkdir -p "$perl/lib" "$out/perl" "$include/perl" "$include/libxml2/libxml" "$include/btparse" "$include/sombok"
cp "$perl_native"/*.{c,h,inc} "$perl_native"/{perly.act,perly.tab,config_h.SH,myconfig.SH,configpm,config.sh} "$perl/"
cat "$here/biber/config.sh" >> "$perl/config.sh"
(
  cd "$perl"
  rm config.h
  sh ./config_h.SH
  sed -i -E '/^#define (HAS_GROUP|HAS_PASSWD)/d' unixish.h
  mkdir Porting
  cp "$perl_native"/Porting/{Glossary,pod_lib.pl} Porting/
  "$perl_native/miniperl" -I"$perl_native/lib" configpm
) > "$native/log" 2>&1 || { tail -40 "$native/log" >&2; exit 1; }
mv "$perl"/lib/Config*.p[lm] "$out/perl/"

perl_flags=(-O2 -include "$here/biber/perl-system.h" "${jumps[@]}" -fwrapv -fno-strict-aliasing -D_GNU_SOURCE
  -Wno-int-conversion)
for name in av scope op peep doop doio dump gv hv mg reentr mro_core perl perly pp pp_hot pp_ctl pp_sys utf8 sv \
  taint toke util deb run builtin universal class pad globals keywords perlio numeric mathoms locale pp_pack \
  pp_sort caretx dquote time64 regcomp regcomp_debug regcomp_invlist regcomp_study regcomp_trie regexec; do
  compile "perl/$name" "$perl/$name.c" "${perl_flags[@]}" -DPERL_CORE -I"$perl"
done

modules=()
compile_module() { # <name> <version> <directory> <C files>... -- <flags>...
  local name=$1 version=$2 directory=$3 file files=()
  shift 3
  while [ "$1" != -- ]; do
    files+=("$1")
    shift
  done
  shift
  modules+=("$name")
  for file in "${files[@]}"; do
    # Headers and data are named relative to the directory.
    pushd "$directory" > /dev/null
    compile "perl-modules/${name//::/-}-$(basename "$file" .c)" "$file" "${perl_flags[@]}" \
      "-DVERSION=\"$version\"" "-DXS_VERSION=\"$version\"" -I. "$@" -I"$perl"
    popd > /dev/null
  done
}
# The build for this machine has written the C code of these.
for module in "${core_modules[@]}"; do
  name=${module%%:*}
  directory=$perl_native/${module#*:}
  setting() { sed -n "s/^$1 = //p" "$directory/Makefile"; }
  flags=($(setting INC) $(setting DEFINE))
  [ "$name" != Time/HiRes ] || flags=(-DTIME_HIRES_CLOCKID_T)
  compile_module "${name//\//::}" "$(setting XS_VERSION)" "$directory" \
    $(cd "$directory" && ls -- *.o | sed 's/\.o$/.c/') -- "${flags[@]}"
done
package_module() { # <name> <package> <XS file> <more C files>... -- <flags>...
  local name=$1 directory version file=$3 typemap=() more=()
  directory=$(only "$sources/$2"-[0-9]*/)
  version=$(sed -nE "/VERSION *=/{s/.*[\"' ]v?([0-9][0-9._]*).*/\\1/p;q}" \
    "$(find "$directory" -path "*/${name//:://}.pm" -o -path "$directory/${name##*:}.pm" | head -1)")
  shift 3
  [ ! -f "$directory/typemap" ] || typemap=(-typemap "$directory/typemap")
  local source=$directory/$(dirname "$file")/latexd-${name//::/-}.c
  (
    cd "$(dirname "$directory/$file")"
    "$perl_native/miniperl" -I"$perl_native/lib" "$perl_native/lib/ExtUtils/xsubpp" -noprototypes \
      -typemap "$perl_native/lib/ExtUtils/typemap" "${typemap[@]}" "$(basename "$file")"
  ) > "$source"
  while [ "$1" != -- ]; do
    more+=("$directory/$1")
    shift
  done
  compile_module "$name" "$version" "$(dirname "$source")" "$source" "${more[@]}" "$@"
}
package_module Clone libclone-perl Clone.xs --
package_module Sort::Key libsort-key-perl Key.xs --
package_module autovivification libautovivification-perl autovivification.xs --
package_module Params::Util libparams-util-perl Util.xs --
package_module Params::Validate::XS libparams-validate-perl lib/Params/Validate/XS.xs -- -I../../../c
package_module DateTime libdatetime-perl DateTime.xs --
package_module Text::CSV_XS libtext-csv-xs-perl CSV_XS.xs --
package_module Variable::Magic libvariable-magic-perl Magic.xs --
package_module Sub::Name libsub-name-perl Name.xs --
package_module Sub::Identify libsub-identify-perl Identify.xs --
printf '#define HAVE_%s 1\n' SIZE_T SSIZE_T TIME TIME_H SYS_TIME_H > "$include/perl/LMUconfig.h"
package_module List::MoreUtils::XS liblist-moreutils-xs-perl XS.xs -- -I"$include/perl"

# XML::LibXML with libxml2.
version=$(basename "$xml" | grep -oE '[0-9]+\.[0-9]+\.[0-9]+')
sed -E 's/@VERSION@/'"$version"'/; s/@LIBXML_VERSION_NUMBER@/'"$(printf '%d%02d%02d' ${version//./ })"'/; s/@(LIBXML_VERSION_EXTRA|MODULE_EXTENSION)@//;
  s/@WITH_(TRIO|THREADS|THREAD_ALLOC|FTP|HTTP|LEGACY|ICONV|ICU|DEBUG|MEM_DEBUG|RUN_DEBUG|MODULES|ZLIB|LZMA)@/0/;
  s/@WITH_[A-Z0-9_]*@/1/' "$xml/include/libxml/xmlversion.h.in" > "$include/libxml2/libxml/xmlversion.h"
cp "$here/biber/libxml2.h" "$include/libxml2/config.h"
xml_flags=(-I"$include/libxml2" -I"$xml/include")
for name in SAX entities encoding error parserInternals parser tree hash list xmlIO xmlmemory uri valid xlink \
  HTMLparser HTMLtree xpath xpointer xinclude globals threads c14n xmlstring buf xmlregexp xmlschemas \
  xmlschemastypes xmlunicode xmlreader relaxng dict SAX2 xmlwriter chvalid pattern xmlsave schematron catalog \
  DOCBparser; do
  compile "libxml2/$name" "$xml/$name.c" -O2 -DHAVE_CONFIG_H -D_GNU_SOURCE "${xml_flags[@]}"
done
package_module XML::LibXML libxml-libxml-perl LibXML.xs Av_CharPtrPtr.c dom.c perl-libxml-mm.c perl-libxml-sax.c \
  xpath.c -- "${xml_flags[@]}" -DHAVE_UTF8
package_module XML::LibXML::Devel libxml-libxml-perl Devel.xs -- "${xml_flags[@]}" -DHAVE_UTF8

# Text::BibTeX with its parser.
btparse=$(only "$sources"/libtext-bibtex-perl-*/)/btparse/src
sed -E 's/\[% F?PACKAGE %\]/"btparse"/; s/\[% VERSION %\]/"0"/; s/\[% ALLOCA_H %\]/define HAVE_ALLOCA_H 1/;
  s/\[% (VSNPRINTF|STRLCAT) %\]/define HAVE_\1 1/' "$btparse/bt_config.h.in" > "$include/btparse/bt_config.h"
for file in "$btparse"/*.c; do
  compile "btparse/$(basename "$file" .c)" "$file" -O2 -D_GNU_SOURCE -I"$include/btparse" -I"$perl"
done
package_module Text::BibTeX libtext-bibtex-perl xscode/BibTeX.xs xscode/btxs_support.c -- -I"$btparse"

# Unicode::LineBreak with sombok.
sed -E 's/"config.h"/"EXTERN.h"\n#include "perl.h"\n#include "XSUB.h"/; s/@PACKAGE_VERSION@/2/; s/@SOMBOK_UNICHAR_T@/U32/;
  s/@SOMBOK_UNICHAR_T_IS_[A-Z_]*@//' "$sombok/include/sombok.h.in" > "$include/sombok/sombok.h"
for name in break charprop gcstring linebreak southeastasian utf8 utils "$(cat "$sombok/UNICODE")"; do
  compile "sombok/$name" "$sombok/lib/$name.c" "${perl_flags[@]}" -DHAVE_CONFIG_H -I"$include/sombok" \
    -I"$sombok/include" -I"$perl"
done
package_module Unicode::LineBreak libunicode-linebreak-perl LineBreak.xs -- -DHAVE_CONFIG_H -I"$include/sombok" \
  -I"$sombok/include"

for name in "${modules[@]}"; do
  echo "MODULE(\"$name\", boot_${name//::/__})"
done > "$include/perl/modules.h"
compile biber/main "$here/biber/main.c" "${perl_flags[@]}" -I"$include/perl" -I"$perl"
compile biber/perl-system "$here/biber/system.c" -O2 -include "$here/biber/perl-system.h"
compile biber/system "$here/system.c" -Oz
compile biber/setjmp "$here/setjmp.c" -O2 "${jumps[@]}"

link_biber() {
  link biber -O2 $(archives perl-modules perl libxml2 btparse sombok)
}
links+=(link_biber)
