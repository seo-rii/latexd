/*
 * Remembers what engines make of images, for later runs.
 *
 * pdfTeX and LuaTeX unpack many PNG files and compress their pixels again in every
 * run that places them, and `xdvipdfmx` compresses each picture. This file stands
 * between them and zlib and libpng. The results are kept in a directory.
 *
 * It is included in the library that is preloaded into native engines and in the
 * engines for WebAssembly, which define what differs: `EXPORT`, `INTERPOSE` for the
 * name under which the engine finds a function, and `LINKED_LIBRARIES` with a name for
 * each `real_` function if there is no dynamic linker. They also have `resolve`,
 * `checked`, `die`, `read_exact`, `write_all`, `real_unlink`, `real_rename`,
 * `picture_data`, and `active`, which says that `picture_data` works.
 */

/* The public part of zlib's z_stream, which has been the same since version 1. */
struct z_stream {
  const unsigned char *next_in;
  unsigned avail_in;
  unsigned long total_in;
  unsigned char *next_out;
  unsigned avail_out;
  unsigned long total_out;
};
enum { Z_OK = 0, Z_STREAM_END = 1, Z_BUF_ERROR = -5, Z_NO_FLUSH = 0, Z_FINISH = 4 };

#ifdef LINKED_LIBRARIES
#define REAL(result, name, ...) extern result real_##name(__VA_ARGS__);
#else
#define REAL(result, name, ...) static result (*real_##name)(__VA_ARGS__);
#endif
REAL(int, deflate, struct z_stream *, int)
REAL(int, deflate_init, struct z_stream *, int, const char *, int)
REAL(int, deflate_reset, struct z_stream *)
REAL(int, deflate_end, struct z_stream *)
REAL(int, compress2, unsigned char *, unsigned long *, const unsigned char *, unsigned long, int)
REAL(void, png_read_update_info, void *, void *)
REAL(void, png_read_row, void *, unsigned char *, unsigned char *)
REAL(void, png_read_image, void *, unsigned char **)
REAL(void, png_set_gamma, void *, double, double)
REAL(void, png_destroy_read_struct, void **, void **, void **)
REAL(unsigned, png_get_image_height, const void *, const void *)
REAL(size_t, png_get_rowbytes, const void *, const void *)
REAL(unsigned char, png_get_color_type, const void *, const void *)
REAL(unsigned char, png_get_bit_depth, const void *, const void *)
REAL(void *, png_get_io_ptr, const void *)
#undef REAL

#ifdef LINKED_LIBRARIES
static int images_supported(void) { return 1; }
#else
static void resolve_images(void) {
  real_deflate = dlsym(RTLD_NEXT, "deflate");
  real_deflate_init = dlsym(RTLD_NEXT, "deflateInit_");
  real_deflate_reset = dlsym(RTLD_NEXT, "deflateReset");
  real_deflate_end = dlsym(RTLD_NEXT, "deflateEnd");
  real_compress2 = dlsym(RTLD_NEXT, "compress2");
  real_png_read_update_info = dlsym(RTLD_NEXT, "png_read_update_info");
  real_png_read_row = dlsym(RTLD_NEXT, "png_read_row");
  real_png_read_image = dlsym(RTLD_NEXT, "png_read_image");
  real_png_set_gamma = dlsym(RTLD_NEXT, "png_set_gamma");
  real_png_destroy_read_struct = dlsym(RTLD_NEXT, "png_destroy_read_struct");
  real_png_get_image_height = dlsym(RTLD_NEXT, "png_get_image_height");
  real_png_get_rowbytes = dlsym(RTLD_NEXT, "png_get_rowbytes");
  real_png_get_color_type = dlsym(RTLD_NEXT, "png_get_color_type");
  real_png_get_bit_depth = dlsym(RTLD_NEXT, "png_get_bit_depth");
  real_png_get_io_ptr = dlsym(RTLD_NEXT, "png_get_io_ptr");
}

static int images_supported(void) {
  return real_deflate && real_deflate_init && real_deflate_reset && real_deflate_end &&
         real_compress2 && real_png_read_update_info && real_png_read_row &&
         real_png_read_image && real_png_set_gamma && real_png_destroy_read_struct &&
         real_png_get_image_height && real_png_get_rowbytes && real_png_get_color_type &&
         real_png_get_bit_depth && real_png_get_io_ptr;
}
#endif

/* pdfTeX unpacks some images and compresses the pixels in every run that places
 * them, which takes most of the time of a paper with large screenshots. The
 * result only depends on the input and the level. A stream that gets long is
 * therefore collected to its end and looked up by its hash. It starts with
 * zlib as usual, because the engine expects to see output from the start. */

#define LONG_STREAM ((size_t)256 * 1024)
#ifndef LONGEST_STREAM
#define LONGEST_STREAM ((size_t)512 * 1024 * 1024)
#endif

struct bytes {
  unsigned char *data;
  size_t length, capacity;
};

static struct {
  struct z_stream *stream;
  int level;
  enum { UNTRACKED, PASSING, COLLECTING, GIVING_UP, DELIVERING, REPLAYING } state;
  struct bytes input, output;
  size_t passed;    /* input that zlib has got */
  size_t delivered; /* output that the engine has got */
} packing;

static char packed_directory[PATH_MAX];

static void append(struct bytes *bytes, const void *more, size_t length) {
  if (bytes->length + length > bytes->capacity) {
    bytes->capacity = (bytes->length + length) * 3 / 2;
    bytes->data = checked(realloc(bytes->data, bytes->capacity));
  }
  memcpy(bytes->data + bytes->length, more, length);
  bytes->length += length;
}

static void clear(struct bytes *bytes) {
  free(bytes->data);
  memset(bytes, 0, sizeof *bytes);
}

/* A PNG file whose pixels the engine is writing. Its streams only depend on the
 * file, on how the engine wants the pixels and on the level. Once they have been
 * stored, the engine starts as usual, so that its first pixels can be compared
 * with those of the earlier run. From there on it gets the stored streams for
 * whatever it writes, and is told that there are no more rows. */
struct picture_stream {
  uint64_t first, first_hash[2]; /* the input of the first call */
  uint64_t length, hash[2];      /* the whole input, which names the result */
};

static struct {
  void *png;
  FILE *file;
  enum { NO_PIXELS, PIXELS, RECORDING, KNOWN } state;
  int level;
  unsigned expected, streams; /* that the image has and that were started */
  struct {
    double gamma[2];
    uint64_t color_type, bit_depth, row;
  } format;
  struct picture_stream stream[2];
  struct bytes output[2];
  char path[PATH_MAX + 64];
} picture;

static double picture_gamma[2]; /* of the picture that is written next */

static void track(struct z_stream *stream, int level) {
  if (stream && picture.state != NO_PIXELS) picture.streams++;
  clear(&packing.input);
  clear(&packing.output);
  packing.stream = stream;
  packing.level = level;
  packing.passed = packing.delivered = 0;
  packing.state = packed_directory[0] ? PASSING : UNTRACKED;
}

static uint64_t rotate(uint64_t value, int bits) { return value << bits | value >> (64 - bits); }

static uint64_t scramble(uint64_t value) {
  value = (value ^ value >> 33) * 0xff51afd7ed558ccdull;
  value = (value ^ value >> 33) * 0xc4ceb9fe1a85ec53ull;
  return value ^ value >> 33;
}

/* MurmurHash3_x64_128 by Austin Appleby, who placed it in the public domain. */
static void hash_bytes(const unsigned char *data, size_t length, uint64_t seed, uint64_t out[2]) {
  const uint64_t c1 = 0x87c37b91114253d5ull, c2 = 0x4cf5ad432745937full;
  uint64_t h1 = seed, h2 = seed;
  for (size_t at = 0; at < length; at += 16) {
    uint64_t k[2] = {0, 0};
    size_t rest = length - at;
    memcpy(k, data + at, rest < 16 ? rest : 16);
    h1 ^= rotate(k[0] * c1, 31) * c2;
    h1 = (rotate(h1, 27) + h2) * 5 + 0x52dce729;
    h2 ^= rotate(k[1] * c2, 33) * c1;
    h2 = (rotate(h2, 31) + h1) * 5 + 0x38495ab5;
  }
  h1 ^= length;
  h2 ^= length;
  h1 += h2;
  h2 += h1;
  h1 = scramble(h1);
  h2 = scramble(h2);
  out[0] = h1 + h2;
  out[1] = h2 + out[0];
}

static void packed_path(char *path, size_t size, const uint64_t hash[2]) {
  snprintf(path, size, "%s/%016llx%016llx", packed_directory, (unsigned long long)hash[0],
           (unsigned long long)hash[1]);
}

/* Gives zlib the input that was held back. Its output joins the output so far. */
static int compress_collected(struct z_stream *stream, int flush) {
  unsigned char *next_out = stream->next_out;
  unsigned avail_out = stream->avail_out;
  static unsigned char buffer[65536];
  int status = Z_OK;
  while (status == Z_OK) {
    size_t rest = packing.input.length - packing.passed;
    unsigned part = rest > (1u << 30) ? 1u << 30 : (unsigned)rest;
    stream->next_in = packing.input.data + packing.passed;
    stream->avail_in = part;
    stream->next_out = buffer;
    stream->avail_out = sizeof buffer;
    status = real_deflate(stream, part == rest ? flush : Z_NO_FLUSH);
    packing.passed += part - stream->avail_in;
    append(&packing.output, buffer, sizeof buffer - stream->avail_out);
    if (flush != Z_FINISH && packing.passed == packing.input.length && stream->avail_out) break;
  }
  stream->next_out = next_out;
  stream->avail_out = avail_out;
  return status;
}

static int read_packed(const char *path, struct bytes *bytes) {
  int fd = openat(AT_FDCWD, path, O_RDONLY | O_CLOEXEC);
  if (fd < 0) return 0;
  struct stat st;
  int complete = 0;
  if (!fstat(fd, &st)) {
    bytes->capacity = bytes->length = (size_t)st.st_size;
    bytes->data = checked(malloc(bytes->length + 1));
    complete = read_exact(fd, bytes->data, bytes->length) == 0;
  }
  if (complete)
    futimens(fd, NULL); /* The supervisor removes what was not used for longest. */
  else
    clear(bytes);
  close(fd);
  return complete;
}

/* The output so far has to be the start of the stored one. */
static int load_packed(const char *path) {
  struct bytes loaded = {0};
  if (!read_packed(path, &loaded)) return 0;
  if (loaded.length < packing.output.length ||
      memcmp(loaded.data, packing.output.data, packing.output.length)) {
    clear(&loaded);
    return 0;
  }
  clear(&packing.output);
  packing.output = loaded;
  return 1;
}

static void store_packed(const char *path, const unsigned char *data, size_t length) {
  char temporary[PATH_MAX + 96];
  snprintf(temporary, sizeof temporary, "%s.%d", path, (int)getpid());
  int fd = openat(AT_FDCWD, temporary, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
  if (fd < 0) return;
  int failed = write_all(fd, data, length);
  if (close(fd) || failed || real_rename(temporary, path)) real_unlink(temporary);
}

/* ---- pixels of PNG files ---- */

static void forget_picture(void) {
  clear(&picture.output[0]);
  clear(&picture.output[1]);
  picture.png = NULL;
  picture.state = NO_PIXELS;
}

/* The stream of the picture that is being written, or NULL. */
static struct picture_stream *picture_stream(void) {
  if (picture.state == NO_PIXELS || !picture.streams || picture.streams > picture.expected)
    return NULL;
  return &picture.stream[picture.streams - 1];
}

static int name_picture(void) {
  size_t length;
  unsigned char *data = picture_data(picture.file, &length, sizeof picture.format);
  if (!data) return 0;
  memcpy(data + length, &picture.format, sizeof picture.format);
  uint64_t hash[2];
  hash_bytes(data, length + sizeof picture.format, (uint64_t)picture.level + 200, hash);
  free(data);
  packed_path(picture.path, sizeof picture.path, hash);
  return 1;
}

static int load_picture(void) {
  struct bytes known = {0};
  size_t length = picture.expected * sizeof *picture.stream;
  int complete = read_packed(picture.path, &known) && known.length == length;
  if (complete) memcpy(picture.stream, known.data, length);
  clear(&known);
  for (unsigned index = 0; complete && index < picture.expected; index++) {
    char path[PATH_MAX + 64];
    packed_path(path, sizeof path, picture.stream[index].hash);
    complete = read_packed(path, &picture.output[index]) && picture.output[index].length;
  }
  if (!complete) {
    clear(&picture.output[0]);
    clear(&picture.output[1]);
  }
  return complete;
}

/* Sees the start of every stream. Returns whether its result is known. */
static int start_picture_stream(const unsigned char *data, size_t length) {
  struct picture_stream *current = picture_stream();
  if (!current) return 0;
  uint64_t hash[2];
  hash_bytes(data, length, 0, hash);
  if (picture.state == PIXELS) {
    picture.level = packing.level;
    if (picture.streams != 1 || !name_picture()) {
      forget_picture();
      return 0;
    }
    picture.state = load_picture() && current->first == length &&
                            !memcmp(current->first_hash, hash, sizeof hash)
                        ? KNOWN
                        : RECORDING;
  }
  if (picture.level != packing.level) {
    if (picture.state == KNOWN) {
      real_unlink(picture.path);
      die("latexd shim: an image is not written like before\n");
    }
    forget_picture();
    return 0;
  }
  if (picture.state == RECORDING) {
    current->first = length;
    memcpy(current->first_hash, hash, sizeof hash);
    return 0;
  }
  clear(&packing.output);
  packing.output = picture.output[picture.streams - 1];
  memset(&picture.output[picture.streams - 1], 0, sizeof picture.output[0]);
  packing.state = REPLAYING;
  return 1;
}

/* Called when all input of a stream is known. */
static void finish_picture_stream(const uint64_t hash[2]) {
  struct picture_stream *current = picture_stream();
  if (!current || picture.state != RECORDING) return;
  current->length = packing.input.length;
  memcpy(current->hash, hash, 2 * sizeof *hash);
  if (picture.streams < picture.expected) return;
  if (picture.stream[0].length >= LONG_STREAM)
    store_packed(picture.path, (unsigned char *)picture.stream,
                 picture.expected * sizeof *picture.stream);
  forget_picture();
}

/* Whether the engine is copying pixels that nobody will look at. */
static int skipping_pixels(const void *png) {
  return packing.state == REPLAYING && picture.streams == 1 && png == picture.png;
}

EXPORT void INTERPOSE(png_set_gamma)(void *png, double screen, double file) {
  resolve();
  picture_gamma[0] = screen;
  picture_gamma[1] = file;
  real_png_set_gamma(png, screen, file);
}

EXPORT void INTERPOSE(png_read_update_info)(void *png, void *info) {
  resolve();
  real_png_read_update_info(png, info);
  forget_picture();
  if (active && packed_directory[0]) {
    picture.png = png;
    picture.file = real_png_get_io_ptr(png);
    memcpy(picture.format.gamma, picture_gamma, sizeof picture_gamma);
    picture.format.color_type = real_png_get_color_type(png, info);
    picture.format.bit_depth = real_png_get_bit_depth(png, info);
    picture.format.row = real_png_get_rowbytes(png, info);
    /* A palette or the transparency follows in a second stream. */
    picture.expected = picture.format.color_type == 3 || picture.format.color_type & 4 ? 2 : 1;
    picture.streams = 0;
  }
  memset(picture_gamma, 0, sizeof picture_gamma);
}

/* An engine that copies the compressed pixels of the file does not come here. */
static void expect_pixels(void *png) {
  if (png == picture.png && picture.state == NO_PIXELS) {
    picture.state = PIXELS;
    picture.streams = 0;
  }
}

EXPORT void INTERPOSE(png_read_row)(void *png, unsigned char *row, unsigned char *display) {
  resolve();
  if (skipping_pixels(png)) return;
  expect_pixels(png);
  real_png_read_row(png, row, display);
}

EXPORT void INTERPOSE(png_read_image)(void *png, unsigned char **rows) {
  resolve();
  expect_pixels(png);
  real_png_read_image(png, rows);
}

EXPORT unsigned INTERPOSE(png_get_image_height)(const void *png, const void *info) {
  resolve();
  return skipping_pixels(png) ? 0 : real_png_get_image_height(png, info);
}

EXPORT void INTERPOSE(png_destroy_read_struct)(void **png, void **info, void **end) {
  resolve();
  if (png && *png == picture.png) forget_picture();
  real_png_destroy_read_struct(png, info, end);
}

/* Returns whether that was all output there is. */
static int hand_out(struct z_stream *stream) {
  size_t rest = packing.output.length - packing.delivered;
  size_t part = rest < stream->avail_out ? rest : stream->avail_out;
  memcpy(stream->next_out, packing.output.data + packing.delivered, part);
  packing.delivered += part;
  stream->next_out += part;
  stream->avail_out -= (unsigned)part;
  return part == rest;
}

/* Consumes any input and returns what the stream had in an earlier run. */
static int replay(struct z_stream *stream, int flush) {
  packing.passed += stream->avail_in;
  stream->next_in += stream->avail_in;
  stream->avail_in = 0;
  stream->total_in = packing.passed;
  if (flush != Z_FINISH) {
    /* The last byte tells the engine that there is more to come. */
    packing.output.length--;
    hand_out(stream);
    packing.output.length++;
    stream->total_out = packing.delivered;
    return Z_OK;
  }
  if (picture.streams == 2 && packing.passed != picture.stream[1].length) {
    real_unlink(picture.path);
    die("latexd shim: an image has another size than before\n");
  }
  int complete = hand_out(stream);
  stream->total_out = packing.delivered;
  if (!complete) return Z_OK;
  packing.state = UNTRACKED;
  clear(&packing.output);
  return Z_STREAM_END;
}

static int deliver(struct z_stream *stream) {
  int complete = hand_out(stream);
  stream->total_in = packing.input.length;
  stream->total_out = packing.delivered;
  if (!complete) return Z_OK;
  packing.state = UNTRACKED;
  clear(&packing.input);
  clear(&packing.output);
  return Z_STREAM_END;
}

EXPORT int INTERPOSE(deflateInit_)(struct z_stream *stream, int level, const char *version, int size) {
  resolve();
  int status = real_deflate_init(stream, level, version, size);
  if (status == Z_OK) track(stream, level);
  return status;
}

EXPORT int INTERPOSE(deflateReset)(struct z_stream *stream) {
  resolve();
  int status = real_deflate_reset(stream);
  if (stream == packing.stream) track(stream, packing.level);
  return status;
}

EXPORT int INTERPOSE(deflateEnd)(struct z_stream *stream) {
  resolve();
  if (stream == packing.stream) {
    track(NULL, 0);
    packing.state = UNTRACKED;
  }
  return real_deflate_end(stream);
}

EXPORT int INTERPOSE(deflate)(struct z_stream *stream, int flush) {
  resolve();
  if (stream != packing.stream || packing.state == UNTRACKED) return real_deflate(stream, flush);
  if (packing.state == DELIVERING) return deliver(stream);
  if (packing.state == REPLAYING ||
      (packing.state == PASSING && !packing.input.length && stream->avail_in &&
       start_picture_stream(stream->next_in, stream->avail_in)))
    return replay(stream, flush);
  if (flush != Z_NO_FLUSH && flush != Z_FINISH) {
    /* Nobody asks for this today. Collected input could not be flushed in time. */
    if (packing.state != PASSING) return -2;
    packing.state = UNTRACKED;
    return real_deflate(stream, flush);
  }
  if (packing.state == PASSING) {
    const unsigned char *input = stream->next_in, *output = stream->next_out;
    int status = real_deflate(stream, flush);
    append(&packing.input, input, (size_t)(stream->next_in - input));
    append(&packing.output, output, (size_t)(stream->next_out - output));
    packing.passed = packing.input.length;
    if (status == Z_STREAM_END && picture.state == RECORDING && picture_stream()) {
      char path[PATH_MAX + 64];
      uint64_t hash[2];
      hash_bytes(packing.input.data, packing.input.length, (uint64_t)packing.level, hash);
      packed_path(path, sizeof path, hash);
      store_packed(path, packing.output.data, packing.output.length);
      finish_picture_stream(hash);
    }
    if (status == Z_OK && flush == Z_NO_FLUSH && !stream->avail_in && packing.passed >= LONG_STREAM) {
      /* All output so far has to be here to compare it with an earlier result. */
      packing.delivered = packing.output.length;
      packing.state = COLLECTING;
    }
    return status;
  }
  if (packing.state == GIVING_UP) {
    if (!hand_out(stream)) return Z_OK;
    packing.state = UNTRACKED;
    clear(&packing.input);
    clear(&packing.output);
    return stream->avail_in || flush == Z_FINISH ? real_deflate(stream, flush) : Z_OK;
  }
  append(&packing.input, stream->next_in, stream->avail_in);
  stream->next_in += stream->avail_in;
  stream->avail_in = 0;
  if (flush == Z_NO_FLUSH) {
    if (packing.input.length < LONGEST_STREAM) return Z_OK;
    const unsigned char *next_in = stream->next_in;
    int status = compress_collected(stream, Z_NO_FLUSH);
    stream->next_in = next_in;
    stream->avail_in = 0;
    packing.state = GIVING_UP;
    forget_picture();
    return status == Z_BUF_ERROR ? Z_OK : status;
  }
  char path[PATH_MAX + 64];
  uint64_t hash[2];
  hash_bytes(packing.input.data, packing.input.length, (uint64_t)packing.level, hash);
  packed_path(path, sizeof path, hash);
  if (!load_packed(path)) {
    if (compress_collected(stream, Z_FINISH) != Z_STREAM_END) return -2;
    store_packed(path, packing.output.data, packing.output.length);
  }
  finish_picture_stream(hash);
  packing.state = DELIVERING;
  return deliver(stream);
}

/* The converter of XeTeX compresses each stream in one call. */
EXPORT int INTERPOSE(compress2)(unsigned char *out, unsigned long *out_length, const unsigned char *in,
                     unsigned long length, int level) {
  resolve();
  if (!packed_directory[0] || length < LONG_STREAM / 8)
    return real_compress2(out, out_length, in, length, level);
  char path[PATH_MAX + 64];
  struct stat st;
  uint64_t hash[2];
  /* The same input can give another result here than in pieces. */
  hash_bytes(in, length, (uint64_t)level + 100, hash);
  packed_path(path, sizeof path, hash);
  int fd = openat(AT_FDCWD, path, O_RDONLY | O_CLOEXEC);
  if (fd >= 0) {
    int complete = !fstat(fd, &st) && (uint64_t)st.st_size <= *out_length &&
                   read_exact(fd, out, (size_t)st.st_size) == 0;
    if (complete) futimens(fd, NULL);
    close(fd);
    if (complete) {
      *out_length = (unsigned long)st.st_size;
      return Z_OK;
    }
  }
  int status = real_compress2(out, out_length, in, length, level);
  if (status == Z_OK) store_packed(path, out, *out_length);
  return status;
}
