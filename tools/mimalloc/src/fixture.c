/* fixture.exe <patched image> <attached|stock>: maps a Warhammer3.exe 9.0.6 patched by check.py without starting it, and
   runs the game's own operator new, free, resize, delete and fiber code. `stock`: the DLL path in the image is wrong, so
   the patch must leave everything to the stock allocator. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef void* (__cdecl *alloc_fn)(size_t);
typedef void (__cdecl *free_fn)(void*);
typedef struct { void* p; size_t n; } blk;
typedef blk* (__cdecl *resize_fn)(size_t, blk*, void*, size_t);   /* 17af638: bookkeeping size, result, old block, new size */
static unsigned char* G; static alloc_fn gnew, raw; static free_fn gfree; static resize_fn gresize;
static unsigned char (__cdecl *region)(const void*); static int attached;
static volatile LONG64 checks; __declspec(thread) volatile char tls_room[256];   /* operator new reads its thread epoch from TLS slot 0 */
#define CHECK(x) do { InterlockedIncrement64(&checks); if (!(x)) { fprintf(stderr, "FAIL line %d: %s (error %lu)\n", __LINE__, #x, GetLastError()); fflush(stderr); TerminateProcess(GetCurrentProcess(), 2); } } while (0)
static int owned(const void* p) { return region && region(p); }

static void imports(void) {
  IMAGE_NT_HEADERS64* nt = (void*)(G + ((IMAGE_DOS_HEADER*)G)->e_lfanew);
  IMAGE_IMPORT_DESCRIPTOR* d = (void*)(G + nt->OptionalHeader.DataDirectory[1].VirtualAddress);
  for (; d->Name; ++d) {
    HMODULE lib = LoadLibraryExA((char*)G + d->Name, NULL, LOAD_LIBRARY_SEARCH_SYSTEM32); if (!lib) continue;
    IMAGE_THUNK_DATA64 *s = (void*)(G + (d->OriginalFirstThunk ? d->OriginalFirstThunk : d->FirstThunk)), *t = (void*)(G + d->FirstThunk);
    for (; s->u1.AddressOfData; ++s, ++t) {
      const char* f = IMAGE_SNAP_BY_ORDINAL64(s->u1.Ordinal) ? (char*)(uintptr_t)IMAGE_ORDINAL64(s->u1.Ordinal) : ((IMAGE_IMPORT_BY_NAME*)(G + s->u1.AddressOfData))->Name;
      FARPROC p = GetProcAddress(lib, f); DWORD o; CHECK(p); CHECK(VirtualProtect(t, 8, PAGE_READWRITE, &o)); t->u1.Function = (uintptr_t)p; VirtualProtect(t, 8, o, &o);
    }
  }
}
static uint64_t rnd(uint64_t* s) { *s ^= *s << 13; *s ^= *s >> 7; *s ^= *s << 17; return *s; }
static int same(const unsigned char* p, size_t n, unsigned char v) { for (size_t i = 0; i < n; ++i) if (p[i] != v) return 0; return 1; }

/* Blocks of random size, resized, handed to other threads and freed there; one in eight comes from the stock malloc. */
#define SLOTS 4096
static struct { void* volatile p; } ring[SLOTS];
typedef struct { size_t n; unsigned char v; } head;
static void done(void* p) { head h = *(head*)p; CHECK(same((unsigned char*)p + sizeof h, h.n - sizeof h, h.v)); gfree(p); }
static DWORD WINAPI worker(void* a) {
  uint64_t s = 0x9E3779B97F4A7C15ull * (1 + (uintptr_t)a); tls_room[0] = 1;
  for (int i = 0; i < 300000; ++i) {
    uint64_t r = rnd(&s); head h; h.v = (unsigned char)(r >> 40); h.n = sizeof(head) + ((r & 15) == 0 ? (r >> 8) % 60000 : (r >> 8) % 300); if ((r & 0xfff) == 1) h.n = 3000000;
    int mine = attached && ((r >> 4) & 7); unsigned char* p = mine || !attached ? gnew(h.n) : raw(h.n); CHECK(p && !((uintptr_t)p & 15)); CHECK(owned(p) == mine);
    *(head*)p = h; memset(p + sizeof h, h.v, h.n - sizeof h);
    if (((r >> 50) & 7) == 0) {
      size_t m = sizeof(head) + (r >> 20) % 5000, k = m < h.n ? m : h.n; blk b;
      CHECK(gresize(m, &b, p, m) == &b && b.p && b.n == m); p = b.p; CHECK(!((uintptr_t)p & 15) && owned(p) == mine);
      CHECK(same(p + sizeof h, k - sizeof h, h.v)); h.n = m; *(head*)p = h; memset(p + sizeof h, h.v, m - sizeof h);
    }
    void* q = InterlockedExchangePointer(&ring[(r >> 30) % SLOTS].p, p); if (q) done(q);
  }
  return 0;
}

/* The first allocation of the process made by eight threads at once: one attaches, nobody fails. */
static HANDLE go; static void* early[8][64];
static DWORD WINAPI racer(void* a) {
  uintptr_t t = (uintptr_t)a; tls_room[0] = 1; WaitForSingleObject(go, INFINITE);
  for (int i = 0; i < 64; ++i) { early[t][i] = gnew(40); CHECK(early[t][i]); memset(early[t][i], (int)t, 40); }
  return 0;
}

/* fibers: the game's constructor 9045c0(top, size, entry) and switch 904630(save, to, argument, fpu) on a stack full of 0xAA */
typedef void* (*make_fn)(void*, size_t, void (*)(void*)); typedef void* (*switch_fn)(void**, void*, void*, uint64_t);
static switch_fn sw; static void *home, *seen; static int use_loader; static DWORD got;
static void entry(void* a) { seen = (void*)__readgsqword(0x18); wchar_t n[300]; if (use_loader) got = GetModuleFileNameW(NULL, n, 300); void* junk; sw(&junk, home, a, 1); }
static void* fiber(unsigned char* block, make_fn make, unsigned char* shot) {
  memset(block, 0xAA, 0x100020); void* c = make(block + 0x100020, 0x100000, entry); memcpy(shot, c, 0x130); void* tib = (void*)__readgsqword(0x18);
  CHECK(sw(&home, c, block, 1) == block); CHECK((void*)__readgsqword(0x18) == tib); return c;
}

int wmain(int argc, wchar_t** argv) {
  SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX); tls_room[0] = 1; DWORD o; if (argc != 3) return 1;
  attached = !wcscmp(argv[2], L"attached");
  G = (void*)LoadLibraryExW(argv[1], NULL, DONT_RESOLVE_DLL_REFERENCES); CHECK(G); imports();
  gnew = (void*)(G + 0x4d58f0); raw = (void*)(G + 0x4d59a0); gfree = (void*)(G + 0x52eeb0); gresize = (void*)(G + 0x17af638); sw = (void*)(G + 0x904630);
  int e = 0; for (int a = 0x4d58f0; a < 0x4d5916; ++a) if (G[a] == 0x39 && G[a + 1] == 5) { int32_t d; memcpy(&d, G + a + 2, 4); *(LONG*)(G + a + 6 + d) = INT32_MIN; ++e; } CHECK(e == 1);   /* skip the one-time setup of the game */

  /* 1. before the DLL is there, free and resize are stock */
  CHECK(!GetModuleHandleW(L"WHMMMimalloc.dll")); void* before = raw(200); memset(before, 7, 200); gfree(raw(64)); blk b; gresize(1, &b, before, 900); before = b.p; CHECK(same(before, 200, 7));
  CHECK(!GetModuleHandleW(L"WHMMMimalloc.dll"));
  /* 2. the first allocation loads it, whoever makes it */
  HANDLE t[8]; go = CreateEventW(NULL, TRUE, FALSE, NULL); for (int i = 0; i < 8; ++i) CHECK(t[i] = CreateThread(0, 0, racer, (void*)(uintptr_t)i, 0, 0));
  SetEvent(go); CHECK(WaitForMultipleObjects(8, t, TRUE, 60000) == WAIT_OBJECT_0); for (int i = 0; i < 8; ++i) CloseHandle(t[i]);
  HMODULE dll = GetModuleHandleW(L"WHMMMimalloc.dll"); CHECK(!!dll == attached);
  if (dll) { region = (void*)GetProcAddress(dll, "mi_is_in_heap_region"); CHECK(region); CHECK(((int (*)(void))GetProcAddress(dll, "mi_version"))() == 30601); }
  int from_dll = 0; for (int i = 0; i < 8; ++i) for (int j = 0; j < 64; ++j) { CHECK(same(early[i][j], 40, (unsigned char)i)); from_dll += owned(early[i][j]); gfree(early[i][j]); }
  gfree(before); { void* p = gnew(40); CHECK(owned(p) == attached); gfree(p); }

  /* 3. sizes, alignment, contents, resize up/down/0/NULL, failure keeps the block */
  size_t z[] = {0, 1, 7, 8, 15, 16, 17, 31, 32, 33, 128, 129, 136, 137, 255, 256, 4095, 4096, 65536, 1048576, 0x100020, 40000000};
  for (int i = 0; i < sizeof z / 8; ++i) for (int st = 0; st < 2; ++st) {
    int mine = attached && !st; unsigned char* p = st ? raw(z[i]) : gnew(z[i]); CHECK(p && !((uintptr_t)p & 15) && owned(p) == mine); memset(p, 0x6b, z[i]);
    CHECK(gresize(1, &b, p, z[i] + 65536)->p); p = b.p; CHECK(owned(p) == mine && same(p, z[i], 0x6b));
    gresize(1, &b, p, 1); p = b.p; CHECK(p && !((uintptr_t)p & 15)); if (z[i]) CHECK(*p == 0x6b); gresize(1, &b, p, 0); CHECK(b.p); gfree(b.p);
  }
  gresize(7, &b, NULL, 128); CHECK(b.p && b.n == 7 && owned(b.p) == attached); memset(b.p, 0x3c, 128); void* keep = b.p;
  if (attached) { gresize(7, &b, keep, SIZE_MAX); CHECK(!b.p && !b.n && same(keep, 128, 0x3c)); } gfree(keep); gfree(NULL);

  /* 4. the delete family and the aligned helper of the game */
  free_fn del[2] = {(void*)(G + 0x53f910), (void*)(G + 0x5a2050)}; for (int i = 0; i < 2; ++i) { void* p = gnew(313); CHECK(p); del[i](p); del[i](NULL); }
  { alloc_fn anew = (void*)(G + 0x53ed84); unsigned char* p = anew(99); CHECK(owned(p) == attached); gfree(p); }
  unsigned al[] = {0, 1, 3, 4, 8, 16, 24, 32, 64, 256, 4096};
  for (int i = 0; i < 11; ++i) { unsigned a = al[i] < 4 ? 4 : al[i]; void* p = ((void* (*)(size_t, unsigned))(G + 0x61305c))(8319, al[i]); CHECK(p && !((uintptr_t)p % a) && owned(((void**)p)[-1]) == attached); memset(p, 1, 8319); ((free_fn)(G + 0x5b602c))(&p); }

  /* 5. eight threads */
  for (int i = 0; i < 8; ++i) CHECK(t[i] = CreateThread(0, 0, worker, (void*)(uintptr_t)i, 0, 0));
  CHECK(WaitForMultipleObjects(8, t, TRUE, 300000) == WAIT_OBJECT_0); for (int i = 0; i < SLOTS; ++i) if (ring[i].p) done(ring[i].p);

  /* 6. fibers: with the stock bytes put back the dirty value reaches the thread's TIB; with the fix it is 0 and Windows' loader works; everything else is the same */
  unsigned char *site = G + 0x7edd085, fix[11], was[] = {0x48, 0xc7, 0xc1, 1, 0, 0, 0, 0x48, 0x89, 0x08, 0xc3}, s1[0x130], s2[0x130]; make_fn make = (void*)(G + 0x9045c0); unsigned char* block = gnew(0x100020); CHECK(block);
  memcpy(fix, site, 11); CHECK(VirtualProtect(site, 11, PAGE_EXECUTE_READWRITE, &o)); memcpy(site, was, 11); FlushInstructionCache(GetCurrentProcess(), site, 11); void* c1 = fiber(block, make, s1); CHECK(seen == (void*)0xAAAAAAAAAAAAAAAAull);
  memcpy(site, fix, 11); FlushInstructionCache(GetCurrentProcess(), site, 11); use_loader = 1;
  for (int i = 0; i < 64; ++i) { CHECK(fiber(block, make, s2) == c1); CHECK(!seen && got > 0); } CHECK(!*(uint64_t*)(s2 + 0xb8)); memset(s1 + 0xb8, 0, 8); CHECK(!memcmp(s1, s2, 0x130)); gfree(block);
  printf("ok (%ls), %lld checks, %d of 512 racing first blocks from the DLL\n", argv[2], checks, from_dll);
  return 0;
}
