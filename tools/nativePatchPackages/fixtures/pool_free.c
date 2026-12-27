#define _GNU_SOURCE
/* gcc -O2 -w -pthread fixture.c -o /tmp/pf && /tmp/pf stock.exe patched.exe <seed> <ops> [noclear]
   Drives the real pool alloc 2a8339c, free 2a8fd1c and reset 2a90b8c of both files with the same operations over two identical
   deterministic general heaps, and compares every address, every fallback free, all chunk lists and all free lists. */
#include "image.h"
#include <pthread.h>
#include <sys/syscall.h>
#define POOLS 0x3f8a7b8
typedef struct{u32 rec,p;u8 cs[40];u32 lock,p2;u64 head,tag,chunks;u32 n,p3;}Pool;_Static_assert(sizeof(Pool)==0x58,"");
typedef A void*(*Al)(u64);typedef A void(*Fr)(void*,u64);typedef A void(*Rs)(void);
enum{ARENA=3u<<30};
typedef struct{u8*im,*ar;struct{u32 off,sz;}*fl;int nf;u32 top;u64 log;long frees;}H;static H h[2];static int cur;static int threaded;static pthread_mutex_t mu=PTHREAD_MUTEX_INITIALIZER;
static void mix(H*a,u64 x){a->log=(a->log^x)*0x100000001b3ull+(a->log>>40);}
/* takes a pseudo-random free block (same choice on both sides) and carves it, so memory of dropped chunks is soon reused for other sizes */
static A void*gm(u64 z){H*a=h+cur;if(threaded){pthread_mutex_lock(&mu);}z=(z+31)&~15ull;u32 o=0;int st=a->nf?a->log%a->nf:0;for(int i=st;i>=0&&i>st-200;i--)if(a->fl[i].sz>=z){o=a->fl[i].off;a->fl[i].off+=z;a->fl[i].sz-=z;if(!a->fl[i].sz)a->fl[i]=a->fl[--a->nf];break;}
 if(!o){o=a->top;a->top+=z;if(a->top>ARENA-(1<<20)){puts("arena full");exit(3);}}*(u64*)(a->ar+o)=z;mix(a,o+1);if(threaded)pthread_mutex_unlock(&mu);return a->ar+o+16;}
static A void gf(void*p){H*a=h+cur;if(!p){mix(a,3);return;}if(threaded)pthread_mutex_lock(&mu);u32 o=(u8*)p-a->ar-16;mix(a,o+2);a->frees++;if(a->nf<1<<20){a->fl[a->nf].off=o;a->fl[a->nf++].sz=*(u64*)(a->ar+o);}if(threaded)pthread_mutex_unlock(&mu);}
static A u64 nop(){return 0;}
static pthread_mutex_t cs=PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP;static A void enter(void*c){pthread_mutex_lock(&cs);}static A void leave(void*c){pthread_mutex_unlock(&cs);}
static void slot(u8*m,u32 at,void*f){*(void**)(m+at+6+*(int*)(m+at+2))=f;}
static A void hdr(int*g){*g=-1;}
static u8 teb[4096],tlsb[4096];static void*tlsa[4]={tlsb};
static void prep(int s,char*p,int noclear){H*a=h+s;a->im=load(p);u8*m=a->im;a->ar=mmap(0,ARENA,3,MAP_PRIVATE|MAP_ANONYMOUS|MAP_NORESERVE,-1,0);a->fl=malloc(16<<20);a->top=4096;
 u32 R[][2]={{0x2a9ced0,0x2a9d73c},{0x2a8339c,0x2a88acc},{0x2a90a9c,0x2a90b3b},{0x2a6ca74,0x2a6d2e4}};
 for(int r=0;r<4;r++)for(u32 i=R[r][0];i<R[r][1];i++){int k=m[i]==0xff&&(m[i+1]==0x15||m[i+1]==0x25);if(!k)continue;u32 t=i+6+*(int*)(m+i+2);if(t>=54185984&&t<54210000&&*(u64*)(m+t)<0x10000000)*(void**)(m+t)=nop;}
 slot(m,0x2a83467,enter);slot(m,0x2a83584,leave);slot(m,0x2a90abc,enter);slot(m,0x2a90b35,leave);
 jump(m+0x111b45c,hdr);jump(m+0x111b3fc,nop);jump(m+0x111ba20,nop);m[0x111be00]=0xc3;
 *(void**)(teb+0x58)=tlsa;*(int*)(tlsb+0x18)=0x80000000;syscall(SYS_arch_prctl,0x1001,teb);
 ((A void*(*)())(m+0x2a9ced0))();u8 g[]={0x48,0x8d,5,0,0,0,0,0xc3};*(int*)(g+3)=POOLS-(0x2a9ced0+7);memcpy(m+0x2a9ced0,g,8);
 jump(m+0x4d58f0,gm);jump(m+0x5a2050,gf);jump(m+0x17875c8,gf);
 if(noclear&&s){u8 o[]={0x4d,0x85,0xf6,0x74,0x1c};memcpy(m+0x2a90ad0,o,5);}}
static u64 rel(H*a,u64 p){return p?p-(u64)a->ar:0;}
static int same(){Pool*p=(Pool*)(h[0].im+POOLS),*q=(Pool*)(h[1].im+POOLS);for(int i=0;i<58;i++){if(p[i].n!=q[i].n||p[i].tag!=q[i].tag||p[i].lock||q[i].lock||p[i].rec!=q[i].rec)return 0;
 u64 x=p[i].chunks,y=q[i].chunks;while(x||y){if(rel(h,x)!=rel(h+1,y)||rel(h,*(u64*)x)!=rel(h+1,*(u64*)y))return 0;x=((u64*)x)[1];y=((u64*)y)[1];}
 x=p[i].head;y=q[i].head;while(x||y){if(rel(h,x)!=rel(h+1,y))return 0;x=*(u64*)x;y=*(u64*)y;}}return 1;}
typedef struct{void*p[2];u32 z;}O;static O*o;static int no;
/* the allocator pools exact class sizes only; other sizes come from the general heap but are still looked up on free */
static u32 size0(){u32 r=rnd()%100;return r<35?17+rnd()%16:r<55?9+rnd()%8:r<80?rnd()%9:r<97?33+rnd()%600:rnd()%5000;}
static u32 size(){u32 z=size0();return rnd()%8?(z+7)&~7u:z;}
static int ti;static long own_foreign[8];
/* each block is stamped with owner and slot; a block handed out twice, or a foreign block pushed on a pool list, breaks a stamp or a count */
static void*work(void*x){u64 id=(u64)x,s=id*0x9E3779B97F4A7C15ull|1;enum{K=6000};static __thread u64*own[K];static __thread u32 z[K];static __thread u8 f[K];Al al=(Al)(h[ti].im+0x2a8339c);Fr fr=(Fr)(h[ti].im+0x2a8fd1c);
 for(long i=0;i<3000000;i++){s^=s<<13;s^=s>>7;s^=s<<17;int k=s%K;if(own[k]){if(*own[k]!=(id<<32|k)){puts("CORRUPT");exit(4);}fr(own[k],z[k]);own[k]=0;}
  else{z[k]=8*(1+(s>>20)%5);f[k]=(s>>40)%10==0;own[k]=f[k]?gm(32):al(z[k]);own_foreign[id]+=f[k];*own[k]=id<<32|k;}}
 for(int k=0;k<K;k++)if(own[k]){if(*own[k]!=(id<<32|k)){puts("CORRUPT");exit(4);}fr(own[k],z[k]);own[k]=0;}return 0;}
static int threads(int image){ti=cur=image;int bad=0;((Rs)(h[ti].im+0x2a90b8c))();double t0=now();
 for(int round=0;round<3;round++){threaded=1;long fr0=h[ti].frees;memset(own_foreign,0,sizeof own_foreign);pthread_t t[6];for(long i=0;i<6;i++)pthread_create(t+i,0,work,(void*)(i+1));for(int i=0;i<6;i++)pthread_join(t[i],0);threaded=0;
  long f=0;for(int i=0;i<8;i++)f+=own_foreign[i];if(h[ti].frees-fr0!=f){printf("WRONG fallback frees %ld, foreign blocks %ld\n",h[ti].frees-fr0,f);bad=1;}
  Pool*q=(Pool*)(h[ti].im+POOLS);u64 tot=0;for(int i=0;i<58;i++){u64 n=0,k=0;for(u64 y=q[i].chunks;y;y=((u64*)y)[1])n+=q[i].n;for(u64 y=q[i].head;y&&k<=n;y=*(u64*)y)k++;tot+=n;if(n!=k){printf("WRONG class %d items %lu, on free list %lu\n",i,n,k);bad=1;}}
  printf(" round %d: %ld foreign, %lu pool items, all back on their lists\n",round,f,tot);((Rs)(h[ti].im+0x2a90b8c))();/* chunks return to the general heap and are carved for other sizes next round */}
 printf("%s threads: %s, %.1f s\n",image?"patched":"stock",bad?"FAILED":"ok",now()-t0);return bad;}
int main(int c,char**v){rs=strtoull(v[3],0,0)*0x9E3779B97F4A7C15ull|1;long ops=atol(v[4]);prep(0,v[1],0);prep(1,v[2],c>5&&!strcmp(v[5],"noclear"));o=malloc(sizeof(O)*3000000);long resets=0,foreign=0,chk=0;
 if(!same()){puts("initial state differs");return 1;}
 for(long i=0;i<ops;i++){u32 r=rnd()%1000;int up=(i/200000)%3!=2;
  if(rnd()%(ops/12+1)==0){
   for(int s=0;s<2;s++){cur=s;((Rs)(h[s].im+0x2a90b8c))();}no=0;resets++;if(!same()){printf("DIFF after reset %ld\n",i);return 1;}
   /* general heap blocks now take over the old chunk memory and are later freed through the pool entry point */
   for(int k=0;k<20000;k++){u32 z=1+rnd()%32;o[no].z=z;for(int s=0;s<2;s++){cur=s;o[no].p[s]=gm(32);}no++;foreign++;}continue;}
  if(!no||r<(up?600:350)&&no<2900000){u32 z=size();int f=rnd()%50==0;o[no].z=z;for(int s=0;s<2;s++){cur=s;o[no].p[s]=f?gm(z<8?8:z):((Al)(h[s].im+0x2a8339c))(z);}foreign+=f;
   if(rel(h,(u64)o[no].p[0])!=rel(h+1,(u64)o[no].p[1])){printf("DIFF alloc op %ld size %u\n",i,z);return 1;}no++;}
  else{int k=rnd()%3?no-1-rnd()%(no<64?no:64):rnd()%no;for(int s=0;s<2;s++){cur=s;((Fr)(h[s].im+0x2a8fd1c))(o[k].p[s],o[k].z);}o[k]=o[--no];}
  if(rnd()%3000==0)for(int s=0;s<2;s++){cur=s;for(u32 z=0;z<40;z+=8)((Fr)(h[s].im+0x2a8fd1c))(0,z);}   /* free(NULL) */
  if(h[0].log!=h[1].log){printf("DIFF general heap op %ld\n",i);return 1;}
  if(i%(ops/60+1)==0){chk++;if(!same()){printf("DIFF lists op %ld\n",i);return 1;}}}
 if(!same()){puts("DIFF at end");return 1;}
 printf("ops %ld resets %ld foreign %ld list checks %ld, fallback frees %ld/%ld: identical\n",ops,resets,foreign,chk,h[0].frees,h[1].frees);
 if(c>5&&!strcmp(v[5],"bench")){int Z[]={32,16,8},N[]={21747*202,11795*136,192*499};for(int q=0;q<3;q++){double t[2];for(int s=0;s<2;s++){cur=s;((Rs)(h[s].im+0x2a90b8c))();u8*im=h[s].im;Al al=(Al)(im+0x2a8339c);Fr fr=(Fr)(im+0x2a8fd1c);int n=N[q];void**p=malloc(n*8ul);for(int i=0;i<n;i++)p[i]=al(Z[q]);
   rs=777;for(int i=n-1;i>0;i--){int j=rnd()%(i+1);void*x=p[i];p[i]=p[j];p[j]=x;}int m=n<300000?n:300000;double a=now();for(int i=0;i<m;i++)fr(p[i],Z[q]);t[s]=(now()-a)*1e9/m;free(p);}
   printf("size %d random free ns stock %.0f patched %.0f\n",Z[q],t[0],t[1]);}}
 if(c>5&&!strcmp(v[5],"threads"))return threads(0)|threads(1);
 return 0;}
