/* Runs the real stock and patched dispatcher (2493fd0) natively. args: stock.exe patched.exe */
#include "image.h"
typedef struct{u64 head;u32 cap,n;void**p;u32 pcap,pn;void**pp;uint16_t depth;}D;
_Static_assert(__builtin_offsetof(D,depth)==0x28,"");
typedef struct L{void**vt;int id;}L;
typedef A void(*Fn)(D*,void*);
static Fn run;static D d;static void*slots[4096],*pend[4096];static L pool[4096];static u64 h;static u32 fs;static int budget,calls;
static u32 frnd(){fs^=fs<<13;fs^=fs>>17;fs^=fs<<5;return fs;}
static void mix(u64 x){h=(h^x)*0x100000001b3ull;}
static A void cb(L*l,void*ctx){calls++;mix(l->id);mix((u64)ctx);mix(d.n);mix(d.depth);
 u32 cw=0;__asm__("stmxcsr %0":"=m"(cw));mix(cw);uint16_t f;__asm__("fnstcw %0":"=m"(f));mix(f);
 if(budget>0){budget--;u32 r=frnd()%16;if(r<3){for(u32 i=0;i<d.n;i++)if(d.p[i]==l){d.p[i]=0;break;}}
  else if(r<5&&d.pn<40){d.pp[d.pn++]=&pool[frnd()%4096];}else if(r==5&&d.depth<4)run(&d,(void*)((u64)ctx+1));}}
static A void quiet(L*l,void*c){calls++;}
static void*vt1[2]={0,cb},*vt2[2]={0,quiet};
static u64 one(Fn f,u32 seed){run=f;fs=seed*2654435761u|1;h=1469598103934665603ull;budget=frnd()%60;memset(&d,0,sizeof d);d.cap=d.pcap=4096;d.p=slots;d.pp=pend;d.n=frnd()%60;d.pn=frnd()%6;
 for(int i=0;i<4096;i++){pool[i].vt=vt1;pool[i].id=i;}for(u32 i=0;i<d.n;i++)slots[i]=frnd()%7?&pool[frnd()%4096]:0;for(u32 i=0;i<d.pn;i++)pend[i]=&pool[frnd()%4096];
 for(int k=0;k<3;k++)f(&d,(void*)(u64)(100+k*10));mix(d.n);mix(d.pn);mix(d.depth);for(u32 i=0;i<d.n;i++)mix(d.p[i]?((L*)d.p[i])->id+1:0);return h;}
static double tm(Fn f){struct timespec a,b;d.n=400;d.pn=0;d.depth=0;for(int i=0;i<400;i++){pool[i].vt=vt2;slots[i]=&pool[i];}clock_gettime(CLOCK_MONOTONIC,&a);for(int k=0;k<20000;k++)f(&d,0);clock_gettime(CLOCK_MONOTONIC,&b);return((b.tv_sec-a.tv_sec)*1e9+b.tv_nsec-a.tv_nsec)/(20000*400.);}
int main(int c,char**v){Fn s=(Fn)(load(v[1])+0x2493fd0),p=(Fn)(load(v[2])+0x2493fd0);int bad=0;long tot=0;
 for(u32 i=1;i<=200000;i++){calls=0;u64 x=one(s,i);int a=calls;calls=0;u64 y=one(p,i);tot+=a;if(x!=y||a!=calls){bad++;if(bad<4)printf("DIFF seed %u\n",i);}}
 printf("cases 200000 mismatches %d listener calls %ld\n",bad,tot);
 for(int k=0;k<3;k++)printf("ns per listener stock %.2f patched %.2f\n",tm(s),tm(p));return bad!=0;}
