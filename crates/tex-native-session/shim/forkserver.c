/*
 * latexd native-engine checkpoint shim.
 *
 * Loaded with LD_PRELOAD into an unmodified, dynamically linked TeX engine.
 * It keeps every piece of engine I/O state inside the process image, so that a
 * plain fork() is a complete checkpoint:
 *
 *  - Reads never share a file offset. Project inputs are loaded into the heap
 *    and handed to stdio one line at a time, so the number of delivered bytes is
 *    exactly what the engine has consumed. Other files use pread() with a
 *    private offset.
 *  - Writes go to an in-memory overlay. Later opens, stats and access checks of
 *    the same path see the overlay. Files reach the disk when the engine exits,
 *    or before it launches a subprocess.
 *  - Every read, successful probe and failed probe is logged. The supervisor
 *    compares that log with the next revision to decide whether a checkpoint is
 *    still valid.
 *
 *  - Large streams that the engine compresses, which are images, are looked up in
 *    a directory of earlier results before zlib does the work again.
 *
 * A checkpoint is a forked child blocked on its own socket. To resume, the
 * supervisor asks it to fork again; the grandchild reloads the unread tail of
 * its open inputs and continues. Checkpoints can be resumed any number of times.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define EXPORT __attribute__((visibility("default")))
#define CHUNK_SIZE ((size_t)256 * 1024)

/* ---- real entry points -------------------------------------------------- */

static FILE *(*real_fopen)(const char *, const char *);
static FILE *(*real_freopen)(const char *, const char *, FILE *);
static int (*real_access)(const char *, int);
static int (*real_remove)(const char *);
static int (*real_unlink)(const char *);
static int (*real_rename)(const char *, const char *);
static int (*real_system)(const char *);
static FILE *(*real_popen)(const char *, const char *);
static int (*real_pclose)(FILE *);
static int (*real_gettimeofday)(struct timeval *, void *);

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
static int (*real_deflate)(struct z_stream *, int);
static int (*real_deflate_init)(struct z_stream *, int, const char *, int);
static int (*real_deflate_reset)(struct z_stream *);
static int (*real_deflate_end)(struct z_stream *);
static int (*real_compress2)(unsigned char *, unsigned long *, const unsigned char *,
                             unsigned long, int);

static void resolve(void) {
  if (real_fopen) return;
  real_access = dlsym(RTLD_NEXT, "access");
  real_remove = dlsym(RTLD_NEXT, "remove");
  real_unlink = dlsym(RTLD_NEXT, "unlink");
  real_rename = dlsym(RTLD_NEXT, "rename");
  real_system = dlsym(RTLD_NEXT, "system");
  real_popen = dlsym(RTLD_NEXT, "popen");
  real_pclose = dlsym(RTLD_NEXT, "pclose");
  real_gettimeofday = dlsym(RTLD_NEXT, "gettimeofday");
  real_deflate = dlsym(RTLD_NEXT, "deflate");
  real_deflate_init = dlsym(RTLD_NEXT, "deflateInit_");
  real_deflate_reset = dlsym(RTLD_NEXT, "deflateReset");
  real_deflate_end = dlsym(RTLD_NEXT, "deflateEnd");
  real_compress2 = dlsym(RTLD_NEXT, "compress2");
  real_freopen = dlsym(RTLD_NEXT, "freopen");
  real_fopen = dlsym(RTLD_NEXT, "fopen");
}

static int real_stat(const char *path, struct stat *st) {
  return fstatat(AT_FDCWD, path, st, 0);
}

/* ---- state -------------------------------------------------------------- */

enum { READ_PARTIAL = 'P', READ_WHOLE = 'A', PROBE_ABSENT = 'N', PROBE_PRESENT = 'E', READ_SYSTEM = 'S' };

struct log_entry {
  char *path;
  char kind;
  uint64_t consumed; /* READ_PARTIAL: delivered prefix. READ_SYSTEM: size. */
  uint64_t stamp;    /* READ_SYSTEM: mtime in nanoseconds. */
};

struct overlay {
  char *path;
  int exists; /* 0 is a tombstone. */
  size_t size;
  size_t chunk_count, chunk_capacity;
  unsigned char **chunks;
};

struct stream {
  struct stream *next;
  char *path;
  int writable;
  /* text input */
  int text;
  unsigned char *data;
  size_t length;
  size_t entry; /* index into the read log, or SIZE_MAX */
  /* binary input */
  int fd;
  /* overlay backed */
  struct overlay *file;
  uint64_t offset;
  /* SyncTeX output, which has one closing line for each finished page */
  FILE *sheets;
  char last;
};

static int active;
static int in_shim;
static int run_fd = -1;
static uint64_t run_id;
static char socket_path[sizeof(((struct sockaddr_un *)0)->sun_path)];
static char root[PATH_MAX], working_directory[PATH_MAX];
static size_t root_length;
static uint64_t subprocesses;
static int unsafe_streams;
static int started_reading;
static uint64_t snapshot_sequence;
static double cpu_base, last_checkpoint;
static double interval_seconds = 0.03, interval_ratio = 0.04;
static struct timeval fixed_time, real_start;
static char *mark_path;
static uint64_t mark_offset;
static uint64_t finished_pages;

/* A draft run ends the document where it was resumed. It leaves the project
 * alone and only stores the job's PDF, at a path chosen by the supervisor. */
static char *draft_target, *draft_source;

static struct log_entry *log_entries;
static size_t log_count, log_capacity;
static size_t *log_index;
static size_t log_index_size;

static struct overlay **overlays;
static size_t overlay_count, overlay_capacity;
static struct stream *streams;

static void die(const char *message) {
  ssize_t ignored = write(2, message, strlen(message));
  (void)ignored;
  _exit(97);
}

static void *checked(void *pointer) {
  if (!pointer) die("latexd shim: out of memory\n");
  return pointer;
}

static double cpu_now(void) {
  struct timespec now;
  clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &now);
  return cpu_base + (double)now.tv_sec + (double)now.tv_nsec / 1e9;
}

/* ---- paths -------------------------------------------------------------- */

/* Canonical spelling relative to the project root, or an absolute path. The
 * engine never changes directory, and the private project mirror has no links.
 * The project root is not necessarily the engine's working directory. */
static char *normalize(const char *path) {
  char joined[PATH_MAX * 2];
  if (path[0] == '/')
    snprintf(joined, sizeof joined, "%s", path);
  else
    snprintf(joined, sizeof joined, "%s/%s", working_directory, path);
  size_t length = strlen(joined);
  char *out = checked(malloc(length + 2));
  size_t used = 0;
  const char *cursor = joined;
  while (*cursor) {
    while (*cursor == '/') cursor++;
    const char *end = strchrnul(cursor, '/');
    size_t part = (size_t)(end - cursor);
    if (part == 0) break;
    if (part == 1 && cursor[0] == '.') {
    } else if (part == 2 && cursor[0] == '.' && cursor[1] == '.') {
      while (used && out[--used] != '/') {
      }
    } else {
      out[used++] = '/';
      memcpy(out + used, cursor, part);
      used += part;
    }
    cursor = end;
  }
  if (!used) out[used++] = '/';
  out[used] = 0;
  if (root_length && !strncmp(out, root, root_length) && out[root_length] == '/')
    memmove(out, out + root_length + 1, used - root_length);
  return out;
}

static const char *disk_path(const char *normalized) {
  static char joined[PATH_MAX * 2];
  if (normalized[0] == '/') return normalized;
  snprintf(joined, sizeof joined, "%s/%s", root, normalized);
  return joined;
}

static int is_project(const char *normalized) { return normalized[0] != '/'; }

static int has_extension(const char *path, const char *const *list) {
  const char *slash = strrchr(path, '/');
  const char *dot = strrchr(slash ? slash : path, '.');
  if (!dot) return 0;
  for (; *list; list++)
    if (!strcasecmp(dot + 1, *list)) return 1;
  return 0;
}

static int is_binary(const char *path) {
  static const char *const list[] = {"png", "jpg",  "jpeg", "pdf", "eps",  "ps",   "mps", "jp2", "jbig2",
                                     "jb2", "pfb",  "pfa",  "ttf", "otf",  "ttc",  "tfm", "vf",  "ofm",
                                     "ovf", "enc",  "map",  "pk",  "gf",   "tif",  "tiff", "bmp", "svg",
                                     "gz",  "xbb",  "bb",   "luc", "icc",  "csv",  "dat", NULL};
  return has_extension(path, list);
}

static int is_format(const char *path) {
  static const char *const list[] = {"fmt", "base", "mem", NULL};
  return has_extension(path, list);
}

/* ---- read log ----------------------------------------------------------- */

static uint64_t hash_path(const char *path) {
  uint64_t hash = 1469598103934665603ULL;
  for (; *path; path++) hash = (hash ^ (unsigned char)*path) * 1099511628211ULL;
  return hash;
}

static size_t log_find(const char *path) {
  if (!log_index_size) return SIZE_MAX;
  for (size_t slot = hash_path(path) & (log_index_size - 1);; slot = (slot + 1) & (log_index_size - 1)) {
    size_t entry = log_index[slot];
    if (!entry) return SIZE_MAX;
    if (!strcmp(log_entries[entry - 1].path, path)) return entry - 1;
  }
}

static void log_place(size_t entry) {
  size_t slot = hash_path(log_entries[entry].path) & (log_index_size - 1);
  while (log_index[slot]) slot = (slot + 1) & (log_index_size - 1);
  log_index[slot] = entry + 1;
}

static size_t log_add(const char *path, char kind) {
  if (log_count == log_capacity) {
    log_capacity = log_capacity ? log_capacity * 2 : 256;
    log_entries = checked(realloc(log_entries, log_capacity * sizeof *log_entries));
    free(log_index);
    log_index_size = log_capacity * 4;
    log_index = checked(calloc(log_index_size, sizeof *log_index));
    for (size_t index = 0; index < log_count; index++) log_place(index);
  }
  log_entries[log_count] = (struct log_entry){checked(strdup(path)), kind, 0, 0};
  log_place(log_count);
  return log_count++;
}

/* Strengthen an earlier observation; never weaken it. */
static size_t log_observe(const char *path, char kind) {
  size_t entry = log_find(path);
  if (entry == SIZE_MAX) return log_add(path, kind);
  char previous = log_entries[entry].kind;
  if (previous == PROBE_PRESENT || (previous == READ_PARTIAL && kind == READ_WHOLE)) log_entries[entry].kind = kind;
  return entry;
}

/* ---- overlay ------------------------------------------------------------ */

static struct overlay *overlay_find(const char *path) {
  for (size_t index = 0; index < overlay_count; index++)
    if (!strcmp(overlays[index]->path, path)) return overlays[index];
  return NULL;
}

static struct overlay *overlay_touch(const char *path) {
  struct overlay *file = overlay_find(path);
  if (file) return file;
  if (overlay_count == overlay_capacity) {
    overlay_capacity = overlay_capacity ? overlay_capacity * 2 : 32;
    overlays = checked(realloc(overlays, overlay_capacity * sizeof *overlays));
  }
  file = checked(calloc(1, sizeof *file));
  file->path = checked(strdup(path));
  overlays[overlay_count++] = file;
  return file;
}

static void overlay_truncate(struct overlay *file) {
  for (size_t index = 0; index < file->chunk_count; index++) free(file->chunks[index]);
  file->chunk_count = 0;
  file->size = 0;
  file->exists = 1;
}

static void overlay_write(struct overlay *file, uint64_t offset, const char *bytes, size_t length) {
  while (length) {
    size_t chunk = (size_t)(offset / CHUNK_SIZE), start = (size_t)(offset % CHUNK_SIZE);
    size_t part = CHUNK_SIZE - start < length ? CHUNK_SIZE - start : length;
    while (chunk >= file->chunk_count) {
      if (file->chunk_count == file->chunk_capacity) {
        file->chunk_capacity = file->chunk_capacity ? file->chunk_capacity * 2 : 8;
        file->chunks = checked(realloc(file->chunks, file->chunk_capacity * sizeof *file->chunks));
      }
      file->chunks[file->chunk_count++] = checked(calloc(1, CHUNK_SIZE));
    }
    memcpy(file->chunks[chunk] + start, bytes, part);
    offset += part;
    bytes += part;
    length -= part;
    if (offset > file->size) file->size = (size_t)offset;
  }
}

static size_t overlay_read(struct overlay *file, uint64_t offset, char *bytes, size_t length) {
  size_t total = 0;
  while (length && offset < file->size) {
    size_t start = (size_t)(offset % CHUNK_SIZE), part = CHUNK_SIZE - start;
    if (part > length) part = length;
    if (part > file->size - offset) part = (size_t)(file->size - offset);
    memcpy(bytes + total, file->chunks[offset / CHUNK_SIZE] + start, part);
    total += part;
    offset += part;
    length -= part;
  }
  return total;
}

static int write_all(int fd, const void *bytes, size_t length) {
  const char *cursor = bytes;
  while (length) {
    ssize_t written = write(fd, cursor, length);
    if (written < 0) {
      if (errno == EINTR) continue;
      return -1;
    }
    cursor += written;
    length -= (size_t)written;
  }
  return 0;
}

/* Replace by rename: checkpoints may still hold descriptors of the old inode. */
static int overlay_store(struct overlay *file, const char *target) {
  char temporary[PATH_MAX * 2 + 32];
  if (!file->exists) return real_unlink(target) && errno != ENOENT ? -1 : 0;
  snprintf(temporary, sizeof temporary, "%s.latexd-%ld", target, (long)getpid());
  int fd = open(temporary, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0666);
  if (fd < 0) return -1;
  int failed = 0;
  size_t left = file->size;
  for (size_t index = 0; left && !failed; index++) {
    size_t part = left < CHUNK_SIZE ? left : CHUNK_SIZE;
    failed = write_all(fd, file->chunks[index], part);
    left -= part;
  }
  if (close(fd) || failed || real_rename(temporary, target)) {
    real_unlink(temporary);
    return -1;
  }
  return 0;
}

static int store_outputs(void) {
  int failed = 0;
  fflush(NULL);
  if (draft_target) {
    struct overlay *file = overlay_find(draft_source);
    return file && file->exists ? overlay_store(file, draft_target) : -1;
  }
  for (size_t index = 0; index < overlay_count; index++)
    failed |= overlay_store(overlays[index], disk_path(overlays[index]->path));
  return failed;
}

/* ---- wire protocol ------------------------------------------------------ */

struct message {
  char *bytes;
  size_t length, capacity;
};

static void put(struct message *message, const void *bytes, size_t length) {
  if (message->length + length > message->capacity) {
    message->capacity = (message->length + length) * 2 + 256;
    message->bytes = checked(realloc(message->bytes, message->capacity));
  }
  memcpy(message->bytes + message->length, bytes, length);
  message->length += length;
}

/* Fields are NUL terminated; paths cannot contain NUL. */
static void put_field(struct message *message, const char *format, ...) {
  char field[PATH_MAX + 64];
  va_list arguments;
  va_start(arguments, format);
  int length = vsnprintf(field, sizeof field, format, arguments);
  va_end(arguments);
  if (length < 0 || (size_t)length >= sizeof field) die("latexd shim: oversized field\n");
  put(message, field, (size_t)length + 1);
}

static void begin(struct message *message) {
  uint32_t placeholder = 0;
  memset(message, 0, sizeof *message);
  put(message, &placeholder, sizeof placeholder);
}

static int finish(struct message *message, int fd) {
  uint32_t length = (uint32_t)(message->length - sizeof length);
  memcpy(message->bytes, &length, sizeof length);
  const char *cursor = message->bytes;
  size_t left = message->length;
  int failed = 0;
  while (left) {
    ssize_t sent = send(fd, cursor, left, MSG_NOSIGNAL);
    if (sent < 0) {
      if (errno == EINTR) continue;
      failed = -1;
      break;
    }
    cursor += sent;
    left -= (size_t)sent;
  }
  free(message->bytes);
  return failed;
}

static void put_log(struct message *message) {
  put_field(message, "%zu", log_count);
  for (size_t index = 0; index < log_count; index++) {
    struct log_entry *entry = &log_entries[index];
    put_field(message, "%c%llu:%llu:%s", entry->kind, (unsigned long long)entry->consumed,
              (unsigned long long)entry->stamp, entry->path);
  }
}

static int connect_supervisor(void) {
  struct sockaddr_un address = {.sun_family = AF_UNIX};
  memcpy(address.sun_path, socket_path, sizeof address.sun_path);
  int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
  if (fd < 0) return -1;
  while (connect(fd, (struct sockaddr *)&address, sizeof address)) {
    if (errno == EINTR) continue;
    close(fd);
    return -1;
  }
  return fd;
}

/* A document can loop forever without reading input. Poll the supervisor from a
 * CPU timer so such a run never outlives it. Timers do not survive fork(). */
static void on_cpu_tick(int signal_number) {
  int saved = errno;
  struct pollfd peer = {.fd = run_fd, .events = 0};
  (void)signal_number;
  if (poll(&peer, 1, 0) > 0 && (peer.revents & (POLLHUP | POLLERR | POLLNVAL))) _exit(99);
  errno = saved;
}

static void watch_supervisor(void) {
  struct sigaction action = {.sa_handler = on_cpu_tick, .sa_flags = SA_RESTART};
  struct itimerval every = {{1, 0}, {1, 0}};
  sigaction(SIGVTALRM, &action, NULL);
  setitimer(ITIMER_VIRTUAL, &every, NULL);
}

static void announce_run(void) {
  struct message hello;
  run_fd = connect_supervisor();
  if (run_fd < 0) _exit(98);
  watch_supervisor();
  begin(&hello);
  put_field(&hello, "R");
  put_field(&hello, "%llu", (unsigned long long)run_id);
  put_field(&hello, "%ld", (long)getpid());
  if (finish(&hello, run_fd)) _exit(98);
}

/* ---- checkpoints -------------------------------------------------------- */

static unsigned char *load_file(const char *path, size_t *length) {
  int fd = open(disk_path(path), O_RDONLY | O_CLOEXEC);
  struct stat st;
  if (fd < 0) return NULL;
  if (fstat(fd, &st) || !S_ISREG(st.st_mode)) {
    close(fd);
    errno = EINVAL;
    return NULL;
  }
  size_t capacity = (size_t)st.st_size + 1, used = 0;
  unsigned char *data = checked(malloc(capacity));
  for (;;) {
    ssize_t got = pread(fd, data + used, capacity - used, (off_t)used);
    if (got < 0 && errno == EINTR) continue;
    if (got <= 0) break;
    used += (size_t)got;
    if (used == capacity) data = checked(realloc(data, capacity *= 2));
  }
  close(fd);
  *length = used;
  return data;
}

static int read_exact(int fd, void *bytes, size_t length) {
  char *cursor = bytes;
  while (length) {
    ssize_t got = read(fd, cursor, length);
    if (got < 0 && errno == EINTR) continue;
    if (got <= 0) return -1;
    cursor += got;
    length -= (size_t)got;
  }
  return 0;
}

/* Lets every open input continue with `text` and then end. */
static void replace_rest(struct stream *stream, const char *text) {
  size_t length = strlen(text);
  stream->data = checked(realloc(stream->data, stream->offset + length + 1));
  memcpy(stream->data + stream->offset, text, length);
  stream->length = stream->offset + length;
}

/* Runs in the frozen child. Returns only in a process that resumes execution. */
static void serve_checkpoint(int fd) {
  struct sigaction ignore = {.sa_handler = SIG_IGN}, previous;
  sigaction(SIGCHLD, &ignore, &previous);
  for (;;) {
    uint32_t length;
    if (read_exact(fd, &length, sizeof length) || length > 1 << 20) _exit(0);
    char *command = checked(malloc((size_t)length + 1));
    if (read_exact(fd, command, length)) _exit(0);
    command[length] = 0;
    pid_t child = fork();
    if (child) {
      /* On failure the supervisor sees no matching run and falls back. */
      char status = child > 0 ? '+' : '-';
      free(command);
      if (send(fd, &status, 1, MSG_NOSIGNAL) != 1) _exit(0);
      continue;
    }
    sigaction(SIGCHLD, &previous, NULL);
    close(fd);
    char *offset = command + strlen(command) + 1;
    char *path = offset + strlen(offset) + 1;
    char *target = path + strlen(path) + 1;
    char *source = target + strlen(target) + 1;
    char *ending = source + strlen(source) + 1;
    run_id = strtoull(command, NULL, 10);
    if (*target) {
      draft_target = checked(strdup(target));
      draft_source = checked(strdup(source));
      ending = checked(strdup(ending));
    }
    free(mark_path);
    mark_offset = strtoull(offset, NULL, 10);
    mark_path = *path ? checked(strdup(path)) : NULL;
    free(command);
    for (struct stream *stream = streams; stream; stream = stream->next) {
      if (!stream->text || stream->writable) continue;
      if (draft_target) {
        replace_rest(stream, ending);
        continue;
      }
      free(stream->data);
      stream->data = load_file(stream->path, &stream->length);
      if (!stream->data || stream->length < stream->offset) die("latexd shim: resumed input disappeared\n");
    }
    announce_run();
    return;
  }
}

static void checkpoint(double now) {
  if (draft_target) return;
  pid_t child = fork();
  if (child) {
    if (child > 0) snapshot_sequence++;
    /* Include the fork itself so expensive images are taken less often. */
    last_checkpoint = cpu_now();
    return;
  }
  close(run_fd);
  cpu_base = last_checkpoint = now;
  int fd = connect_supervisor();
  if (fd < 0) _exit(0);
  for (struct stream *stream = streams; stream; stream = stream->next)
    if (stream->sheets) fflush(stream->sheets);
  struct message snapshot;
  begin(&snapshot);
  put_field(&snapshot, "C");
  put_field(&snapshot, "%llu", (unsigned long long)run_id);
  put_field(&snapshot, "%llu", (unsigned long long)snapshot_sequence++);
  put_field(&snapshot, "%llu", (unsigned long long)(now * 1e6));
  put_field(&snapshot, "%ld", (long)getpid());
  put_field(&snapshot, "%llu", (unsigned long long)finished_pages);
  put_log(&snapshot);
  if (finish(&snapshot, fd)) _exit(0);
  serve_checkpoint(fd);
}

static void maybe_checkpoint(struct stream *stream, size_t line) {
  if (unsafe_streams) return;
  double now = cpu_now(), elapsed = now - last_checkpoint;
  int marked = stream && mark_path && stream->offset + line > mark_offset && !strcmp(stream->path, mark_path);
  if (marked) {
    free(mark_path);
    mark_path = NULL;
    if (elapsed < 0.002) return;
  } else if (elapsed < interval_seconds || elapsed < now * interval_ratio) {
    return;
  }
  checkpoint(now);
}

/* ---- stdio cookies ------------------------------------------------------ */

static size_t next_line(struct stream *stream) {
  const unsigned char *start = stream->data + stream->offset;
  size_t left = stream->length - (size_t)stream->offset;
  const unsigned char *end = left ? memchr(start, '\n', left) : NULL;
  return end ? (size_t)(end - start) + 1 : left;
}

static ssize_t text_read(void *cookie, char *buffer, size_t size) {
  struct stream *stream = cookie;
  int saved = errno;
  size_t line = next_line(stream);
  if (is_project(stream->path)) {
    started_reading = 1;
    maybe_checkpoint(stream, line);
    line = next_line(stream); /* A resumed run has a new tail. */
  }
  if (line > size) line = size;
  memcpy(buffer, stream->data + stream->offset, line);
  stream->offset += line;
  if (stream->entry != SIZE_MAX) {
    struct log_entry *entry = &log_entries[stream->entry];
    if (line == 0 && size)
      entry->kind = READ_WHOLE; /* The engine now knows where the file ends. */
    else if (stream->offset > entry->consumed)
      entry->consumed = stream->offset;
  }
  errno = saved;
  return (ssize_t)line;
}

static ssize_t binary_read(void *cookie, char *buffer, size_t size) {
  struct stream *stream = cookie;
  ssize_t got;
  do {
    got = pread(stream->fd, buffer, size, (off_t)stream->offset);
  } while (got < 0 && errno == EINTR);
  if (got > 0) stream->offset += (uint64_t)got;
  return got;
}

static ssize_t overlay_stream_read(void *cookie, char *buffer, size_t size) {
  struct stream *stream = cookie;
  size_t got = overlay_read(stream->file, stream->offset, buffer, size);
  stream->offset += got;
  return (ssize_t)got;
}

static ssize_t overlay_stream_write(void *cookie, const char *buffer, size_t size) {
  struct stream *stream = cookie;
  if (stream->sheets && size) {
    for (const char *at = buffer; (at = memchr(at, '}', size - (size_t)(at - buffer))); at++) {
      finished_pages += (at == buffer ? stream->last : at[-1]) == '\n';
      if (at == buffer + size - 1) break;
    }
    stream->last = buffer[size - 1];
  }
  overlay_write(stream->file, stream->offset, buffer, size);
  stream->offset += size;
  return (ssize_t)size;
}

static int stream_seek(void *cookie, off64_t *offset, int whence) {
  struct stream *stream = cookie;
  int64_t base = 0;
  if (whence == SEEK_CUR) base = (int64_t)stream->offset;
  if (whence == SEEK_END) {
    struct stat st;
    if (stream->text)
      base = (int64_t)stream->length;
    else if (stream->file)
      base = (int64_t)stream->file->size;
    else if (fstat(stream->fd, &st))
      return -1;
    else
      base = st.st_size;
    /* The engine can now observe the length, so a prefix is not enough. */
    if (stream->entry != SIZE_MAX) log_entries[stream->entry].kind = READ_WHOLE;
  }
  if (base + *offset < 0) {
    errno = EINVAL;
    return -1;
  }
  *offset += base;
  if (stream->text && (uint64_t)*offset > stream->length) *offset = (off64_t)stream->length;
  stream->offset = (uint64_t)*offset;
  return 0;
}

static int stream_close(void *cookie) {
  struct stream *stream = cookie;
  for (struct stream **link = &streams; *link; link = &(*link)->next)
    if (*link == stream) {
      *link = stream->next;
      break;
    }
  if (stream->fd >= 0) close(stream->fd);
  free(stream->data);
  free(stream->path);
  free(stream);
  return 0;
}

static FILE *open_stream(struct stream *stream, const char *mode, cookie_read_function_t *reader,
                         cookie_write_function_t *writer) {
  cookie_io_functions_t functions = {reader, writer, stream_seek, stream_close};
  FILE *file = fopencookie(stream, mode, functions);
  if (!file) {
    int saved = errno;
    stream->next = streams;
    streams = stream;
    stream_close(stream);
    errno = saved;
    return NULL;
  }
  /* Nothing outside the image may observe a short read as end of file. */
  setvbuf(file, NULL, _IOFBF, stream->text ? 16384 : 65536);
  stream->next = streams;
  streams = stream;
  return file;
}

static struct stream *new_stream(const char *path) {
  struct stream *stream = checked(calloc(1, sizeof *stream));
  stream->path = checked(strdup(path));
  stream->fd = -1;
  stream->entry = SIZE_MAX;
  return stream;
}

static void observe_system(const char *path) {
  struct stat st;
  if (log_find(path) != SIZE_MAX || real_stat(path, &st)) return;
  size_t entry = log_add(path, READ_SYSTEM);
  log_entries[entry].consumed = (uint64_t)st.st_size;
  log_entries[entry].stamp = (uint64_t)st.st_mtim.tv_sec * 1000000000ULL + (uint64_t)st.st_mtim.tv_nsec;
}

static FILE *shim_fopen(const char *name, const char *mode) {
  if (!strncmp(name, "/dev/", 5) || !strncmp(name, "/proc/", 6) || is_format(name)) {
    if (is_format(name)) observe_system(name);
    return real_fopen(name, mode);
  }
  char *path = normalize(name);
  int update = strchr(mode, '+') != NULL, append = mode[0] == 'a', reading = mode[0] == 'r';
  struct overlay *file = overlay_find(path);
  FILE *result = NULL;

  if (reading && !update) {
    if (file) {
      if (!file->exists) {
        errno = ENOENT;
      } else {
        struct stream *stream = new_stream(path);
        stream->file = file;
        result = open_stream(stream, mode, overlay_stream_read, NULL);
      }
    } else if (!is_project(path) || is_binary(path)) {
      int fd = open(name, O_RDONLY | O_CLOEXEC);
      if (fd >= 0) {
        if (is_project(path))
          log_observe(path, READ_WHOLE);
        else
          observe_system(path);
        struct stream *stream = new_stream(path);
        stream->fd = fd;
        result = open_stream(stream, mode, binary_read, NULL);
      } else if (is_project(path) && errno == ENOENT) {
        log_observe(path, PROBE_ABSENT);
      }
    } else {
      struct stat st;
      /* Auxiliary inputs are where a rerun first diverges. */
      if (started_reading && !real_stat(disk_path(path), &st)) {
        static const char *const list[] = {"aux", "bbl", "toc", NULL};
        if (has_extension(path, list) && !unsafe_streams && cpu_now() - last_checkpoint > 0.002)
          checkpoint(cpu_now());
        else
          maybe_checkpoint(NULL, 0);
      }
      size_t length = 0;
      unsigned char *data = load_file(path, &length);
      if (data) {
        struct stream *stream = new_stream(path);
        stream->text = 1;
        stream->data = data;
        stream->length = length;
        stream->entry = log_observe(path, READ_PARTIAL);
        result = open_stream(stream, mode, text_read, NULL);
      } else if (errno == ENOENT) {
        log_observe(path, PROBE_ABSENT);
      }
    }
  } else {
    /* Fail like the filesystem would when the target directory is missing. */
    if (!file || !file->exists) {
      char *directory = checked(strdup(path));
      char *slash = strrchr(directory, '/');
      if (slash && slash != directory) {
        struct stat st;
        *slash = 0;
        if (real_stat(disk_path(directory), &st) || !S_ISDIR(st.st_mode)) {
          free(directory);
          free(path);
          errno = ENOENT;
          return NULL;
        }
      }
      free(directory);
    }
    if (!file || !file->exists) {
      size_t length = 0;
      unsigned char *data = (append || reading) && !file ? load_file(path, &length) : NULL;
      if (data && is_project(path)) log_observe(path, READ_WHOLE);
      if (!data && reading) {
        free(path);
        errno = ENOENT;
        return NULL;
      }
      file = overlay_touch(path);
      overlay_truncate(file);
      if (data) overlay_write(file, 0, (char *)data, length);
      free(data);
    } else if (!append && !reading) {
      overlay_truncate(file);
    }
    struct stream *stream = new_stream(path);
    stream->file = file;
    stream->writable = 1;
    if (append) stream->offset = file->size;
    result = open_stream(stream, mode, update ? overlay_stream_read : NULL, overlay_stream_write);
    if (result && strstr(path, ".synctex")) stream->sheets = result;
  }
  int saved = errno;
  free(path);
  errno = saved;
  return result;
}

EXPORT FILE *fopen(const char *name, const char *mode) {
  resolve();
  if (!active || in_shim) return real_fopen(name, mode);
  in_shim = 1;
  FILE *file = shim_fopen(name, mode);
  int saved = errno;
  in_shim = 0;
  errno = saved;
  return file;
}
EXPORT FILE *fopen64(const char *name, const char *mode) { return fopen(name, mode); }

/* glibc cannot reopen a custom stream. Lua does so to read bytecode. */
EXPORT FILE *freopen(const char *name, const char *mode, FILE *stream) {
  resolve();
  if (!active || in_shim || !name || stream == stdin || stream == stdout || stream == stderr)
    return real_freopen(name, mode, stream);
  fclose(stream);
  return fopen(name, mode);
}
EXPORT FILE *freopen64(const char *name, const char *mode, FILE *stream) {
  return freopen(name, mode, stream);
}

/* ---- metadata probes ---------------------------------------------------- */

/* 1: overlay answers present, 0: overlay answers absent, -1: ask the disk. */
static int probe_overlay(const char *path, struct overlay **found) {
  struct overlay *file = overlay_find(path);
  if (!file) return -1;
  if (found) *found = file;
  return file->exists;
}

EXPORT int access(const char *name, int mode) {
  resolve();
  if (!active) return real_access(name, mode);
  char *path = normalize(name);
  int answer = probe_overlay(path, NULL), result, saved = errno;
  if (answer >= 0) {
    result = answer ? 0 : -1;
    if (result) saved = ENOENT;
  } else {
    result = real_access(name, mode);
    if (result) saved = errno;
    if (is_project(path)) log_observe(path, result && saved == ENOENT ? PROBE_ABSENT : PROBE_PRESENT);
  }
  free(path);
  errno = saved;
  return result;
}

static int shim_stat(const char *name, struct stat *st) {
  if (!active) return real_stat(name, st);
  char *path = normalize(name);
  struct overlay *file = NULL;
  int answer = probe_overlay(path, &file), result = 0, saved = errno;
  if (answer == 1) {
    memset(st, 0, sizeof *st);
    st->st_mode = S_IFREG | 0644;
    st->st_nlink = 1;
    st->st_size = (off_t)file->size;
    st->st_blksize = 4096;
    st->st_mtime = st->st_ctime = st->st_atime = fixed_time.tv_sec;
  } else if (answer == 0) {
    result = -1;
    saved = ENOENT;
  } else {
    result = real_stat(name, st);
    if (result) saved = errno;
    if (is_project(path)) log_observe(path, result && saved == ENOENT ? PROBE_ABSENT : PROBE_PRESENT);
  }
  free(path);
  errno = saved;
  return result;
}

EXPORT int stat(const char *name, struct stat *st) { return shim_stat(name, st); }
EXPORT int stat64(const char *name, struct stat64 *st) { return shim_stat(name, (struct stat *)st); }
EXPORT int __xstat(int version, const char *name, struct stat *st) {
  (void)version;
  return shim_stat(name, st);
}
EXPORT int __xstat64(int version, const char *name, struct stat64 *st) {
  (void)version;
  return shim_stat(name, (struct stat *)st);
}

static int remove_path(const char *name, int (*real)(const char *)) {
  if (!active) return real(name);
  char *path = normalize(name);
  struct overlay *file = overlay_find(path);
  struct stat st;
  int present = file ? file->exists : !real_stat(disk_path(path), &st);
  if (present && !file && S_ISDIR(st.st_mode)) {
    free(path);
    return real(name);
  }
  if (present) {
    file = overlay_touch(path);
    overlay_truncate(file);
    file->exists = 0;
  }
  free(path);
  if (!present) errno = ENOENT;
  return present ? 0 : -1;
}

EXPORT int remove(const char *name) {
  resolve();
  return remove_path(name, real_remove);
}
EXPORT int unlink(const char *name) {
  resolve();
  return remove_path(name, real_unlink);
}

EXPORT int rename(const char *from, const char *to) {
  resolve();
  if (!active) return real_rename(from, to);
  char *source = normalize(from), *target = normalize(to);
  struct overlay *old = overlay_find(source);
  size_t length = 0;
  unsigned char *data = old ? NULL : load_file(source, &length);
  int failed = old ? !old->exists : !data;
  if (!failed && strcmp(source, target)) {
    struct overlay *new = overlay_touch(target);
    overlay_truncate(new);
    old = overlay_find(source);
    if (old) {
      struct overlay swap = *new;
      new->size = old->size, new->chunk_count = old->chunk_count;
      new->chunk_capacity = old->chunk_capacity, new->chunks = old->chunks;
      old->size = 0, old->chunk_count = 0;
      old->chunk_capacity = swap.chunk_capacity, old->chunks = swap.chunks;
    } else {
      overlay_write(new, 0, (char *)data, length);
      old = overlay_touch(source);
    }
    old->exists = 0;
  }
  free(data);
  free(source);
  free(target);
  if (failed) errno = ENOENT;
  return failed ? -1 : 0;
}

/* ---- subprocesses and time ---------------------------------------------- */

EXPORT int system(const char *command) {
  resolve();
  if (draft_target) _exit(95);
  if (active && command) {
    store_outputs();
    subprocesses++;
  }
  return real_system(command);
}

EXPORT FILE *popen(const char *command, const char *mode) {
  resolve();
  if (draft_target) _exit(95);
  if (active) {
    store_outputs();
    subprocesses++;
  }
  FILE *pipe = real_popen(command, mode);
  if (active && pipe) unsafe_streams++;
  return pipe;
}

EXPORT int pclose(FILE *pipe) {
  resolve();
  if (active && unsafe_streams) unsafe_streams--;
  return real_pclose(pipe);
}

/* Seeds and start timestamps are taken before the first project line is read;
 * keep those reproducible, then let elapsed-time primitives make progress. */
EXPORT int gettimeofday(struct timeval *restrict now, void *restrict zone) {
  resolve();
  if (!active) return real_gettimeofday(now, zone);
  *now = fixed_time;
  if (started_reading) {
    struct timeval current, elapsed;
    real_gettimeofday(&current, NULL);
    timersub(&current, &real_start, &elapsed);
    timeradd(&fixed_time, &elapsed, now);
  }
  return 0;
}

/* ---- compressed streams ------------------------------------------------- */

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
  enum { UNTRACKED, PASSING, COLLECTING, GIVING_UP, DELIVERING } state;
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

static void track(struct z_stream *stream, int level) {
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

static void packed_path(char *path, size_t size, const unsigned char *data, size_t length,
                        int level) {
  uint64_t hash[2];
  hash_bytes(data, length, (uint64_t)level, hash);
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

static int load_packed(const char *path) {
  int fd = open(path, O_RDWR | O_CLOEXEC);
  if (fd < 0) return 0;
  struct stat st;
  struct bytes loaded = {0};
  int complete = 0;
  if (!fstat(fd, &st) && (uint64_t)st.st_size >= packing.output.length) {
    loaded.capacity = loaded.length = (size_t)st.st_size;
    loaded.data = checked(malloc(loaded.length + 1));
    complete = read_exact(fd, loaded.data, loaded.length) == 0 &&
               !memcmp(loaded.data, packing.output.data, packing.output.length);
  }
  if (complete) {
    futimens(fd, NULL); /* The supervisor removes what was not used for longest. */
    clear(&packing.output);
    packing.output = loaded;
  } else {
    clear(&loaded);
  }
  close(fd);
  return complete;
}

static void store_packed(const char *path, const unsigned char *data, size_t length) {
  char temporary[PATH_MAX + 96];
  snprintf(temporary, sizeof temporary, "%s.%d", path, (int)getpid());
  int fd = open(temporary, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
  if (fd < 0) return;
  int failed = write_all(fd, data, length);
  if (close(fd) || failed || real_rename(temporary, path)) real_unlink(temporary);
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

EXPORT int deflateInit_(struct z_stream *stream, int level, const char *version, int size) {
  resolve();
  int status = real_deflate_init(stream, level, version, size);
  if (status == Z_OK) track(stream, level);
  return status;
}

EXPORT int deflateReset(struct z_stream *stream) {
  resolve();
  int status = real_deflate_reset(stream);
  if (stream == packing.stream) track(stream, packing.level);
  return status;
}

EXPORT int deflateEnd(struct z_stream *stream) {
  resolve();
  if (stream == packing.stream) {
    track(NULL, 0);
    packing.state = UNTRACKED;
  }
  return real_deflate_end(stream);
}

EXPORT int deflate(struct z_stream *stream, int flush) {
  resolve();
  if (stream != packing.stream || packing.state == UNTRACKED) return real_deflate(stream, flush);
  if (packing.state == DELIVERING) return deliver(stream);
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
    return status == Z_BUF_ERROR ? Z_OK : status;
  }
  char path[PATH_MAX + 64];
  packed_path(path, sizeof path, packing.input.data, packing.input.length, packing.level);
  if (!load_packed(path)) {
    if (compress_collected(stream, Z_FINISH) != Z_STREAM_END) return -2;
    store_packed(path, packing.output.data, packing.output.length);
  }
  packing.state = DELIVERING;
  return deliver(stream);
}

/* The converter of XeTeX compresses each stream in one call. */
EXPORT int compress2(unsigned char *out, unsigned long *out_length, const unsigned char *in,
                     unsigned long length, int level) {
  resolve();
  if (!packed_directory[0] || length < LONG_STREAM / 8)
    return real_compress2(out, out_length, in, length, level);
  char path[PATH_MAX + 64];
  struct stat st;
  /* The same input can give another result here than in pieces. */
  packed_path(path, sizeof path, in, length, level + 100);
  int fd = open(path, O_RDWR | O_CLOEXEC);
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

/* ---- lifecycle ---------------------------------------------------------- */

static void on_engine_exit(int status, void *unused) {
  (void)unused;
  if (!active) return;
  int failed = store_outputs();
  active = 0;
  struct message done;
  begin(&done);
  put_field(&done, "F");
  put_field(&done, "%d", failed ? 96 : status & 0xff);
  put_field(&done, "%llu", (unsigned long long)(cpu_now() * 1e6));
  put_field(&done, "%llu", (unsigned long long)subprocesses);
  put_field(&done, "%zu", overlay_count);
  for (size_t index = 0; index < overlay_count; index++)
    put_field(&done, "%c%s", overlays[index]->exists ? '+' : '-', overlays[index]->path);
  put_log(&done);
  finish(&done, run_fd);
}

static double environment_number(const char *name, double fallback) {
  const char *value = getenv(name);
  return value && *value ? strtod(value, NULL) : fallback;
}

__attribute__((constructor)) static void initialize(void) {
  char executable[PATH_MAX];
  const char *path = getenv("LATEXD_SESSION_SOCKET");
  resolve();
  /* A launcher script may precede the program; leave its environment alone. */
  ssize_t length = readlink("/proc/self/exe", executable, sizeof executable - 1);
  if (length <= 0) return;
  executable[length] = 0;
  const char *name = strrchr(executable, '/');
  const char *packed = getenv("LATEXD_SESSION_PACKED");
  if (!name || !(strstr(name, "tex") || strstr(name, "dvipdfm"))) return;
  if (packed && strlen(packed) < sizeof packed_directory && real_deflate && real_deflate_init &&
      real_deflate_reset && real_deflate_end && real_compress2)
    strcpy(packed_directory, packed);
  unsetenv("LD_PRELOAD");
  if (!path || strlen(path) >= sizeof socket_path || !getcwd(working_directory, sizeof working_directory))
    return;
  const char *project = getenv("LATEXD_SESSION_ROOT");
  if (!project || strlen(project) >= sizeof root) return;
  strcpy(root, project);
  root_length = strlen(root);
  strcpy(socket_path, path);
  run_id = (uint64_t)environment_number("LATEXD_SESSION_RUN", 0);
  interval_seconds = environment_number("LATEXD_SESSION_INTERVAL", interval_seconds);
  interval_ratio = environment_number("LATEXD_SESSION_RATIO", interval_ratio);
  fixed_time.tv_sec = (time_t)environment_number("SOURCE_DATE_EPOCH", 0);
  real_gettimeofday(&real_start, NULL);
  unsetenv("LATEXD_SESSION_SOCKET");
  unsetenv("LATEXD_SESSION_ROOT");
  announce_run();
  on_exit(on_engine_exit, NULL);
  active = 1;
}
