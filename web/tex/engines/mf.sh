# Metafont draws the fonts of which TeX Live has no outlines, and gftopk packs the result for TeX.
translate mfini.c mf0.c mf-pool.c gftopk.c
for file in mfini mf0 mf-pool; do
  compile "mf/$file" "$native/texk/web2c/$file.c" -O2 "${tex[@]}"
done
compile mf/mfextra "$web2c/mfextra.c" -O2 -DMFNOWIN "${tex[@]}"
compile mf/trap "$web2c/window/trap.c" -Oz -DMFNOWIN "${tex[@]}" -I"$web2c/window" -I"$native/texk/web2c/w2c"
compile gftopk/gftopk "$native/texk/web2c/gftopk.c" -Oz "${tex[@]}"

link_mf() {
  link mf -O2 "${base_libraries[@]}"
  link gftopk -Oz "${base_libraries[@]}"
}
links+=(link_mf)
