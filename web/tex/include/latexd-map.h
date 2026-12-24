/* The end of the files that `maps.sed` changes. */
char *latexd_map(const char *name);

#ifdef FONTMAP_RMODE_REPLACE
/* xdvipdfmx only looks for names that fonts have for TeX. */
static void latexd_ask(const char *name) {
  static struct known {
    struct known *next;
    char name[];
  } *known;
  static int adding;
  if (adding || !fontmap || !name) return;
  for (struct known *at = known; at; at = at->next) {
    if (!strcmp(at->name, name)) return;
  }
  size_t length = strlen(name);
  struct known *next = malloc(sizeof *next + length + 1);
  strcpy(next->name, name);
  next->next = known;
  known = next;
  char *lines = ht_lookup_table(fontmap, name, length) ? NULL : latexd_map(name);
  adding = 1;
  for (char *line = lines ? strtok(lines, "\n") : NULL; line; line = strtok(NULL, "\n")) {
    if (strncmp(line, name, length) || line[length] != ' ') continue;
    fontmap_rec *record = NEW(1, fontmap_rec);
    pdf_init_fontmap_record(record);
    if (!pdf_read_fontmap_line(record, line, strlen(line), 0)) pdf_append_fontmap_record(record->map_name, record);
    pdf_clear_fontmap_record(record);
    RELEASE(record);
  }
  adding = 0;
  free(lines);
}
#else
/* pdfTeX links the first font of a name for PostScript with that name, so all these are added at once. */
static void latexd_ask(const char *name) {
  static struct avl_table *known;
  static int adding;
  char *lines = adding || !name ? NULL : latexd_map(name);
  if (!lines) return;
  if (!known) known = avl_create(comp_string_entry, NULL, &avl_xallocator);
  if (avl_find(known, lines)) {
    free(lines);
    return;
  }
  avl_probe(known, xstrdup(lines));
  mapitem before = *mitem;
  char *file = cur_file_name;
  adding = 1;
  for (char *line = strtok(lines, "\n"); line; line = strtok(NULL, "\n")) {
    mitem->mode = FM_DUPIGNORE;
    mitem->type = MAPLINE;
    mitem->line = line;
    cur_file_name = NULL;
    fm_scan_line();
  }
  adding = 0;
  *mitem = before;
  cur_file_name = file;
  free(lines);
}
#endif
