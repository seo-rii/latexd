/* The C++ library for WASI has no threads, and ICU uses these types for them. */
#ifndef LATEXD_SINGLE_THREAD_H
#define LATEXD_SINGLE_THREAD_H
#ifdef __cplusplus
#include <mutex>
#ifdef _LIBCPP_HAS_NO_THREADS
#include <condition_variable>
namespace std {
struct mutex {
  void lock() {}
  void unlock() {}
};
template <class Mutex> struct lock_guard {
  explicit lock_guard(Mutex &) {}
};
template <class Mutex> struct unique_lock {
  explicit unique_lock(Mutex &) {}
};
struct condition_variable {
  template <class Lock> void wait(Lock &) {}
  void notify_one() {}
  void notify_all() {}
};
}
#endif
#endif
#endif
