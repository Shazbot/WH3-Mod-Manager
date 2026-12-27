/* Replacement for the game's zstd wrapper 1357e5c (9.0.6): same arguments, same bytes, same return value, with zstd 1.5.6 instead of the game's old decoder.
   Everything it does not handle, and every error, goes to the stock wrapper, which then does the whole job again from the start.
   No allocation, no writable data of its own: decoder states come from a fixed pool in the EXE's added data section. */
#define ZSTD_STATIC_LINKING_ONLY
#define ZSTD_DISABLE_ASM 1
#define DYNAMIC_BMI2 1
#define ZSTD_TRACE 0
#define ZSTD_LEGACY_SUPPORT 0
#define ZSTD_STRIP_ERROR_STRINGS 1
#define DEBUGLEVEL 0
#define XXH_NAMESPACE wh3_
#define ZSTDLIB_VISIBLE
#define ZSTDERRORLIB_VISIBLE
#include "src/common/zstd_deps.h"
#include "src/common/entropy_common.c"
#include "src/common/error_private.c"
#include "src/common/fse_decompress.c"
#include "src/common/xxhash.c"
#include "src/common/zstd_common.c"
#include "src/decompress/huf_decompress.c"
#include "src/decompress/zstd_ddict.c"
#include "src/decompress/zstd_decompress.c"
#include "src/decompress/zstd_decompress_block.c"
/* the game's own memcpy (also right for overlapping blocks) and memset */
__asm__(".globl memcpy\n.globl memmove\n.globl memset\nmemcpy:\nmemmove:\n movabsq $0x141125040,%rax\n jmp *%rax\n .balign 16\nmemset:\n movabsq $0x1411265C0,%rax\n jmp *%rax\n");
#define SLOTS 16
#define SLOT_BYTES 98304
typedef struct { volatile int busy[SLOTS]; unsigned long long n[8]; char mem[SLOTS][SLOT_BYTES]; } pool_t;
_Static_assert(sizeof(pool_t)==16*98304+128,"pool");
_Static_assert(sizeof(ZSTD_DCtx)<=SLOT_BYTES,"slot");
typedef unsigned (*stock_t)(void*,const void*,unsigned,unsigned,unsigned,unsigned);
#define ADD(i,v) __atomic_fetch_add(&p->n[i],(v),__ATOMIC_RELAXED)
/* counters n[]: 0 calls and 1 bytes by the new decoder (2 of the calls partial); to stock: 3 calls, 4 bytes, because 5 header or arguments, 6 no free slot, 7 decoding failed */
#define STOCK 0x141357E5Cull                /* the stock wrapper, unchanged; only its one caller (1347a60) is redirected */
static size_t partial(ZSTD_DCtx*d,char*dst,size_t cap,const char*src,size_t size,size_t want) {
  size_t out=0,in=0,r=ZSTD_decompressBegin(d);
  if(ZSTD_isError(r)) return r;
  while(out<=want) {                 /* also when out==want: stock has then already decoded the next block, and reports an error in it */
    size_t n=ZSTD_nextSrcSizeToDecompress(d);
    if(!n||n>size-in) return (size_t)-1;
    r=ZSTD_decompressContinue(d,dst+out,cap-out,src+in,n);
    if(ZSTD_isError(r)) return r;
    in+=n;out+=r;
  }
  return out;
}
__attribute__((used)) unsigned wh3_zstd(void*dst,const void*src,unsigned cap,unsigned size,unsigned off,unsigned len) {
  pool_t*p;__asm__("movabsq $0x1122334455667788,%0":"=r"(p)); /* address set by patch.py; asm keeps it in one piece */
  ZSTD_frameHeader h;unsigned s,why=5,want=off+len;
  if(want>cap) want=cap;                                            /* like stock: 32-bit sum, then the smaller one */
  if(cap&&want&&want>=off&&!ZSTD_getFrameHeader(&h,src,size)&&h.frameType==ZSTD_frame&&!h.dictID&&(h.frameContentSize==cap||h.frameContentSize==ZSTD_CONTENTSIZE_UNKNOWN)&&   /* most large files do not state it */
     h.windowSize>=cap&&h.windowSize<=(1u<<27)) {   /* window >= output: stock's ring buffer never wraps, so damaged data is judged alike */
    unsigned full=(len==0||off+len>=cap)?131072:1024;               /* stock output step */
    unsigned long long stop=((unsigned long long)want+full-1)/full*full;if(stop>cap) stop=cap;
    why=6;
    for(s=0;s<SLOTS;s++) if(!p->busy[s]&&!__atomic_exchange_n(&p->busy[s],1,__ATOMIC_ACQUIRE)) {
      size_t r=(size_t)-1;why=7;ZSTD_DCtx*d=ZSTD_initStaticDCtx(p->mem[s],SLOT_BYTES);
      if(d) {
        if(stop==cap) {size_t n=ZSTD_findFrameCompressedSize(src,size);if(!ZSTD_isError(n)) {r=ZSTD_decompressDCtx(d,dst,cap,src,n);if(r!=cap) r=(size_t)-1;}}
        else {r=partial(d,dst,cap,src,size,stop);if(!ZSTD_isError(r)&&r>=stop) r=stop;}
      }
      __atomic_store_n(&p->busy[s],0,__ATOMIC_RELEASE);
      if(!ZSTD_isError(r)) {ADD(0,1);ADD(1,r);if(stop<cap) ADD(2,1);return (unsigned)r;}
      break;
    }
  }
  ADD(3,1);ADD(4,want);ADD(why,1);
  return ((stock_t)STOCK)(dst,src,cap,size,off,len);
}
