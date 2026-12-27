/* gcc -O2 -w light_probes.c -o f && ./f stock.exe patched.exe
   The real nested-bake call site (function 2b260e8) of both files with the bake loop and the view lookup replaced.
   Not baking (flag clear, or no manager): the loop gets the same arguments and its answer is returned, as in stock.
   Baking: stock runs the loop; patched clears the flag, does not run it, and leaves the rest of the manager alone. */
#include "image.h"
static u8*im[2];static u64 args[4],seen[4];static int nloop;static void*view_;
static A u64 loop(u64 a,u64 b,u64 c,u32 d){nloop++;seen[0]=a;seen[1]=b;seen[2]=c;seen[3]=d;return 0xfeed0001;}
static A void*sub(u64 x){return view_;}
static A void*first(void*o){return (void*)0x1000;}
static u64 data_[64];static A void*second(void*o){return data_;}
int main(int c,char**v){im[0]=load(v[1]);im[1]=load(v[2]);long bad=0,n=0,skipped=0;
 for(int s=0;s<2;s++){u8*m=im[s];u32 site=0x2b260e8;u8*p=m+site;
  /* the targets of the first call and of the tail jump, as the manifest derives them */
  u8*q=p;while(!(q[0]==0x48&&q[1]==0x8b&&q[2]==0xc8&&q[3]==0xe8))q++;jump(q+8+*(int*)(q+4),sub);
  jump(m+0x1431fa8,loop);}
 static u64 vt[4];vt[2]=(u64)first;static u64 vt2[4];
 static u64 obj[8],inner[1]; static u64 view[0x100],holder[0x100];static u8 mgr[0x400],copy[0x400];
 for(long it=0;it<2000000;it++){
  /* the member at +0x20 is asked twice through slot 2 of its table */
  static u64 table[3];static u64 tog;table[2]=(u64)second;obj[4]=(u64)table;
  int has_holder=rnd()%8!=0,has_mgr=rnd()%8!=0;u8 flag=rnd()%3==0?0:rnd()%2?1:rnd();u32 mode=rnd()%4?rnd()%8:rnd();
  view_=view;view[0x3d0/8]=has_holder?(u64)holder:0;holder[0x558/8]=has_mgr?(u64)mgr:0;for(int i=0;i<0x400;i++)mgr[i]=0;mgr[0x1b9]=flag;mgr[0x1b8]=rnd();mgr[0x1ba]=rnd();memcpy(copy,mgr,0x400);
  int baking=has_holder&&has_mgr&&flag;u64 r[2];int ran[2];u64 a[2][4];
  for(int s=0;s<2;s++){memcpy(mgr,copy,0x400);nloop=0;memset(seen,0,sizeof seen);r[s]=((A u64(*)(u64*,u32))(im[s]+0x2b260e8))(obj,mode);ran[s]=nloop;memcpy(a[s],seen,32);
   u8 x[0x400];memcpy(x,copy,0x400);if(s==1&&baking)x[0x1b9]=0;bad+=!!memcmp(x,mgr,0x400);}
  bad+=ran[0]!=1||a[0][0]!=(u64)obj||a[0][2]!=(u64)view||(u32)a[0][3]!=mode;
  if(baking){bad+=ran[1]!=0||r[1]!=(u64)mgr;skipped++;}else bad+=ran[1]!=1||r[1]!=r[0]||a[1][0]!=a[0][0]||a[1][1]!=a[0][1]||a[1][2]!=a[0][2]||(u32)a[1][3]!=(u32)a[0][3];n++;}
 printf("calls %ld skipped as nested bakes %ld, failed %ld\n",n,skipped,bad);return bad!=0;}
