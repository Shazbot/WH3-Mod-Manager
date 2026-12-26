/* Linux test-only Win64 ABI adapters. Not part of the game image. */
#define _GNU_SOURCE
#include <stdint.h>
#include <stddef.h>
#include <fcntl.h>
#include <unistd.h>
#include <errno.h>
#include <pthread.h>
#include <time.h>
#include <stdlib.h>
#include <stdatomic.h>
#define API __attribute__((ms_abi))
typedef struct lua_State Lua;
extern int lua_type(Lua *, int);
extern const char *lua_tolstring(Lua *, int, size_t *);
extern const char *lua_pushstring(Lua *, const char *);
extern void lua_pushnil(Lua *);
extern void lua_pushboolean(Lua *, int);
extern void lua_pushcclosure(Lua *, int (*)(Lua *), int);
extern void lua_setfield(Lua *, int, const char *);
extern int luaopen_io(Lua *);
extern void lua_close(Lua *);

static _Atomic unsigned int writes, opens, closes, short_limit, fail_write, last_error;
unsigned int fixture_counter(unsigned int which) {
    return which == 0 ? writes : which == 1 ? opens : closes;
}
void fixture_fault(unsigned int partial, unsigned int fail) { short_limit = partial; fail_write = fail; }
static API void *mock_CreateFileA(const char *path, unsigned int access, unsigned int sharing,
                                void *security, unsigned int disposition, unsigned int flags, void *template) {
    (void)sharing; (void)security; (void)flags; (void)template;
    opens++;
    int fd = open(path, O_WRONLY | O_CREAT | (disposition == 1 ? O_EXCL : disposition == 2 ? O_TRUNC : 0)
                  | (access == 4 ? O_APPEND : 0), 0600);
    if (fd < 0) { last_error = errno == EEXIST ? 80 : 5; return (void *)(intptr_t)-1; }
    return (void *)(intptr_t)(fd + 100);
}
static API int mock_WriteFile(void *file, const void *data, unsigned int n, unsigned int *done, void *overlapped) {
    (void)overlapped;
    writes++;
    *done = 0;
    if (fail_write == 1) return 0;
    if (fail_write > 1) fail_write--;
    if (short_limit && n > short_limit) n = short_limit;
    ssize_t result = write((int)(intptr_t)file - 100, data, n);
    if (result < 0) return 0;
    *done = (unsigned int)result;
    return 1;
}
static API int mock_CloseHandle(void *file) {
    if (file == (void *)(intptr_t)1) return 1; /* Detached writer thread. */
    closes++; return close((int)(intptr_t)file - 100) == 0;
}
static API unsigned int mock_GetLastError(void) { return last_error; }
static API unsigned int mock_GetCurrentProcessId(void) { return (unsigned int)getpid(); }
static API void mock_AcquireSRWLockExclusive(void *p) {
    while (__atomic_exchange_n((uint64_t *)p, 1, __ATOMIC_ACQUIRE)) sched_yield();
}
static API void mock_ReleaseSRWLockExclusive(void *p) { __atomic_store_n((uint64_t *)p, 0, __ATOMIC_RELEASE); }
typedef unsigned int (API *ThreadEntry)(void *);
struct Work { ThreadEntry entry; void *arg; };
static pthread_t worker_thread;
static int worker_joinable;
void fixture_join(void) {
    if (worker_joinable) {
        pthread_join(worker_thread, 0);
        worker_joinable = 0;
    }
}
static void *thread_main(void *p) {
    struct Work work = *(struct Work *)p; free(p); work.entry(work.arg); return 0;
}
static API void *mock_CreateThread(void *attributes, size_t size, ThreadEntry entry, void *arg, unsigned int flags, unsigned int *id) {
    (void)attributes; (void)size; (void)flags; (void)id;
    struct Work *work = malloc(sizeof(*work));
    if (!work) return 0;
    work->entry = entry; work->arg = arg;
    pthread_t thread;
    if (pthread_create(&thread, 0, thread_main, work)) { free(work); return 0; }
    worker_thread = thread; worker_joinable = 1;
    return (void *)(intptr_t)1;
}
static API void mock_Sleep(unsigned int ms) {
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
    nanosleep(&ts, 0);
}
static API void mock_ExitProcess(unsigned int code) { (void)code; }

/* Lua runs SysV C callbacks; forward into the emitted ms_abi bindings. */
static int (API *binding_open)(Lua *), (API *binding_write)(Lua *), (API *binding_flush)(Lua *);
static int forward_open(Lua *L) { return binding_open(L); }
static int forward_write(Lua *L) { return binding_write(L); }
static int forward_flush(Lua *L) { return binding_flush(L); }
static API int mock_lua_type(Lua *L, int i) { return lua_type(L, i); }
static API const char *mock_lua_tolstring(Lua *L, int i, size_t *n) { return lua_tolstring(L, i, n); }
static API void mock_lua_pushstring(Lua *L, const char *s) { lua_pushstring(L, s); }
static API void mock_lua_pushnil(Lua *L) { lua_pushnil(L); }
static API void mock_lua_pushboolean(Lua *L, int b) { lua_pushboolean(L, b); }
static API void mock_lua_setfield(Lua *L, int i, const char *s) { lua_setfield(L, i, s); }
static API void mock_lua_pushcclosure(Lua *L, int (API *f)(Lua *), int n) {
    int (*forward)(Lua *) = f == binding_open ? forward_open : f == binding_write ? forward_write : forward_flush;
    lua_pushcclosure(L, forward, n);
}
static API int mock_original_io(Lua *L) { return luaopen_io(L); }
static API void mock_original_close(Lua *L) { lua_close(L); }
void fixture_bindings(void *open, void *write, void *flush) {
    binding_open = open; binding_write = write; binding_flush = flush;
}
void *fixture_api(unsigned int i) {
    void *functions[] = {mock_CreateFileA, mock_WriteFile, mock_CloseHandle,
        mock_GetLastError, mock_GetCurrentProcessId, mock_AcquireSRWLockExclusive,
        mock_ReleaseSRWLockExclusive, mock_CreateThread, mock_Sleep, mock_ExitProcess,
        mock_lua_type, mock_lua_tolstring, mock_lua_pushstring, mock_lua_pushnil,
        mock_lua_pushboolean, mock_lua_pushcclosure, mock_lua_setfield,
        mock_original_io, mock_original_close};
    return i < sizeof(functions) / sizeof(functions[0]) ? functions[i] : 0;
}
