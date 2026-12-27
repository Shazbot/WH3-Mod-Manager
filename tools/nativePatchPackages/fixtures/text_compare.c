/* gcc -O2 -w text_compare.c -o f && ./f stock.exe patched.exe [cases]
   The real function 2d6adac of both files: the same element list, searched string and callee answers must give the same
   result object, the same calls to the two other functions it uses, and keep the nonvolatile registers. Heap strings end
   at an inaccessible page, so reading past a string's end faults. */
#include "image.h"
#include <unistd.h>
static u8*im[2];static u64 log_[2];static int cur;static long calls[2];static u64 lst[4];
static void mix(u64 x){log_[cur]=(log_[cur]^x)*0x100000001b3ull+(log_[cur]>>29);}
static A u64*get(u64 obj){mix(obj);return lst;}
static A int lookup(u64 ctx,u8 kind,u64 rsi,u32 zero,u32 v){calls[cur]++;mix(ctx);mix(kind);mix(rsi);mix(zero);mix(v);return (int)(((rsi>>4)*2654435761u>>7)%3)-1;}
static A void append(u32*list,u64*pair){mix(pair[0]);mix(pair[1]);list[0]+=(u32)pair[0]|1;list[1]++;*(u64*)(list+2)^=pair[1]*31+pair[0];}
/* calls fn(rcx,rdx,r8,r9) with marked nonvolatile registers and returns a mask of those that changed */
static u64 regs_bad;
static void call(void*fn,void*a,void*b,void*c,u64 d){static const u64 want[7]={0x1111,0x2222,0x3333,0x4444,0x5555,0x6666,0x7777};u64 got[7];
 static void*args[4];static void**argp;static u64*out;argp=args;args[0]=a;args[1]=b;args[2]=c;args[3]=(void*)d;out=got;static void*target;target=fn;static u64 saved;
 __asm__ volatile("push %%rbp\n push %%rbx\n push %%r12\n push %%r13\n push %%r14\n push %%r15\n mov %%rsp,%0\n and $-16,%%rsp\n sub $0x40,%%rsp\n"
  "mov $0x1111,%%rbx\n mov $0x2222,%%rbp\n mov $0x3333,%%rsi\n mov $0x4444,%%rdi\n mov $0x5555,%%r12\n mov $0x6666,%%r13\n mov $0x7777,%%r14\n mov %2,%%r15\n"
  "mov %3,%%rax\n mov 0(%%rax),%%rcx\n mov 8(%%rax),%%rdx\n mov 16(%%rax),%%r8\n mov 24(%%rax),%%r9\n call *%%r15\n"
  "mov %4,%%rax\n mov %%rbx,0(%%rax)\n mov %%rbp,8(%%rax)\n mov %%rsi,16(%%rax)\n mov %%rdi,24(%%rax)\n mov %%r12,32(%%rax)\n mov %%r13,40(%%rax)\n mov %%r14,48(%%rax)\n"
  "mov %0,%%rsp\n pop %%r15\n pop %%r14\n pop %%r13\n pop %%r12\n pop %%rbx\n pop %%rbp\n"
  :"+m"(saved),"+m"(out):"m"(target),"m"(argp),"m"(out):"rax","rcx","rdx","rsi","rdi","r8","r9","r10","r11","memory","cc");
 for(int i=0;i<7;i++)regs_bad+=got[i]!=want[i];}
typedef struct{u32 len,pad;u64 ptr;}S;
static u8*page;static int pageat;
/* a string of n bytes: inline (up to 15) or heap, the heap bytes placed against the guard page */
static void mk(S*s,const u8*text,int n,int inl){if(inl&&n<=15){u8*c=(u8*)s;for(int i=0;i<16;i++)c[i]=rnd();memcpy(c,text,n);c[15]=0x80|n;}
 else{pageat-=n;memcpy(page+pageat,text,n);s->len=n;s->pad=rnd();s->ptr=(u64)(page+pageat);}}
int main(int c,char**v){im[0]=load(v[1]);im[1]=load(v[2]);long N=c>3?atol(v[3]):400000,bad=0,equal=0,elements=0;
 for(int s=0;s<2;s++){jump(im[s]+0x1531264,get);jump(im[s]+0x1512290,lookup);jump(im[s]+0x1325ebc,append);}
 long pg=sysconf(_SC_PAGESIZE);u8*m=mmap(0,pg*17,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);mprotect(m+pg*16,pg,0);page=m;
 static u64 elem[64][8],*list[64],sub[64][16];static u8 ctx[0x400];
 for(long it=0;it<N;it++){pageat=pg*16;int n=rnd()%24;u8 want[64];int wl=rnd()%4?rnd()%18:rnd()%48;for(int i=0;i<wl;i++)want[i]=rnd()%3?'a':rnd();
  mk((S*)(ctx+0x3e0),want,wl,rnd()&1);
  for(int i=0;i<n;i++){u8 t[64];int l=wl;memcpy(t,want,wl);int k=rnd()%6;if(k==0&&wl)t[rnd()%wl]^=1<<rnd()%8;else if(k==1&&wl)l=rnd()%wl;else if(k==2){l=wl+1+rnd()%3;for(int j=wl;j<l;j++)t[j]='a';}else if(k==3&&wl)t[rnd()%2?0:wl-1]++;
   memset(elem[i],0,64);mk((S*)&elem[i][2],t,l,rnd()&1);elem[i][1]=rnd()%8?(u64)sub[i]:0;((u32*)sub[i])[17]=rnd();elem[i][4]=rnd()%3?0:0x9000+i;list[i]=elem[i];equal+=l==wl&&!memcmp(t,want,wl);}
  elements+=n;((u32*)lst)[3]=n;lst[2]=(u64)list;
  u64 out[2][3];for(cur=0;cur<2;cur++){log_[cur]=0;calls[cur]=0;memset(out[cur],0xa5,24);call(im[cur]+0x2d6adac,out[cur],(void*)0x1234,ctx,0x5678);}
  if(memcmp(out[0],out[1],24)||log_[0]!=log_[1]||calls[0]!=calls[1]){if(bad++<5)printf("DIFF case %ld: %lx/%lx/%lx against %lx/%lx/%lx\n",it,out[0][0],out[0][1],out[0][2],out[1][0],out[1][1],out[1][2]);}}
 printf("cases %ld elements %ld equal strings %ld, different %ld, changed registers %lu\n",N,elements,equal,bad,regs_bad);
 /* speed: 23 heap strings that all differ in their last byte */
 cur=0;pageat=pg*16;u8 w[20];memset(w,'a',20);mk((S*)(ctx+0x3e0),w,20,0);for(int i=0;i<23;i++){u8 t[20];memcpy(t,w,20);t[19]='b';mk((S*)&elem[i][2],t,20,0);list[i]=elem[i];}((u32*)lst)[3]=23;
 for(int k=0;k<2;k++)for(int s=0;s<2;s++){u64 out[3];double t=now();for(long i=0;i<1000000;i++)((A void(*)(u64*,u64,void*,u64))(im[s]+0x2d6adac))(out,1,ctx,2);printf("%s %.2f ns per element\n",s?"patched":"stock",(now()-t)*1000/23);}
 return bad||regs_bad;}
