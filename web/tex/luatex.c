/* What LuaTeX asks of an operating system. */
#include <lauxlib.h>
#include <lua.h>
#include <sys/stat.h>

/* The system has no permissions, so files have none. Packages look at them before they read a file. */
int __real_stat(const char *path, struct stat *result);
int __wrap_stat(const char *path, struct stat *result) {
  int status = __real_stat(path, result);
  if (!status)
    result->st_mode |= S_ISDIR(result->st_mode) ? 0755 : 0644;
  return status;
}

/* Libraries that have no use without a network, processes and archives. */

static int nothing(lua_State *L) {
  lua_newtable(L);
  return 1;
}

int luaopen_socket_core(lua_State *L) { return nothing(L); }
int luaopen_ffi(lua_State *L) { return nothing(L); }
int luaopen_zip(lua_State *L) { return nothing(L); }
