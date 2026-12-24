# HarfBuzz with Graphite choose and place glyphs.
harfbuzz=$(only "$sources"/harfbuzz-*/)/src
graphite=$(only "$sources"/graphite2-*/)
shaping=(-I"$harfbuzz" -I"$graphite/include" -DGRAPHITE2_STATIC)
compile harfbuzz/harfbuzz "$harfbuzz/harfbuzz.cc" -O2 "${shaping[@]}" -DHAVE_GRAPHITE2 -DHB_NO_MT \
  -fno-exceptions -fno-rtti
for file in "$graphite"/src/*.cpp; do
  name=$(basename "$file" .cpp)
  [[ $name == direct_machine || $name == json ]] || compile "harfbuzz/graphite-$name" "$file" -O2 \
    "${shaping[@]}" -I"$graphite/src" -DGRAPHITE2_NTRACING -DGRAPHITE2_BUILTINS -fno-exceptions -fno-rtti
done
