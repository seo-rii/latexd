/* What the host tells about packages and fonts, so that not every run has to read a list of all files and
   a table of all fonts. Each directory here has a file for each name that the host knows. */
#include <kpathsea/config.h>
#include <kpathsea/hash.h>

/* What the host says about this name, or NULL. The caller frees it. */
static char *about(const char *directories, const char *name) {
  const char *directory = getenv(directories);
  if (!directory) return NULL;
  string path = concat3(directory, "/", name);
  FILE *file = fopen(path, "r");
  free(path);
  if (!file) return NULL;
  size_t length = 0, space = 1024;
  char *text = xmalloc(space);
  for (size_t read; (read = fread(text + length, 1, space - length - 1, file)) > 0;) {
    length += read;
    if (length == space - 1) text = xrealloc(text, space *= 2);
  }
  fclose(file);
  text[length] = 0;
  return text;
}

/* For `latexd-names.h`: the directories in `ls-R` with a file of this name, or those that the host names, one
   per line and each with a slash at the end. */
const_string *latexd_lookup(hash_table_type table, const_string name) {
  const_string *known = hash_lookup(table, name);
  char *text = known ? NULL : about("LATEXD_NAMES", name);
  if (!text) return known;
  size_t length = strlen(text) + 1, count = 0;
  for (const char *at = text; *at; at++) count += *at == '\n';
  /* The caller only frees the list, and has made copies of the directories by then. */
  const_string *found = xmalloc((count + 1) * sizeof *found + length);
  char *line = memcpy(found + count + 1, text, length);
  free(text);
  for (size_t index = 0; index < count; index++) {
    found[index] = line;
    line = strchr(line, '\n');
    *line++ = 0;
  }
  found[count] = NULL;
  return found;
}

/* For the programs that `maps.sed` changes: the lines of the font map with the font that has this name for
   TeX or for PostScript, and those of all fonts with the same name for PostScript. */
char *latexd_map(const char *name) {
  return about("LATEXD_MAP", name);
}
