# Reads PDF files.
pplib_source=$texlive/libs/pplib/pplib-src/src
pplib=(-I"$pplib_source" -I"$pplib_source/util")
for file in "$pplib_source"/*.c "$pplib_source"/util/*.c; do
  name=$(basename "$file" .c)
  [[ $name == pptest* ]] || compile "pplib/$name" "$file" -Oz "${pplib[@]}" "${png[@]}"
done
