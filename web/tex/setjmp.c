/* What clang calls for `setjmp` and `longjmp` when it compiles them to exceptions. Each function
   that calls `setjmp` has a table of the places it can come back to. */
#include <setjmp.h>
#include <stdint.h>
#include <stdlib.h>

struct place {
  uint32_t id, label;
};

struct arguments {
  void *environment;
  int value;
};

static uint32_t last_id, second_result;

void setTempRet0(uint32_t value) { second_result = value; }
uint32_t getTempRet0(void) { return second_result; }

struct place *saveSetjmp(uint32_t *environment, uint32_t label, struct place *table, uint32_t size) {
  *environment = ++last_id;
  uint32_t used = 0;
  while (used < size && table[used].id != 0) used++;
  if (used == size) {
    size *= 2;
    table = realloc(table, sizeof(*table) * (size + 1));
    if (table == NULL) abort();
  }
  table[used] = (struct place){last_id, label};
  table[used + 1].id = 0;
  second_result = size;
  return table;
}

uint32_t testSetjmp(uint32_t id, struct place *table, uint32_t size) {
  for (uint32_t index = 0; index < size && table[index].id != 0; index++) {
    if (table[index].id == id) return table[index].label;
  }
  return 0;
}

void __wasm_longjmp(void *environment, int value) {
  struct arguments *arguments = (struct arguments *)((uint32_t *)environment + 1);
  *arguments = (struct arguments){environment, value == 0 ? 1 : value};
  __builtin_wasm_throw(1, arguments);
}

/* For libraries that keep the address of this function. */
void longjmp(jmp_buf environment, int value) { __wasm_longjmp(environment, value); }
