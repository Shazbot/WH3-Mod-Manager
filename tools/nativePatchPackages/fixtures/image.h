/* Maps the real EXE sections (no imports, no relocation: code is RIP-relative) so its functions can be called from Linux. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <time.h>
#include <sys/mman.h>
#define A __attribute__((ms_abi))
typedef uint8_t u8;typedef uint16_t u16;typedef uint32_t u32;typedef uint64_t u64;
static u8*load(const char*p){FILE*f=fopen(p,"rb");if(!f)exit(9);u8 h[8192];if(fread(h,1,8192,f)!=8192)exit(9);
 u32 e=*(u32*)(h+60);int c=*(u16*)(h+e+6),o=*(u16*)(h+e+20);u32 im=*(u32*)(h+e+24+56);
 u8*m=mmap(0,im,7,MAP_PRIVATE|MAP_ANONYMOUS|MAP_NORESERVE,-1,0);u8*s=h+e+24+o;
 for(int i=0;i<c;i++,s+=40){u32 vs=*(u32*)(s+8),v=*(u32*)(s+12),r=*(u32*)(s+16),q=*(u32*)(s+20);if(r>100000000)continue;/* .xcode not needed */
  if(vs&&vs<r)r=vs;fseek(f,q,0);if(fread(m+v,1,r,f)!=r)exit(9);}fclose(f);return m;}
static void jump(u8*at,void*to){at[0]=0x48;at[1]=0xb8;memcpy(at+2,&to,8);at[10]=0xff;at[11]=0xe0;}
static u64 rs=88172645463325252ull;static u64 rnd(){rs^=rs<<13;rs^=rs>>7;rs^=rs<<17;return rs;}
static double now(){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec+t.tv_nsec*1e-9;}
