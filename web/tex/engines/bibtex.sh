translate bibtex.c
compile bibtex/bibtex "$native/texk/web2c/bibtex.c" -Oz "${tex[@]}"

link_bibtex() {
  link bibtex -Oz "${base_libraries[@]}"
}
links+=(link_bibtex)
