/* Freestanding x64 Windows-ABI logger. No CRT, heap, Lua pointers or Lua calls
 * on the writer thread. Link at RVAs; all references must remain RIP-relative. */
#define API __attribute__((ms_abi))
#define HIDDEN __attribute__((visibility("hidden")))
typedef unsigned int u32;
typedef unsigned long long u64;
typedef unsigned long long usize;
typedef void *Handle;
typedef struct Lua Lua;
#define DECL(ret, name, args) extern HIDDEN ret API name args
DECL(int, lua_type, (Lua *, int));
DECL(const char *, lua_tolstring, (Lua *, int, usize *));
DECL(void, lua_pushstring, (Lua *, const char *));
DECL(void, lua_pushnil, (Lua *));
DECL(void, lua_pushboolean, (Lua *, int));
DECL(void, lua_pushcclosure, (Lua *, int (API *)(Lua *), int));
DECL(void, lua_setfield, (Lua *, int, const char *));
DECL(int, original_io, (Lua *));
DECL(void, original_close, (Lua *));
#define IMPORT(ret, name, args) extern HIDDEN ret (API *name) args
IMPORT(Handle, win_CreateFileA, (const char *, u32, u32, void *, u32, u32, Handle));
IMPORT(int, win_WriteFile, (Handle, const void *, u32, u32 *, void *));
IMPORT(int, win_CloseHandle, (Handle));
IMPORT(u32, win_GetLastError, (void));
IMPORT(u32, win_GetCurrentProcessId, (void));
IMPORT(void, win_AcquireSRWLockExclusive, (void *));
IMPORT(void, win_ReleaseSRWLockExclusive, (void *));
IMPORT(Handle, win_CreateThread, (void *, usize, u32 (API *)(void *), void *, u32, u32 *));
IMPORT(void, win_Sleep, (u32));
IMPORT(void, win_ExitProcess, (u32));

#define CAPACITY 65536u
#define INVALID ((Handle)(usize)-1)
struct Stream {
    Handle file;
    u32 used;
    u32 failed;
    char path[192];
    unsigned char data[CAPACITY];
};
HIDDEN struct Stream streams[4];
HIDDEN u64 writer_lock;
HIDDEN u32 started, stopping;

static API void lock(void) { win_AcquireSRWLockExclusive(&writer_lock); }
static API void unlock(void) { win_ReleaseSRWLockExclusive(&writer_lock); }
static API int equal(const char *a, usize n, const char *b) {
    usize i;
    for (i = 0; i < n; ++i) if (!b[i] || a[i] != b[i]) return 0;
    return b[n] == 0;
}
/* All callers hold writer_lock. Retain precisely the unwritten suffix after
 * a short/failed write; never replay bytes already accepted by WriteFile. */
static API int drain(struct Stream *s) {
    u32 done = 0, written, i;
    while (done < s->used) {
        written = 0;
        int ok = win_WriteFile(s->file, s->data + done, s->used - done, &written, 0);
        if (written > s->used - done) written = 0;
        done += written;
        if (!ok || !written) break;
    }
    if (done) {
        s->used -= done;
        for (i = 0; i < s->used; ++i) s->data[i] = s->data[done + i];
    }
    s->failed = s->used != 0;
    return !s->failed;
}
HIDDEN API int flush_all(void) {
    int ok = 1;
    lock();
    for (u32 i = 0; i < 4; ++i) if (streams[i].file && !drain(&streams[i])) ok = 0;
    unlock();
    return ok;
}
HIDDEN API u32 writer(void *unused) {
    (void)unused;
    for (;;) {
        win_Sleep(250);
        lock();
        if (stopping) { unlock(); return 0; }
        for (u32 i = 0; i < 4; ++i) if (streams[i].file) drain(&streams[i]);
        unlock();
    }
}
static API char *append(char *p, const char *s) {
    while (*s) *p++ = *s++;
    return p;
}
/* Exposed separately for native fixtures. Caller provides a 192-byte result.
 * A slot is retired only after its buffered bytes have been written. */
static API int open_stream_impl(u32 slot, const char *path, usize length, char *result, int appending) {
    /* Lua supplies the vanilla filename verbatim. Native code only validates
     * the basename, owns buffering, and implements the original "w" open. */
    if (slot > 3 || !length || length >= sizeof(streams[0].path)) return 0;
    if (slot == 3) {
        if (!equal(path, length, "lua_mod_log.txt")) return 0;
    } else {
        const char *prefix = "script_log_";
        if (length < 16) return 0;
        for (u32 i = 0; i < 11; ++i) if (path[i] != prefix[i]) return 0;
        if (!equal(path + length - 4, 4, ".txt")) return 0;
        for (usize i = 11; i < length - 4; ++i)
            if (!((path[i] >= '0' && path[i] <= '9') || path[i] == '_')) return 0;
    }
    lock();
    if (stopping) { unlock(); return 0; }
    if (!started) {
        Handle thread = win_CreateThread(0, 0, writer, 0, 0, 0);
        if (!thread) { unlock(); return 0; }
        win_CloseHandle(thread);
        started = 1;
    }
    struct Stream *s = &streams[slot];
    /* Vanilla may choose the same path in another environment within the same
     * minute. Retire every owner before truncation, so pending old bytes cannot
     * later reappear in the newly-created log. Preflight before retiring any. */
    for (u32 i = 0; i < 4; ++i) {
        struct Stream *old = &streams[i];
        if (old->file && (i == slot || equal(path, length, old->path)))
            if (!drain(old)) { unlock(); return 0; }
    }
    for (u32 i = 0; i < 4; ++i) {
        struct Stream *old = &streams[i];
        if (old->file && (i == slot || equal(path, length, old->path))) {
            win_CloseHandle(old->file); old->file = 0;
        }
    }
    for (usize i = 0; i < length; ++i) s->path[i] = path[i];
    s->path[length] = 0;
    /* CREATE_ALWAYS matches vanilla io.open(filename, "w"), including collisions. */
    /* Shared write access permits vanilla startup writers in the next Lua
     * environment to use their normal "w"/"a" opens before its bootstrap.
     * FILE_APPEND_DATA + OPEN_ALWAYS adopts a log without seeking/truncation. */
    Handle file = win_CreateFileA(s->path, appending ? 4 : 0x40000000u, 3, 0,
                                  appending ? 4 : 2, 0x80, 0);
    if (file == INVALID) { unlock(); return 0; }
    s->file = file; s->used = 0; s->failed = 0;
    char *p = append(result, s->path); *p = 0;
    unlock(); return 1;
}
HIDDEN API int open_stream(u32 slot, const char *path, usize length, char *result) {
    return open_stream_impl(slot, path, length, result, 0);
}
HIDDEN API int attach_stream(u32 slot, const char *path, usize length, char *result) {
    return open_stream_impl(slot, path, length, result, 1);
}
HIDDEN API int write_stream(const char *path, usize path_length, const char *data, usize length) {
    int ok = 0;
    lock();
    if (!stopping) for (u32 slot = 0; slot < 4; ++slot) {
        struct Stream *s = &streams[slot];
        if (!s->file || !equal(path, path_length, s->path)) continue;
        while (length) {
            if (s->used == CAPACITY && !drain(s)) break;
            u32 n = CAPACITY - s->used;
            if (length < n) n = (u32)length;
            for (u32 i = 0; i < n; ++i) s->data[s->used + i] = data[i];
            s->used += n; data += n; length -= n;
        }
        ok = length == 0;
        break;
    }
    unlock(); return ok;
}
static API int binding_open(Lua *L) {
    usize n = 0, length = 0;
    char path[192];
    if (lua_type(L, 1) != 4 || lua_type(L, 2) != 4) { lua_pushnil(L); return 1; }
    const char *mode = lua_tolstring(L, 1, &n);
    const char *path_input = lua_tolstring(L, 2, &length);
    u32 slot = 4;
    if (equal(mode, n, "frontend")) slot = 0;
    else if (equal(mode, n, "campaign")) slot = 1;
    else if (equal(mode, n, "battle")) slot = 2;
    else if (equal(mode, n, "mod")) slot = 3;
    int appending = 0;
    if (lua_type(L, 3) == 4) {
        usize access_length = 0;
        const char *access = lua_tolstring(L, 3, &access_length);
        if (equal(access, access_length, "a")) appending = 1;
        else if (!equal(access, access_length, "w")) { lua_pushnil(L); return 1; }
    }
    if (open_stream_impl(slot, path_input, length, path, appending)) lua_pushstring(L, path);
    else lua_pushnil(L);
    return 1;
}
static API int binding_write(Lua *L) {
    usize p = 0, n = 0;
    if (lua_type(L, 1) != 4 || lua_type(L, 2) != 4) { lua_pushboolean(L, 0); return 1; }
    const char *path = lua_tolstring(L, 1, &p);
    const char *text = lua_tolstring(L, 2, &n);
    lua_pushboolean(L, write_stream(path, p, text, n));
    return 1;
}
static API int binding_flush(Lua *L) { lua_pushboolean(L, flush_all()); return 1; }
HIDDEN API int logging_io(Lua *L) {
    flush_all();
    int result = original_io(L);
    lua_pushcclosure(L, binding_open, 0); lua_setfield(L, -2, "wh3_log_open");
    /* Capability gate: an older EXE ignores access mode and would truncate. */
    lua_pushcclosure(L, binding_open, 0); lua_setfield(L, -2, "wh3_log_open_v2");
    lua_pushcclosure(L, binding_write, 0); lua_setfield(L, -2, "wh3_log_write");
    lua_pushcclosure(L, binding_flush, 0); lua_setfield(L, -2, "wh3_log_flush");
    return result;
}
HIDDEN API void logging_close(Lua *L) {
    /* Run finalizers first: they may themselves log. No Lua pointers retained. */
    original_close(L);
    flush_all();
}
HIDDEN API void logging_exit(u32 code) {
    lock(); stopping = 1;
    for (u32 i = 0; i < 4; ++i) if (streams[i].file) {
        drain(&streams[i]); win_CloseHandle(streams[i].file); streams[i].file = 0;
    }
    unlock();
    win_ExitProcess(code);
}
