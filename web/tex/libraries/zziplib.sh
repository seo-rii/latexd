# Reads files in archives.
zzip_source=$(only "$sources"/zziplib-*/)/zzip
zzip=(-I"${zzip_source%/zzip}" -I"$include")
mkdir -p "$include/zzip"
for name in BYTESWAP_H DIRENT_H FNMATCH_H INTTYPES_H STDINT_H STRCASECMP STRINGS_H STRING_H STRNDUP SYS_PARAM_H \
  SYS_STAT_H SYS_TYPES_H UNISTD_H; do
  echo "#define ZZIP_HAVE_$name 1"
done > "$include/zzip/_config.h"
echo "#define ZZIP_off64_t off_t" >> "$include/zzip/_config.h"
for name in zip file dir stat info err plugin fetch; do
  compile "zziplib/$name" "$zzip_source/$name.c" -Oz "${zzip[@]}" "${png[@]}"
done
