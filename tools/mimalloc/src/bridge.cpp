/* mimalloc 3.6.1 behind Warhammer III's general allocator. The launch patch `whmm.mimalloc` loads this DLL on the game's
   first allocation and calls WhmmMimallocAttach; the DLL itself contains no address of the game and changes nothing in it.
   New blocks come from mimalloc. A block that is not mimalloc's (allocated before the DLL was loaded, or by code that calls
   the stock malloc directly) goes back to the stock routines.
   mimalloc is compiled into this file, so that one page lookup serves both the ownership test and the free. That uses
   internal functions (mi_checked_ptr_page, mi_free_nonnull): check them when changing the mimalloc version. */
#include "static.c"
#define API extern "C" __declspec(dllexport)
typedef void (__cdecl *free_fn)(void*);
typedef void* (__cdecl *resize_fn)(void*, size_t);

static free_fn stock_free;
static resize_fn stock_resize;

/* Blocks of 16 bytes and more are aligned to 16 by mimalloc itself; smaller requests get 16. */
static mi_decl_forceinline void* get(size_t n) { return mi_malloc(n < 16 ? 16 : n); }

static void* __cdecl bridge_malloc(size_t n) { return get(n); }

static void __cdecl bridge_free(void* p) {
  mi_page_t* page = mi_checked_ptr_page(p);   /* NULL for NULL and for every address that is not mimalloc's */
  if mi_likely(page != NULL) mi_free_nonnull(p, page, NULL, true); else stock_free(p);
}

/* As in stock: size 0 keeps a small block, and a failure leaves the old block alone. */
static void* __cdecl bridge_realloc(void* p, size_t n) {
  if (p == NULL) return get(n);
  return mi_is_in_heap_region(p) ? mi_realloc_aligned(p, n ? n : 1, 16) : stock_resize(p, n);
}

/* The patch's three pointers; they are NULL, meaning "use the stock code", until this fills them in. */
typedef struct { void* volatile free; void* volatile malloc; void* volatile realloc; } slots_t;

API void __cdecl WhmmMimallocAttach(slots_t* slots, free_fn game_free, resize_fn game_resize) {
  stock_free = game_free;
  stock_resize = game_resize;
  /* free first: no thread may get a mimalloc block while another still frees through the stock code. */
  InterlockedExchangePointer(&slots->free, (void*)bridge_free);
  InterlockedExchangePointer(&slots->realloc, (void*)bridge_realloc);
  InterlockedExchangePointer(&slots->malloc, (void*)bridge_malloc);
}
