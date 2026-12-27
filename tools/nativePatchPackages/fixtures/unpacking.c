/* gcc -O2 -w -pthread unpacking.c -o f && ./f stock.exe patched.exe corpus.bin <hex rva of the CRT malloc> [seed]
   Runs the real zstd wrapper of the stock EXE and the call target of the patched EXE on real pack data (corpus.bin: see corpus.py). */
#define _GNU_SOURCE
#include "image.h"
#include <pthread.h>
static u8*S,*N;static u8*C;static long CN;typedef A u32 (*W)(void*,const void*,u32,u32,u32,u32);static W stock,neu;
static __thread long fall;static __thread u64 trs;static u64 r_(){trs^=trs<<13;trs^=trs>>7;trs^=trs<<17;return trs;}
static A void*m_(u64 n){return malloc(n);}static A void f_(void*p){free(p);}static A u64 nop(void){return 0;}
static A u32 back(void*d,const void*s,u32 c,u32 z,u32 o,u32 l){fall++;return stock(d,s,c,z,o,l);}
typedef struct{u8*z;u32 n,u;}E;static E*e;static int en;static long maxu;
static u8*load_at(const char*p,u64 at){FILE*f=fopen(p,"rb");u8 h[8192];fread(h,1,8192,f);u32 x=*(u32*)(h+60);int c=*(u16*)(h+x+6),o=*(u16*)(h+x+20);u32 im=*(u32*)(h+x+24+56);
 u8*m=mmap((void*)at,im,7,MAP_PRIVATE|MAP_ANONYMOUS|MAP_NORESERVE|MAP_FIXED_NOREPLACE,-1,0);if(m!=(u8*)at){puts("address taken");exit(9);}u8*s=h+x+24+o;
 for(int i=0;i<c;i++,s+=40){u32 vs=*(u32*)(s+8),v=*(u32*)(s+12),r=*(u32*)(s+16),q=*(u32*)(s+20);if(r>100000000)continue;if(vs&&vs<r)r=vs;fseek(f,q,0);if(fread(m+v,1,r,f)!=r)exit(9);}fclose(f);return m;}
static volatile long bad,done,falls,parts,errs,more_,moreok;static int mode,TH;static double sec[2];static long dmg;static u64 SEED;
static void one(u8*a,u8*b,E*q,int kind){
  u32 cap=q->u,n=q->n,off=0,len=q->u;u8*z=q->z,*t=0;
  if(kind==1){off=r_()%3?0:r_()%(cap+1);len=r_()%4?r_()%(cap-off+1):r_()%5000;if(r_()%16==0)len=0;if(r_()%64==0)len=0xffffff00u+r_()%256;}
  if(kind==2){int k=r_()%6;t=malloc(n+64);memcpy(t,z,n);z=t;if(k==0)n=r_()%n;else if(k==1)for(int i=0;i<1+r_()%3;i++)t[4+r_()%(n-4)]^=1<<r_()%8;else if(k==2)cap=r_()%(cap+cap/4+2),len=r_()%2?cap:len;else if(k==3)n+=r_()%64;else if(k==4)t[4+r_()%12%(n-4)]=r_();else len=r_()%(cap+1),t[4+r_()%(n-4)]^=1<<r_()%8;}
  memset(a,0x5a,64);long top=cap+64;memset(a+(cap>300?cap-300:0),0x5a,cap>300?364:cap+64);memset(b+(cap>300?cap-300:0),0x5a,cap>300?364:cap+64);memset(b,0x5a,64);
  long f0=fall;u32 x=stock(a,z,cap,n,off,len),y=neu(b,z,cap,n,off,len);int w=x!=y||memcmp(a,b,x<cap?x:cap);for(int i=0;i<64;i++)w|=b[cap+i]!=0x5a;
  if(w&&kind==2&&y>x&&!memcmp(a,b,x)&&y==q->u&&cap==y&&0){__sync_fetch_and_add(&more_,1);u32 g=stock(a,q->z,q->u,q->n,0,q->u);if(g==q->u&&!memcmp(a,b,g))__sync_fetch_and_add(&moreok,1);w=0;}   /* damaged frame that stock gives up on half-way and the new code still reads: is the content the undamaged one? */
  if(kind==2&&x!=y)__sync_fetch_and_add(&dmg,1);   /* damaged data: both sides give wrong bytes, not necessarily the same ones */
  if(w&&__sync_fetch_and_add(&bad,1)<8)printf("DIFFERENT kind %d cap %u n %u off %u len %u -> %u %u\n",kind,cap,n,off,len,x,y);
  __sync_fetch_and_add(&done,1);__sync_fetch_and_add(&falls,fall-f0);if(kind==1&&x<cap)__sync_fetch_and_add(&parts,1);if(kind==2&&fall>f0)__sync_fetch_and_add(&errs,1);free(t);}
static int next_;static void*work(void*p){trs=(88172645463325252ull+SEED*1000003)*(2*(long)p+1);u8*a=malloc(maxu+maxu/4+4096),*b=malloc(maxu+maxu/4+4096);
  if(mode<3){for(;;){int i=__sync_fetch_and_add(&next_,1);if(i>=en*(mode==2?40:mode==1?4:1))break;one(a,b,e+i%en,mode);}}
  else for(;;){int i=__sync_fetch_and_add(&next_,1);if(i>=en)break;E*q=e+i;(mode==3?stock:neu)(a,q->z,q->u,q->n,0,q->u);}
  free(a);free(b);return 0;}
static double run(int m,int th){pthread_t t[64];mode=m;next_=0;double s=now();for(long i=0;i<th;i++)pthread_create(t+i,0,work,(void*)i);for(int i=0;i<th;i++)pthread_join(t[i],0);return now()-s;}
int main(int c,char**v){S=load(v[1]);N=load_at(v[2],0x140000000ull);FILE*f=fopen(v[3],"rb");fseek(f,0,2);CN=ftell(f);rewind(f);C=malloc(CN);fread(C,1,CN,f);fclose(f);if(c>5)SEED=atoi(v[5]);
 e=malloc(sizeof(E)*100000);long tu=0;for(long i=0;i<CN;){u32 n=*(u32*)(C+i),u=*(u32*)(C+i+4);e[en++]=(E){C+i+8,n,u};i+=8+n;tu+=u;if(u>maxu)maxu=u;}
 u32 MA=strtoul(v[4],0,16),FR=0x114448c;jump(S+MA,m_);jump(S+FR,f_);u32 q[]={0x4d8bd0,0x1348d58,0x4dad40,0x596780};for(int i=0;i<4;i++)jump(S+q[i],nop);
 stock=(W)(S+0x1357e5c);jump(N+0x1357e5c,back);neu=(W)(N+0x1347a65+*(int*)(N+0x1347a61));printf("%d frames, %ld MB unpacked, new code at %lx\n",en,tu>>20,(long)((u8*)neu-N));
 char*nm[]={"whole","part","damaged or odd"};for(int m=0;m<3;m++){done=falls=parts=errs=0;run(m,m==0?6:24);printf("%s: %ld calls, different %ld, handed to stock %ld, really partial %ld, read although stock gave up %ld (content right %ld)\n",nm[m],done,bad,falls,parts,more_,moreok);}
 for(int th=1;th<=6;th+=5)for(int k=0;k<3;k++){double a=run(3,th),b=run(4,th);printf("%d threads: stock %.3f s, new %.3f s (%.0f / %.0f MB/s)\n",th,a,b,tu/1e6/a,tu/1e6/b);}
 printf("damaged: return value different %ld\n",dmg);return bad!=0;}
