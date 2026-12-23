/* The fonts that XeTeX finds by name. Fontconfig would open every font to list them. Here, a list
   that was made with the packs of fonts has a line for each, with the fields of `names` separated
   by tabs, and the byte 31 after each of several values. The names of the font include the one that
   PostScript uses. */
#include <fontconfig/fontconfig.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LIST "/texmf/fonts.txt"

static const char *const names[] = {FC_FILE,   FC_INDEX, FC_WEIGHT,  FC_WIDTH,
                                    FC_SLANT, FC_FAMILY, FC_STYLE, FC_FULLNAME};
enum { FIELDS = sizeof(names) / sizeof(*names) };

/* Each field ends one byte before the next one begins. */
struct FcPattern {
  char *fields[FIELDS + 1];
};

static FcFontSet fonts;

static void add(char *line) {
  FcPattern *font = calloc(1, sizeof(*font));
  if (font == NULL) abort();
  for (int field = 0; field < FIELDS; field++) {
    char *end = line + strcspn(line, field + 1 < FIELDS ? "\t\n" : "\n");
    if (field + 1 < FIELDS && *end != '\t') {
      free(font);
      return;
    }
    *end = 0;
    for (char *at = line; at < end; at++) {
      if (*at == 31) *at = 0;
    }
    font->fields[field] = line;
    font->fields[field + 1] = line = end + 1;
  }
  if (fonts.nfont == fonts.sfont) {
    fonts.sfont = fonts.sfont * 2 + 1024;
    fonts.fonts = realloc(fonts.fonts, sizeof(*fonts.fonts) * fonts.sfont);
    if (fonts.fonts == NULL) abort();
  }
  fonts.fonts[fonts.nfont++] = font;
}

FcBool FcInit(void) { return FcTrue; }
int FcGetVersion(void) { return FC_VERSION; }
FcConfig *FcConfigGetCurrent(void) { return NULL; }
FcPattern *FcNameParse(const FcChar8 *name) { return NULL; }
void FcPatternDestroy(FcPattern *pattern) {}
FcObjectSet *FcObjectSetBuild(const char *first, ...) { return NULL; }
void FcObjectSetDestroy(FcObjectSet *objects) {}

FcFontSet *FcFontList(FcConfig *config, FcPattern *pattern, FcObjectSet *objects) {
  FILE *file = fonts.nfont == 0 ? fopen(LIST, "rb") : NULL;
  if (file == NULL) return &fonts;
  fseek(file, 0, SEEK_END);
  long size = ftell(file);
  rewind(file);
  char *text = malloc(size + 1);
  if (text == NULL) abort();
  size = fread(text, 1, size, file);
  fclose(file);
  text[size] = 0;
  for (char *line = text; *line != 0;) {
    char *next = line + strcspn(line, "\n");
    if (*next != 0) next++;
    /* `add` changes the end of the line. */
    add(line);
    line = next;
  }
  return &fonts;
}

FcResult FcPatternGetString(const FcPattern *pattern, const char *object, int index, FcChar8 **value) {
  for (int field = 0; field < FIELDS; field++) {
    if (strcmp(names[field], object) != 0) continue;
    const char *end = pattern->fields[field + 1] - 1;
    for (char *at = pattern->fields[field]; at < end; at += strlen(at) + 1) {
      if (index-- == 0) {
        *value = (FcChar8 *)at;
        return FcResultMatch;
      }
    }
  }
  return FcResultNoMatch;
}

FcResult FcPatternGetInteger(const FcPattern *pattern, const char *object, int index, int *value) {
  FcChar8 *text;
  if (FcPatternGetString(pattern, object, index, &text) != FcResultMatch) return FcResultNoMatch;
  *value = atoi((char *)text);
  return FcResultMatch;
}
