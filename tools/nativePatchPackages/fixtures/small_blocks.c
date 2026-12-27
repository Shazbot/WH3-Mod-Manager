#define _GNU_SOURCE
/* gcc -O2 -w -pthread small_blocks.c -o f && ./f <exe> <mode> <seed> [n]
   Modes: mix, churn, imbalance, dfree, cap, detach, tlsfail, tlshigh, grow (GAP=1: pieces never touch), bench.
   Runs the game's real malloc (4d58f0 -> 4d59a0), realloc (17b23dc) and free (52eeb0) with its real dlmalloc and lock,
   on threads with their own TEB and a TLS block copied from the EXE's template; thread exit runs the game's TLS
   callback 111bc38 (reason 3), which the patched image hooks. Works on stock too. tlsfail/tlshigh: TlsAlloc returns no
   index / index 64, and the cache must stay off. SLOT=n picks the index TlsAlloc returns (default 7). */
#include "image.h"
#include <pthread.h>
#include <sys/syscall.h>
#include <sched.h>
#include <sys/prctl.h>
enum{GM=0x3f69b70,DIR=0x394bc00,TLSALLOC=0x33ad878,TLSCB=0x111bc38,GUARDCALL=0x33ae898,CRTFREE=0x114448c};static const u64 IB=0x140000000ull;
static u8*m;static int patched;static u32 slot=7;static volatile int tlscalls;
static A u32 tlsalloc(void){__atomic_fetch_add(&tlscalls,1,5);sched_yield();return slot;}static pthread_mutex_t mu=PTHREAD_MUTEX_INITIALIZER;
static u64 gap;static u8*ar;static u64 top,vmbytes;enum{MB=65536};static const u64 ARENA=1ull<<36;typedef struct{u64 a,z;int used;}V;static V v[200000];static int nv;
static A void*va(void*a,u64 z,u32 t,u32 p){z=(z+4095)&~4095ull;pthread_mutex_lock(&mu);u64 r=0;for(int i=0;i<nv;i++)if(!v[i].used&&v[i].z==z){v[i].used=1;r=v[i].a;break;}
 if(!r){r=(u64)ar+top;top+=((z+MB-1)&~(u64)(MB-1))+gap;if(top>ARENA||nv>=200000){puts("arena full");_exit(3);}v[nv].a=r;v[nv].z=z;v[nv++].used=1;}vmbytes+=z;pthread_mutex_unlock(&mu);return(void*)r;}
static A int vf(void*a,u64 z,u32 t){pthread_mutex_lock(&mu);for(int i=0;i<nv;i++)if(v[i].a==(u64)a&&v[i].used){v[i].used=0;vmbytes-=v[i].z;madvise(a,v[i].z,MADV_DONTNEED);pthread_mutex_unlock(&mu);return 1;}puts("bad VirtualFree");_exit(3);}
static A u64 vq(void*a,u64*b,u64 n){for(int i=0;i<nv;i++)if(v[i].used&&(u64)a>=v[i].a&&(u64)a<v[i].a+v[i].z){b[0]=(u64)a;b[1]=v[i].a;b[3]=v[i].a+v[i].z-(u64)a;*(u32*)(b+4)=0x1000;return 48;}return 0;}
static A void si(u32*b){memset(b,0,48);b[1]=4096;b[10]=MB;}static A u32 tick(){return 12345;}static A u32 slp(u32 a,int b){sched_yield();return 0;}
typedef A void*(*Mf)(u64);typedef A void(*Ff)(void*);typedef A void*(*Rf)(void*,u64);typedef A void(*Cb)(void*,u32,void*);static Mf mf;static Ff ff;static Rf rf;static Cb ex;
typedef struct{u8 teb[0x2000];void*arr[4];u8*tls,*raw;}T;static __thread T*me;static void fail(const char*s);
/* the cache's per-thread value: TEB.TlsSlots[slot]: 0 nothing, 1 closed, else the eight lists */
static u64 value(void){return slot<64?*(u64*)(me->teb+0x1480+8*slot):0;}
static void enter(){T*t=calloc(1,sizeof(T));u64*d=(u64*)(m+DIR);u64 z=d[1]-d[0];t->raw=malloc(z+64);t->tls=(u8*)(((u64)t->raw+31)&~31ull);memcpy(t->tls,m+d[0]-IB,z);*(int*)(t->tls+0x18)=0x7fffffff;t->arr[0]=t->tls;*(void**)(t->teb+0x58)=t->arr;*(u32*)(t->teb+0x48)=1000;syscall(SYS_arch_prctl,0x1001,t->teb);me=t;}
static A void nothing(void*p);
/* detach: run the game's TLS callback; its destructor list calls `destructor`, then frees the list node */
static void leave(){u64*node=calloc(8,8);node[0]=1;node[2]=(u64)nothing;*(u64**)(me->tls+0x20)=node;((A void(*)(void*,u32,void*))(m+TLSCB))(m,3,0);
 if(patched&&slot<64&&tlscalls&&value()!=1)fail("cache not closed after detach");
 if(!patched&&value())fail("slot written");free(me->raw);free(me);me=0;}
static void fail(const char*s){printf("FAIL %s\n",s);fflush(stdout);_exit(1);}
/* cached lists of the calling thread: counts right and bounded */
static long held(){long n=0;u64 v=value();if(!patched){if(v)fail("slot written");return 0;}if(v<2)return 0;u64*q=(u64*)v;for(int c=0;c<8;c++){long k=0;for(u64*p=(u64*)q[2*c];p;p=(u64*)*p){if((p[-1]&~7ull)!=32+16*c||++k>200000)fail("list");}if(k!=(int)q[2*c+1])fail("count");if(k>1024)fail("list longer than the cap");n+=k;}return n;}
/* walks every segment of the heap: neighbours must agree; returns blocks in use */
static long walk(){u64*g=(u64*)(m+GM);u64 tp=g[5];long used=0;for(u64*s=(u64*)(m+GM+0x378);s;s=(u64*)s[2]){u64 a=s[0],e=s[0]+s[1];int prev=1;while(a<e&&a!=tp){u64 h=*(u64*)(a+8),z=h&~7ull;if(h==11)break;if(z<32||a+z>e)fail("heap walk: size");if((h&1)!=prev)fail("heap walk: previous-in-use bit");prev=h>>1&1;
   if(prev){int rec=0;for(u64*r=(u64*)(m+GM+0x378);r;r=(u64*)r[2])rec|=(u64)r==a+16;used+=!rec;}else if(*(u64*)(a+z)!=z&&a+z!=tp)fail("heap walk: free size");a+=z;}}return used;}
typedef struct{u8*p;u32 n;u32 tag;}B;
static void put(B*b,u64 r){u64 h=((u64*)b->p)[-1];if((u64)b->p&15)fail("alignment");if((h&~7ull)<b->n+8||!(h&2)&&((h&3)||b->n<130000)){printf("n %u header %lx\n",b->n,h);fail("block header");}b->tag=r>>32|1;u32 k=b->n>7?(r&3?b->n/4:1):0;for(u32 i=0;i<k;i++)((u32*)b->p)[i]=b->tag+i;/* 1 of 4 blocks keeps old contents after its first word */
 if(!(r&3))b->tag|=0;b->tag=b->tag;}
static void chk(B*b,int full){if(b->n>7){u32 k=full?b->n/4:1;for(u32 i=0;i<k;i++)if(((u32*)b->p)[i]!=b->tag+i)fail("contents");}}
static u32 size(u64 r){u32 k=r%100;r>>=8;return k<30?r%25:k<85?r%140:k<97?r%2000:k<99?r%60000:r%900000;}
enum{K=4000};typedef struct{B b[K];u8 full[K];u64 s;long ops;}W;
#define R (w->s^=w->s<<13,w->s^=w->s>>7,w->s^=w->s<<17)
static B xb[1<<16];static u8 xf[1<<16];static pthread_spinlock_t xl[1<<16];
static void*mix(void*x){W*w=x;enter();for(long i=0;i<w->ops;i++){u64 r=R;int k=r%K;B*b=w->b+k;u64 q=r>>32;
  if(b->p&&q%10<2){u32 n=size(R);int f=w->full[k];chk(b,f);u8*p=rf(b->p,n);if(!p)fail("realloc null");u32 c=n<b->n?n:b->n;if(c>7){u32 e=f?c/4:1;for(u32 j=0;j<e;j++)if(((u32*)p)[j]!=b->tag+j)fail("realloc contents");}b->p=p;b->n=n;r=R;w->full[k]=(r&3)!=0;put(b,r);}
  else if(b->p&&q%10<4){int s=R&65535;pthread_spin_lock(xl+s);B t=xb[s];u8 tf=xf[s];xb[s]=*b;xf[s]=w->full[k];pthread_spin_unlock(xl+s);*b=t;w->full[k]=tf;}   /* hand over to other threads */
  else if(b->p){chk(b,w->full[k]);ff(b->p);b->p=0;}
  else{b->n=size(R);b->p=mf(b->n);if(!b->p)fail("malloc null");r=R;w->full[k]=(r&3)!=0;put(b,r);}
  if(i%50000==0)held();if(q%100000==0)ff(0);}
 held();for(int k=0;k<K;k++)if(w->b[k].p){chk(w->b+k,w->full[k]);ff(w->b[k].p);w->b[k].p=0;}held();leave();return 0;}
static void threads(int n,void*(*f)(void*),long ops,u64 seed){pthread_t t[64];static W*w[64];for(int i=0;i<n;i++){w[i]=calloc(1,sizeof(W));w[i]->s=(seed+i+1)*0x9E3779B97F4A7C15ull|1;w[i]->ops=ops;pthread_create(t+i,0,f,w[i]);}for(int i=0;i<n;i++){pthread_join(t[i],0);free(w[i]);}}
static void drain(){for(int i=0;i<65536;i++)if(xb[i].p){chk(xb+i,xf[i]);ff(xb[i].p);xb[i].p=0;}}
/* producer/consumer: one side only allocates, the other only frees */
static u8*volatile ring[4096];static volatile long wr,rd_;static long peak;
static void*prod(void*x){W*w=x;enter();for(long i=0;i<w->ops;i++){while(i-__atomic_load_n(&rd_,5)>=4096)sched_yield();u32 n=16+R%120;u8*p=mf(n);*(u32*)p=n;memset(p+4,(u8)n,n-4);ring[i&4095]=p;__atomic_store_n(&wr,i+1,5);}held();leave();return 0;}
static void*cons(void*x){W*w=x;enter();for(long i=0;i<w->ops;i++){while(__atomic_load_n(&wr,5)<=i)sched_yield();u8*p=ring[i&4095];u32 n=*(u32*)p;if(p[n-1]!=(u8)n)fail("ring contents");ff(p);__atomic_store_n(&rd_,i+1,5);if(i%100000==0)held();}held();leave();return 0;}
/* like the hot parallel job: many small maps built and freed */
static int nodes=60;static void*job(void*x){W*w=x;enter();void*p[4096];for(long i=0;i<w->ops;i++){for(int k=0;k<nodes;k++){u64*q=mf(k%3?0x20:0x30);q[0]=k;p[k]=q;for(volatile int z=0;z<8;z++);}for(int k=0;k<nodes;k++)ff(p[k]);}leave();return 0;}
static A void nothing(void*p){}
static long destroyed;
/* a thread_local destructor that frees and allocates after the cache was flushed: everything must reach the heap */
static void after_exit_body(void){if(patched&&tlscalls&&slot<64&&value()!=1)fail("destructor ran before the flush");u8*p=mf(64),*q=mf(64);if(!p||!q||p==q)fail("malloc after detach");memset(p,1,64);memset(q,2,64);ff(p);ff(q);u8*r=mf(64);memset(r,3,64);ff(r);__atomic_fetch_add(&destroyed,1,5);}
static A void destructor(void){after_exit_body();}
/* what a thread does right around its detach */
static void*detach(void*x){W*w=x;enter();for(long i=0;i<w->ops;i++){void*p[300];for(int k=0;k<300;k++){p[k]=mf(k%144);}for(int k=0;k<300;k++)ff(p[k]);}
 u8*late[64];for(int k=0;k<64;k++)late[k]=mf(48);for(int k=0;k<32;k++)ff(late[k]);held();
 u64*node=calloc(8,8);node[0]=1;node[2]=(u64)destructor;*(u64**)(me->tls+0x20)=node;((A void(*)(void*,u32,void*))(m+TLSCB))(m,3,0);
 if(patched&&value()!=1)fail("cache not closed after detach");
 for(int k=32;k<64;k++)ff(late[k]);u8*p=mf(48);ff(p);if(patched&&value()!=1)fail("cache reopened");free(me->raw);free(me);me=0;return 0;}
int main(int c,char**a){prctl(PR_SET_DUMPABLE,0);alarm(c>5?atoi(a[5]):150);setvbuf(stdout,0,_IOLBF,0);if(getenv("SLOT"))slot=atoi(getenv("SLOT"));m=load(a[1]);char*mode=a[2];gap=getenv("GAP")?65536:0; /* GAP=1: pieces never touch, as when others allocate in between */u64 seed=strtoull(a[3],0,0);long n=c>4?atol(a[4]):1000000;ar=mmap(0,ARENA+MB,3,MAP_PRIVATE|MAP_ANONYMOUS|MAP_NORESERVE,-1,0);ar=(u8*)(((u64)ar+MB-1)&~(u64)(MB-1));
 *(void**)(m+0x33ad858)=va;*(void**)(m+0x33ad8f8)=vf;*(void**)(m+0x33ad610)=vq;*(void**)(m+0x33ad9a8)=si;*(void**)(m+0x33ad800)=tick;*(void**)(m+0x33ad9c0)=slp;
 if(!strcmp(mode,"tlsfail"))slot=0xffffffffu;if(!strcmp(mode,"tlshigh"))slot=64;
 *(void**)(m+TLSALLOC)=tlsalloc;patched=m[0x52eeb0]==0xe9;
 /* the callback's indirect call goes through the guard dispatcher (jmp rax); its node is freed by the CRT */
 u8*guard=mmap(0,4096,7,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);guard[0]=0xff;guard[1]=0xe0;*(void**)(m+GUARDCALL)=guard;jump(m+CRTFREE,nothing);
 mf=(Mf)(m+0x4d58f0);ff=(Ff)(m+0x52eeb0);rf=(Rf)(m+0x17b23dc);for(int i=0;i<65536;i++)pthread_spin_init(xl+i,0);
 if(!strncmp(mode,"bench-pause",11)){int k=atoi(mode+11);u8*q=m+0x17b1de6;u8*e=m+0x17b1e01;memset(q,0x90,e-q);for(int i=0;i<k;i++){q[2*i]=0xf3;q[2*i+1]=0x90;}u8 t[]={0xf7,0xc7,0xff,7,0,0,0x75,0};memcpy(e-8,t,8);e[-1]=(u8)(0x17b1dd3-0x17b1e01);}
 enter();double t0=now();
 if(!strcmp(mode,"mix")){for(int r=0;r<3;r++){threads(6,mix,n,seed*100+r);drain();}}
 else if(!strcmp(mode,"shrink")){u8*z=mf(10),*p=mf(300000);printf("300000: header %lx",((u64*)p)[-1]);p=rf(p,198065);printf(", shrunk to 198065: header %lx\n",((u64*)p)[-1]);ff(p);ff(z);}   /* why 130000 above: stock keeps a directly mapped block when it shrinks a little */
 else if(!strcmp(mode,"churn")){for(int r=0;r<n;r++){threads(8,mix,3000,seed*100000+r);if(r%10==9)drain();}}
 else if(!strcmp(mode,"imbalance")){pthread_t p,q;W*w=calloc(2,sizeof(W));w[0].s=w[1].s=seed|1;w[0].ops=w[1].ops=n;pthread_create(&p,0,prod,w);pthread_create(&q,0,cons,w+1);pthread_join(p,0);pthread_join(q,0);}
 else if(!strcmp(mode,"tlsfail")||!strcmp(mode,"tlshigh")){for(int r=0;r<2;r++){threads(6,mix,n,seed*100+r);drain();}for(int i=64;i<80;i++)if(*(u64*)(me->teb+0x1480+8*i))fail("wrote outside the slots");if(patched&&tlscalls!=1)fail("TlsAlloc not called exactly once");printf("cache off: ");}
 else if(!strcmp(mode,"detach")){ff(mf(64));/* set up, as the first allocation of a process does: a thread detaching during that one TlsAlloc is not closed */for(int r=0;r<n;r++)threads(8,detach,20,seed+r);if(destroyed!=8*n)fail("destructors did not run");printf("%ld destructors ran after the flush; ",destroyed);}
 /* many more frees of one size than a list may hold */
 else if(!strcmp(mode,"cap")){static u8*k[5000];for(int r=0;r<n;r++){for(int i=0;i<5000;i++)k[i]=mf(64);for(int i=0;i<5000;i++)ff(k[i]);held();}if(patched&&held()<1024)fail("cap not reached");}
 else if(!strcmp(mode,"dfree")){u8*k[3000];for(int r=0;r<n;r++){for(int i=0;i<3000;i++){k[i]=mf(40+i%90);memset(k[i],i,40);}for(int i=0;i<3000;i+=2){ff(k[i]);ff(k[i]);if(i>100)ff(k[i-100]);}for(int i=0;i<3000;i+=2){k[i]=mf(40+i%90);memset(k[i],i,40);}for(int i=0;i<3000;i++)for(int j=0;j<40;j++)if(k[i][j]!=(u8)i)fail("double free changed a live block");for(int i=0;i<3000;i++)ff(k[i]);held();}}
 /* grow: allocates n MB of mixed blocks like a load does, frees a fifth of them on the way, then everything */
 else if(!strcmp(mode,"grow")){long N=n*1048576/330,k=0;u8**p=malloc(N*8);u64 s=seed*77+1;double t=now();for(long i=0;i<N;i++){s^=s<<13;s^=s>>7;s^=s<<17;u32 z=s%100<90?16+(s>>9)%300:(s>>9)%3000;if((s>>50)%600==0)z=60000+(s>>9)%150000;p[k]=mf(z);*p[k]=1;k++;if((s>>40)%5==0){long j=(s>>20)%k;ff(p[j]);p[j]=p[--k];}}
   u64*g=(u64*)(m+GM);long sg=0;for(u64*q=(u64*)(m+GM+0x378);q;q=(u64*)q[2])sg++;printf("grow: %.2f s, %ld pieces, heap %lu MB\n",now()-t,sg,g[0x358/8]>>20);t=now();for(long i=0;i<k;i++)ff(p[i]);printf("free all: %.2f s, heap then %lu MB\n",now()-t,g[0x358/8]>>20);}
 else{int T_[]={1,2,4,6};for(int q=0;q<4;q++){double b=1e9;for(int r=0;r<5;r++){double t=now();threads(T_[q],job,n/nodes,1);double x=now()-t;if(x<b)b=x;}printf("%d threads: %.1f ns per malloc+free and thread\n",T_[q],b*1e9/n);}}
 leave();if(patched&&slot<64&&tlscalls!=1)fail("TlsAlloc not called exactly once");long u=walk();u64*g=(u64*)(m+GM);printf("%s %s: blocks left in use %ld, heap %lu MB, peak %lu MB, %.1f s\n",patched?"cache":"no cache",mode,u,g[0x358/8]>>20,g[0x360/8]>>20,now()-t0);if(u)fail("blocks leaked");puts("ok");return 0;}
