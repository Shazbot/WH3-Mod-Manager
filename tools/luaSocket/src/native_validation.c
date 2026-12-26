/* Offline checks: the built DLL in a foreign process, and the resolver against game executables that are only
   mapped as images (no code of theirs runs).
     native_validation <WH3LuaSocketLate.dll> [<Warhammer3 exe>...] */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include "resolver.h"

typedef int (*LuaEntry)(void *);

static double resolve(const unsigned char *base, uintptr_t *api, char *error, int *ok) {
    LARGE_INTEGER start, end, frequency;
    QueryPerformanceFrequency(&frequency);
    QueryPerformanceCounter(&start);
    *ok = wh3_resolve_api(base, api, error, 200);
    QueryPerformanceCounter(&end);
    return (end.QuadPart - start.QuadPart) * 1000.0 / frequency.QuadPart;
}

/* Writes bytes into the mapped image (copy on write), expects a rejection containing `expected`, and restores. */
static int rejects(const unsigned char *base, unsigned char *at, const void *bytes, size_t length,
                   const char *what, const char *expected) {
    unsigned char saved[64];
    uintptr_t api[WH3_API_COUNT] = {0};
    char error[200] = "";
    DWORD old;
    int ok;
    if (length > sizeof(saved) || !VirtualProtect(at, length, PAGE_WRITECOPY, &old)) {
        printf("  %s: cannot write the mapped image: %lu\n", what, GetLastError());
        return 0;
    }
    memcpy(saved, at, length);
    memcpy(at, bytes, length);
    resolve(base, api, error, &ok);
    memcpy(at, saved, length);
    VirtualProtect(at, length, old, &old);
    printf("  %s: %s (%s)\n", what, ok ? "ACCEPTED" : "rejected", error);
    return !ok && !api[0] && strstr(error, expected) != NULL;
}

static int check_exe(const wchar_t *path) {
    HMODULE module = LoadLibraryExW(path, NULL, LOAD_LIBRARY_AS_IMAGE_RESOURCE);
    const unsigned char *base = (const unsigned char *)((uintptr_t)module & ~(uintptr_t)3);
    uintptr_t api[WH3_API_COUNT], again[WH3_API_COUNT];
    char error[200] = "";
    unsigned char copy[64], call[4], flipped, *space = NULL, *gettop, *pushstring = NULL;
    double first, second;
    int i, ok, passed = 1;
    if (!module) { fprintf(stderr, "Cannot map: %lu\n", GetLastError()); return 0; }
    first = resolve(base, api, error, &ok);
    wprintf(L"%ls\n", path);
    if (!ok) { printf("  not resolved: %s\n", error); return 0; }
    second = resolve(base, again, error, &ok);
    printf("  resolved %d/%d; scan %.0f ms (first, pages read from disk), %.0f ms (resident)\n",
           WH3_API_COUNT, WH3_API_COUNT, first, second);
    for (i = 0; i < WH3_API_COUNT; ++i) printf("  rva %s %llu\n", wh3_api_name(i), (unsigned long long)(api[i] - (uintptr_t)base));

    gettop = (unsigned char *)api[0];
    flipped = (unsigned char)(gettop[3] ^ 8); /* a struct offset */
    passed &= rejects(base, gettop + 3, &flipped, 1, "changed struct offset in lua_gettop", "lua_gettop: not found");

    /* A second copy of lua_gettop (and what follows it) in a run of padding in the first code section. */
    for (i = 0x1000; i < 0x3000000 && !space; ++i) {
        int k = 0;
        while (k < 15 && base[i + k] == 0xcc) ++k;
        if (k == 15) space = (unsigned char *)base + i;
    }
    memcpy(copy, gettop, 13); /* its whole pattern */
    passed &= space && rejects(base, space, copy, 13, "duplicate of lua_gettop", "more than one match");

    /* lua_pushstring jumps to lua_pushlstring (a masked rel32): another target must not be believed. */
    for (i = 0; i < WH3_API_COUNT; ++i) if (!strcmp(wh3_api_name(i), "lua_pushstring")) pushstring = (unsigned char *)api[i];
    for (i = 0; i < 48 && pushstring && pushstring[i] != 0xe9; ++i) {}
    if (!pushstring || i == 48) passed = 0;
    else {
        memcpy(call, pushstring + i + 1, 4);
        call[0] ^= 0x10;
        passed &= rejects(base, pushstring + i + 1, call, 4, "lua_pushstring jumping elsewhere", "calls another address");
    }
    resolve(base, again, error, &ok);
    passed &= ok && !memcmp(api, again, sizeof(api));
    FreeLibrary(module);
    return passed;
}

int wmain(int argc, wchar_t **argv) {
    HMODULE h;
    LuaEntry f;
    DWORD error;
    int i, n, passed = 1;
    if (argc < 2) return 2;
    h = LoadLibraryW(argv[1]);
    if (!h) { fprintf(stderr, "DLL load failed: %lu\n", GetLastError()); return 1; }
    f = (LuaEntry)GetProcAddress(h, "luaopen_wh3_socket_late");
    if (!f || GetProcAddress(h, "luaopen_socket_core") || GetProcAddress(h, "luaopen_mime_core")) {
        fprintf(stderr, "Export surface failed\n");
        return 1;
    }
    /* An invalid lua_State: any use of it would crash. */
    for (i = 0; i < 2; ++i) {
        SetLastError(0);
        n = f((void *)1);
        error = GetLastError();
        if (n != 0 || error != ERROR_BAD_EXE_FORMAT) { fprintf(stderr, "Wrong-host guard failed\n"); return 1; }
    }
    if (!FreeLibrary(h)) { fprintf(stderr, "Uninitialized DLL failed to unload\n"); return 1; }
    puts("DLL load, restricted exports, wrong-host rejection and pre-initialization unload passed");
    for (i = 2; i < argc; ++i) passed &= check_exe(argv[i]);
    puts(passed ? "PASSED" : "FAILED");
    return passed ? 0 : 1;
}
