/* The part of fontconfig that XeTeX uses. fonts.c reads the fonts from a list. */
#ifndef LATEXD_FONTCONFIG_H
#define LATEXD_FONTCONFIG_H
#ifdef __cplusplus
extern "C" {
#endif
typedef unsigned char FcChar8;
typedef int FcBool;
#define FcFalse 0
#define FcTrue 1
typedef enum { FcResultMatch, FcResultNoMatch } FcResult;
typedef struct FcPattern FcPattern;
typedef struct FcObjectSet FcObjectSet;
typedef struct FcConfig FcConfig;
typedef struct { int nfont, sfont; FcPattern **fonts; } FcFontSet;
#define FC_VERSION 21500
#define FC_FILE "file"
#define FC_INDEX "index"
#define FC_WEIGHT "weight"
#define FC_WIDTH "width"
#define FC_SLANT "slant"
#define FC_FAMILY "family"
#define FC_STYLE "style"
#define FC_FULLNAME "fullname"
#define FC_FONTFORMAT "fontformat"
FcBool FcInit(void);
int FcGetVersion(void);
FcConfig *FcConfigGetCurrent(void);
FcPattern *FcNameParse(const FcChar8 *name);
void FcPatternDestroy(FcPattern *pattern);
FcObjectSet *FcObjectSetBuild(const char *first, ...);
void FcObjectSetDestroy(FcObjectSet *objects);
FcFontSet *FcFontList(FcConfig *config, FcPattern *pattern, FcObjectSet *objects);
FcResult FcPatternGetString(const FcPattern *pattern, const char *object, int index, FcChar8 **value);
FcResult FcPatternGetInteger(const FcPattern *pattern, const char *object, int index, int *value);
#ifdef __cplusplus
}
#endif
#endif
