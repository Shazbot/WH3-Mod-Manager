/* gcc -O2 -w read_ahead.c -o f && ./f stock.exe patched.exe <image size of stock>
   1. the real view function 6581e4 of both files with replaced Windows calls: same handle, access, offset, length and
      result object (file-mapping package);
   2. the two replaced call sites in the patched file: the same answer as 658378, and the hint is given for exactly the
      entry's bytes when it should be, with the function looked up once through the game's import slots;
   3. the same without PrefetchVirtualMemory (or without kernel32): no hint, same answer, one lookup. */
#include "image.h"
#include <sys/syscall.h>
static u8*im[4];static u32 info[16];static A void*sys(void){return info;}
static u64 log_[2][16];static int nl[2],cur,fail;static u64 hint[4];static int nh,misaligned,mode,lookups[2];
#define P(x) log_[cur][nl[cur]++]=(u64)(x)
#define ALIGNED() misaligned+=((u64)__builtin_frame_address(0)&15)!=0
static A void*va(void*a,u64 n,u32 t,u32 p){P(a);P(n);P(t);P(p);return (void*)(0x7f0000000000ull+0x1234000);}
static A int vf(void*a,u64 n,u32 t){P(a);P(n);P(t);return 1;}
static A void*mv(void*h,u32 acc,u32 hi,u32 lo,u64 n,void*b){P(h);P(acc);P(hi);P(lo);P(n);P(b);return fail?0:b;}
static u64 dir[8];static int nd;static A void*mvd(void*h,u32 acc,u32 hi,u32 lo,u64 n){dir[0]=(u64)h;dir[1]=acc;dir[2]=hi;dir[3]=lo;dir[4]=n;nd++;return fail?0:(void*)(0x7f0000000000ull+0x1240000);}
#define CLOBBER() do{u64*home=(u64*)__builtin_frame_address(0)+2;for(int i=0;i<4;i++)home[i]=0xdeadbeefdeadbeefull;\
 __asm__ volatile("mov $0x5555,%%rcx\n mov %%rcx,%%rdx\n mov %%rcx,%%r8\n mov %%rcx,%%r9\n mov %%rcx,%%r10\n mov %%rcx,%%r11\n":::"rcx","rdx","r8","r9","r10","r11");}while(0)
static A int pvm(u64 pr,u64 n,u64*r,u32 f){ALIGNED();hint[0]=pr;hint[1]=n;hint[2]=r[0];hint[3]=r[1];if(f)hint[0]=0;nh++;CLOBBER();return rnd()&1;}
static A void*gmh(const char*n){ALIGNED();lookups[0]++;if(strcmp(n,"kernel32"))exit(5);CLOBBER();return mode==2?0:(void*)0x7777;}
static A void*gpa(void*h,const char*n){ALIGNED();lookups[1]++;if(h!=(void*)0x7777||strcmp(n,"PrefetchVirtualMemory"))exit(5);CLOBBER();return mode==1?0:(void*)pvm;}
typedef A u64*(*Fn)(u64*,void*,u64,u64);
static u64 callsite(u8*to,u64 rbx,u64 r14){u64 r;__asm__ volatile("mov %1,%%r15\n push %%rbx\n push %%r14\n mov %2,%%rbx\n mov %3,%%r14\n mov %%rsp,%%r12\n and $-16,%%rsp\n sub $0x40,%%rsp\n mov %%rbx,%%r13\n call *%%r15\n"
 "cmp %%rbx,%%r13\n je 1f\n ud2\n1: mov %%r12,%%rsp\n pop %%r14\n pop %%rbx\n":"=a"(r):"r"(to),"r"(rbx),"r"(r14):"r12","r13","r15","rcx","rdx","r8","r9","r10","r11","rsi","rdi","memory","cc");return r&255;}
int main(int c,char**v){im[0]=load(v[1]);for(int i=1;i<4;i++)im[i]=load(v[2]);u64 stock_size=strtoull(v[3],0,16);info[10]=0x10000;long bad=0,n=0,h=0;
 for(int s=0;s<2;s++){jump(im[s]+0x6582f0,sys);*(void**)(im[s]+0x33ad858)=va;*(void**)(im[s]+0x33ad620)=mv;*(void**)(im[s]+0x33ad760)=mvd;
  u32 q=0x658285;u32 f=q+6+*(u32*)(im[s]+q+2);*(void**)(im[s]+f)=vf;f=0x129530f+6+*(u32*)(im[s]+0x129530f+2);*(void**)(im[s]+f)=sys;}
 for(long it=0;it<3000000;it++){u64 off=rnd()%(3ull<<30),sz=rnd()>>(36+rnd()%28);fail=rnd()%50==0;u64 r[2][3];nh=nd=0;
  for(cur=0;cur<2;cur++){nl[cur]=0;u64*x=((Fn)(im[cur]+0x6581e4))(r[cur],(void*)0x77,off,sz);bad+=x!=r[cur];}
  bad+=nh||nl[0]!=13||nl[1]!=0||nd!=(fail?2:1)||memcmp(log_[0]+7,dir,40);if(fail)bad+=r[0][0]!=r[1][0]||r[0][0];else bad+=r[0][1]-r[0][0]!=r[1][1]-r[1][0]||r[1][0]!=0x7f0001240000ull;bad+=r[0][2]!=r[1][2];n++;}
 printf("views %ld failed %ld\n",n,bad);
 /* 658378: per-thread once-guard and a stored byte (0 = SSD) */
 static u64 tls[64];static u8 teb[0x100];static u64*slots[1];slots[0]=tls;*(u64*)(teb+0x58)=(u64)slots;syscall(SYS_arch_prctl,0x1001,teb);*(u32*)((u8*)tls+0x18)=0x7fffffff;
 long total=0;
 for(mode=0;mode<3;mode++){u8*m=im[1+mode];*(void**)(m+0x33ad830)=gmh;*(void**)(m+0x33ad8b0)=gpa;
  u8*flag=m+0x65839f+*(int*)(m+0x65839a);u8*T[2];for(int k=0;k<2;k++){u32 a=k?0x1358ecd:0x65814a;T[k]=m+a+5+*(int*)(m+a+1);bad+=T[k]<m+stock_size;}
  lookups[0]=lookups[1]=0;n=h=0;long N=mode?2000000:12000000;
  for(long it=0;it<N;it++){u64 sz=rnd()>>(36+rnd()%28);if(it%7==0)sz=(u64[]){0,1,0x9fff,0xa000,0xa001,0x3ffffff,0x4000000,0x4000001,0xffffffff}[rnd()%9];
   u64 obj[3]={0x7f0001240000ull,0x7f0001240000ull+rnd()%65536,sz},*po=obj,rq[2]={rnd()%3?rnd()>>(36+rnd()%28):0,rnd()%9999};if(it%5==0)rq[0]=65534+rnd()%4;int k=rnd()&1,ssd=rnd()%8!=0;*flag=!ssd;nh=0;
   u64 a=callsite(T[k],k?(u64)obj:0x4242,k?(u64)rq:(u64)&po);bad+=a!=ssd;
   int want=!mode&&ssd&&sz>=0xa000&&sz<=0x4000000&&(!k||!rq[0]||rq[0]>=0x10000);bad+=nh!=want;if(nh)bad+=hint[0]!=~0ull||hint[1]!=1||hint[2]!=obj[1]||hint[3]!=sz;bad+=obj[2]!=sz;h+=nh;n++;}
  bad+=lookups[0]!=1||lookups[1]!=(mode==2?0:1);total+=n;
  printf("%s: call sites %ld hints %ld, lookups %d/%d, failed %ld\n",mode==0?"with the function":mode==1?"without PrefetchVirtualMemory":"without kernel32",n,h,lookups[0],lookups[1],bad);}
 bad+=misaligned;printf("calls %ld misaligned %d failed %ld\n",total,misaligned,bad);return bad!=0;}
