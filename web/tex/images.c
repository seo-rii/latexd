/* Lets the engine find what it made of images in earlier runs, in a folder of the system. */
#include <fcntl.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define EXPORT
/* The linker gives calls of `name` to `__wrap_name`, and the function to `__real_name`. */
#define INTERPOSE(name) __wrap_##name
#define LINKED_LIBRARIES
#define real_deflate __real_deflate
#define real_deflate_init __real_deflateInit_
#define real_deflate_reset __real_deflateReset
#define real_deflate_end __real_deflateEnd
#define real_compress2 __real_compress2
#define real_png_read_update_info __real_png_read_update_info
#define real_png_read_row __real_png_read_row
#define real_png_read_image __real_png_read_image
#define real_png_set_gamma __real_png_set_gamma
#define real_png_destroy_read_struct __real_png_destroy_read_struct
#define real_png_get_image_height __real_png_get_image_height
#define real_png_get_rowbytes png_get_rowbytes
#define real_png_get_color_type png_get_color_type
#define real_png_get_bit_depth png_get_bit_depth
#define real_png_get_io_ptr png_get_io_ptr
#define real_rename rename
#define real_unlink unlink
#define resolve() ((void)0)
/* The system sees which files are used. */
#define futimens(file, times) ((void)0)

static const int active = 1;

static void die(const char *message) {
  fputs(message, stderr);
  exit(97);
}

static void *checked(void *pointer) {
  if (!pointer) die("no memory left for an image\n");
  return pointer;
}

static int read_exact(int file, void *bytes, size_t length) {
  char *next = bytes;
  while (length) {
    ssize_t got = read(file, next, length);
    if (got <= 0) return -1;
    next += got;
    length -= (size_t)got;
  }
  return 0;
}

static int write_all(int file, const void *bytes, size_t length) {
  const char *next = bytes;
  while (length) {
    ssize_t written = write(file, next, length);
    if (written <= 0) return -1;
    next += written;
    length -= (size_t)written;
  }
  return 0;
}

/* The contents of a file that the engine reads, with room for `spare` bytes. */
static unsigned char *picture_data(FILE *file, size_t *length, size_t spare) {
  struct stat found;
  long position = ftell(file);
  if (position < 0 || fstat(fileno(file), &found) || fseek(file, 0, SEEK_SET)) return NULL;
  *length = (size_t)found.st_size;
  unsigned char *data = checked(malloc(*length + spare));
  size_t got = fread(data, 1, *length, file);
  if (fseek(file, position, SEEK_SET) || got != *length) {
    free(data);
    return NULL;
  }
  return data;
}

#include "images.h"

__attribute__((constructor)) static void find_images(void) {
  const char *directory = getenv("LATEXD_SESSION_PACKED");
  if (directory && strlen(directory) < sizeof packed_directory) strcpy(packed_directory, directory);
}
