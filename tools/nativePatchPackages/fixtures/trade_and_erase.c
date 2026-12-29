/* gcc -O2 -w trade_and_erase.c -o f && ./f stock.exe patched.exe [worlds]
   The real trade price update 23efd24 and hash list erase 2ad0d28 of both files on the same random worlds; compares
   results, call order and all memory. Callees that are not part of a fix are replaced in both by the same recorders.
   World sizes 1..60 factions for the checks (resource counts up to 300, so above 256 too, where the stock loop runs);
   808 factions with full relation tables for the times. */
#include "image.h"
#define P64(a) (*(u64*)(a))
#define P32(a) (*(u32*)(a))
#define PF(a) (*(float*)(a))
static u64 lg[1<<20];static u32 nl;static int quiet;static void L(u64 a,u64 b){if(!quiet&&nl<(1<<20)-2){lg[nl++]=a;lg[nl++]=b;}}
static u8*img[2];static int cur;
/* recorders */
A void r_ret(){}
A u64 r_zero(){return 0;}
A u64 r_one(){return 1;}
A u32 r_pct(u8*t){u8*f=t-0x1a8;L(5,(u64)f);return P32(f+0x1b0);}       /* 151240c: the faction's percentage */
A u32 r_inc(u8*f){L(6,(u64)f);return P32(f+0x1b4);}
A void r_last(u8*f,u32 a,u32 b){L(7,(u64)f);L(a,b);}
A void r_sum(u8*o,u8*v){L(8,P32(v+4));for(u32 i=0;i<P32(v+4);i++)L(9,P32(P64(v+8)+4*i));}
A void*r_alloc(u64 n){return calloc(1,n+64);} A void r_free(void*p){free(p);}
static void hook(int o,void*f){for(int i=0;i<2;i++)jump(img[i]+o,f);}
/* world */
typedef struct{int n,R;u8**f,**a,**t;u8*ar,*far_,*w,*ts,*ctx,*cost;u64*reg;} W;
static u8*blk(u8**p,u64 n){u8*r=*p;*p+=(n+63)&~63;return r;}
static u8*arena;static u64 asz=400ull<<20;
static u32 wild(){switch(rnd()%7){case 0:return 0;case 1:return 0xffffffff;case 2:return 0x80000000u;case 3:return rnd();case 4:return -(int)(rnd()%200);default:return rnd()%300;}}
static float wildf(){u32 x;switch(rnd()%9){case 0:return 0;case 1:return -0.0f;case 2:x=rnd()%0x7fffff;return PF(&x);case 3:x=rnd();return PF(&x);case 4:return 1e30f;case 5:return -3.5f;case 6:x=0x7f800000;return PF(&x);default:return (rnd()%100000)/97.0f;}}
static W mk(int n,int R,int big,int mode){W w={n,R};u8*p=arena;w.f=(u8**)blk(&p,8*n);w.a=(u8**)blk(&p,8*n);w.t=(u8**)blk(&p,8*n);
 if(!big)memset(arena,0,0x100000);w.ctx=blk(&p,0x8000);w.w=blk(&p,0x400);w.ts=blk(&p,0x200);w.far_=blk(&p,8*n);w.ar=blk(&p,8*n);w.cost=blk(&p,24*R+64);
 u8*sup=blk(&p,64);u8*st=blk(&p,0x40*8);for(int i=0;i<8;i++)P32(st+0x40*i+0x20)=i;
 int*o=malloc(4*n);for(int i=0;i<n;i++)o[i]=i;for(int i=n-1;i>0;i--){int j=rnd()%(i+1),t=o[i];o[i]=o[j];o[j]=t;}
 for(int k=0;k<n;k++){int i=o[k];u8*f=w.f[i]=blk(&p,0x1c00+64*(rnd()%40));u8*a=w.a[i]=blk(&p,0x300+64*(rnd()%8));u8*t=w.t[i]=blk(&p,0x40);u8*c=blk(&p,4*R+64);u64 nr=n>1?n-1:0;u8*rec=blk(&p,0x78*(nr+1)+64*(rnd()%16));
  if(!big)for(u8*q=f;q<p;q+=8)P64(q)=rnd();
  P32(f+8)=i+2;P64(f+0xd88)=rnd()%5?(u64)a:0;if(big)P64(f+0xd88)=(u64)a;f[0x10c0]=big?rnd()%100<10:rnd()%3==0;P64(f+0x1b90)=(u64)c;P64(f+0xdb8)=(u64)t;P64(f+0x3c0)=0;P32(f+0x1b0)=big?rnd()%60:wild();P32(f+0x1b4)=big?rnd()%5000:wild();
  P64(a+0x168)=(u64)f;P64(a+0x1b0)=(u64)a;a[0x228]=big?0:rnd()%4==0;P64(a+0x340)=(!big&&rnd()%4==0);
  P32(t)=P32(t+4)=nr;P64(t+8)=(u64)rec;P64(t+0x10)=(u64)f;
  for(int j=0;j<nr;j++){u8*r=rec+0x78*j;P64(r+0x30)=(u64)(st+0x40*(big?(rnd()%50?1:0):rnd()%8));P64(r+0x28)=0;if(big)r[0x74]=rnd()%100<4?4:0;}
  for(int r=0;r<R;r++)P32(c+4*r)=big?rnd()%200:(rnd()%3==0?0xffffffff:wild());
  /* regions: list of pointers to objects whose first word leads to the province data */
  int nr2=big?1:rnd()%4;u8*l=blk(&p,8*nr2+8);P32(f+0xf3c)=nr2;P64(f+0xf40)=(u64)l;for(int j=0;j<nr2;j++){u8*x=blk(&p,64),*y=blk(&p,0x200),*z=blk(&p,4*R+64);P64(l+8*j)=(u64)x;P64(x)=(u64)y;P64(y+0x158)=(u64)z;for(int r=0;r<R;r++)P32(z+4*r)=big?rnd()%50:wild();}
  P64(w.far_+8*i)=(u64)f;P64(w.ar+8*i)=(u64)a;}
 for(int i=0;i<n;i++){int j=0;for(int k=0;k<n;k++)if(k!=i){u8*r=(u8*)P64(w.t[i]+8)+0x78*j++;P64(r+0x28)=(u64)w.f[k];}}
 free(o);
 P32(w.w+0xa4)=n;P64(w.w+0xa8)=(u64)w.far_;P32(w.w+0x114)=n;P64(w.w+0x118)=(u64)w.ar;
 /* trade system */
 P64(w.ts+0xe0)=(u64)w.ctx;P32(w.ts+0xec)=R;P64(w.ts+0xf0)=(u64)w.cost;P64(w.ts+0x100)=P64(w.ts+0x108)=(u64)(w.ts+0x100);
 static u64 vt[8];for(int i=0;i<8;i++)vt[i]=(u64)r_ret;
 P64(w.ctx+0x90)=(u64)w.ctx;P64(w.ctx+0x6ca0)=(u64)w.w;P64(w.ctx+0x5bb8)=(u64)sup;P32(sup+0x38)=n+3;P64(w.ctx+0x5370)=(u64)vt;PF(w.ctx+0x5c78)=mode?0.01f:wildf();PF(w.ctx+0x5be8)=mode?25.f:(rnd()%2?wildf():100.f);
 for(int r=0;r<R;r++){u8*c=w.cost+24*r;P32(c)=rnd()%100;PF(c+4)=mode?(rnd()%4?1.5f:-1.f):(rnd()%3?wildf():PF(img[0]+0x39250ec));P32(c+8)=mode?rnd()%90:wild();P32(c+12)=mode?rnd()%90:wild();P32(c+16)=rnd();P32(c+20)=rnd();}
 if(!big&&p-arena>0x300000)exit(8);return w;}
typedef A u64(*F2)(void*,u64);typedef A u64(*F3)(void*,void*,void*);
static u8 *sav,*r0;static u64 used=0x4000000;static u64 lg0[1<<20];static u32 nl0;
#define SIDE(call) for(cur=0;cur<2;cur++){if(cur){memcpy(sav+used,arena,used);memcpy(arena,sav,used);}nl=0;u64 r=call;if(!cur){r1=r;nl0=nl;memcpy(lg0,lg,8*nl);}else if(r!=r1||nl!=nl0||memcmp(lg,lg0,8*nl)||memcmp(sav+used,arena,used)){if(bad++<5)printf("DIFF n=%d R=%d log %u/%u ret %llx/%llx mem %d\n",w.n,w.R,nl0,nl,r1,r,memcmp(sav+used,arena,used)!=0);}}
static void flush_(){static u8*b;if(!b)b=malloc(48<<20);for(u64 i=0;i<48<<20;i+=64)b[i]++;}
int main(int c,char**v){img[0]=load(v[1]);img[1]=load(v[2]);arena=mmap(0,asz,3,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);sav=malloc(used*2);
 hook(0x151240c,r_pct);hook(0x23c262c,r_ret);hook(0x26acce4,r_inc);hook(0x23e1cf0,r_last);hook(0x23b4c10,r_sum);hook(0x4d58f0,r_alloc);hook(0x5a2050,r_free);hook(0x2a8fd1c,r_ret);
 long bad=0,N=c>3?atol(v[3]):3000,hits=0;u64 r1;static int Rs[]={0,1,2,3,7,31,40,255,256,257,300};
 used=0x300000;
 for(long i=0;i<N;i++){int n=1+rnd()%60,R=i%50<11?Rs[i%50]:rnd()%45;if(R>45&&n>12)n=12;W w=mk(n,R,0,i%3==0);memcpy(sav,arena,used);
  SIDE((((F2)(img[cur]+0x23efd24))(w.ts,i&1),0));hits+=nl;memcpy(arena,sav,used);
}
 printf("worlds %ld of the trade price update, differences %ld\n",N,bad);
 /* scan: hash list {count, sentinel{prev,next}, ..., +0x1c buckets, +0x20 bucket array} */
 for(long i=0;i<N*20;i++){static u64 bk0[4200],bk[2][4200],nd[2][3][8];u8 h[2][64];int B=1+rnd()%(i%9?40:4000);u64 id=0;u64 out[2];int run=rnd()%4?rnd()%(B+1):B;
  u32 key=rnd();int idx=B-1?(key^0x4a545eed)%(B-1):0;run=run>idx?idx:run;W w={B,run};
  for(cur=0;cur<2;cur++){u64*a=bk[0]+64,*n=nd[0][1];if(!cur)for(int j=0;j<4200;j++)bk0[j]=rnd()%3?(u64)n:rnd();else{memcpy(bk[1],bk[0],sizeof bk[0]);memcpy(nd[1],nd[0],sizeof nd[0]);}
   memcpy(bk[0],bk0,sizeof bk0);if(!cur&&run<idx)bk0[64+idx-run]=1;memcpy(bk[0],bk0,sizeof bk0);for(int j=0;j<run;j++)bk[0][64+idx-j]=(u64)n;
   memset(nd[0],0,sizeof nd[0]);u64*p=nd[0][0],*q=nd[0][2];p[1]=(u64)n;n[0]=(u64)p;n[1]=(u64)q;q[0]=(u64)n;P32(n+2)=key;
   memset(h[cur],0,64);P32(h[cur])=5;P64(h[cur]+0x10)=rnd()%2?(u64)p:(u64)p;P32(h[cur]+0x1c)=B;P64(h[cur]+0x20)=(u64)a;
   ((F3)(img[cur]+0x2ad0d28))(h[cur],&out[cur],n);}
  if(out[0]!=out[1]||memcmp(h[0],h[1],64)||memcmp(bk[0],bk[1],sizeof bk[0])||memcmp(nd[0],nd[1],sizeof nd[0]))if(bad++<9)printf("scan DIFF B=%d run=%d\n",B,run);}
 printf("erases %ld, differences in total %ld\n",N*20,bad);
 /* times */
 quiet=1;for(int R=10;R<=45;R+=7){W w=mk(808,R,1,1);
  for(int k=0;k<2;k++){double s[2]={0};int M=k?300:120;for(int rep=0;rep<M;rep++)for(int q=0;q<2;q++){cur=q^(rep&1);if(!k)flush_();double t=now();((F2)(img[cur]+0x23efd24))(w.ts,0);s[cur]+=now()-t;}
   printf("trade prices, %-12s resources %2d stock %8.1f us  patched %8.1f us  x%.2f\n",k?"repeated":"cold caches",R,s[0]/M*1e6,s[1]/M*1e6,s[0]/s[1]);}}
 {static u64 bk[60000];u64 n[8],p[8],out;for(int B=500;B<=50000;B*=10){double s[2]={0};for(int rep=0;rep<3000;rep++)for(int q=0;q<2;q++){cur=q^(rep&1);u8 h[64]={0};for(int j=0;j<B;j++)bk[j]=(u64)n;p[1]=(u64)n;n[0]=(u64)p;n[1]=(u64)p;P32(n+2)=0x4a545eed^(B-2);P32(h)=5;P64(h+0x10)=(u64)p;P32(h+0x1c)=B;P64(h+0x20)=(u64)bk;double t=now();((F3)(img[cur]+0x2ad0d28))(h,&out,n);s[cur]+=now()-t;}
  printf("erase, run of %5d buckets          stock %8.2f us  patched %8.2f us  x%.2f\n",B,s[0]/3e3*1e6,s[1]/3e3*1e6,s[0]/s[1]);}}
 return bad!=0;}
