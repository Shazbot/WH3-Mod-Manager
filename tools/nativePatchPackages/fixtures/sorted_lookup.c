/* gcc -O2 -w fixture.c -o /tmp/df && /tmp/df stock.exe patched.exe [exhaustive] : whole functions from both files, then every u32 count */
#include "image.h"
typedef struct{u64 key;u64 pad;u64 obj;float a,b;}E32;typedef struct{u32 x,n;E32*p;}Lst;
typedef A float(*F5)(Lst*,u32,u64,u32,u32);typedef A int(*I5)(Lst*,u32,u64,u32,u32);
typedef A float(*Fa)(Lst*,u64,u64,u32,u32);typedef A float(*Fb)(Lst*,u64,u32);typedef A float(*Fc)(Lst*,u64,u32,u32);
static u8*im[2];static E32 e[70000];static u64 objs[64][8];static long calls,bad,nz;
static A int yes(){return 1;}
static int cmp(const void*a,const void*b){u64 x=*(u64*)a,y=*(u64*)b;return x<y?-1:x>y;}
static void check(int k,Lst*l,u32 t,u64 obj,u32 w,u32 ex){union{float f;u32 i;}r[2];u32 idx=w%40;
 for(int s=0;s<2;s++){u8*m=im[s];switch(k){
 case 0:r[s].f=((F5)(m+0x1512354))(l,t,obj,w,ex);break;case 1:r[s].i=((I5)(m+0x151240c))(l,t,obj,w,ex);break;case 2:r[s].i=((I5)(m+0x1512290))(l,t,obj,w,ex);break;
 case 3:r[s].f=((Fa)(m+0x15015c4))(l,obj,1,1,w);break;case 4:r[s].f=((Fb)(m+0x15013e8))(l,obj,idx);break;case 5:r[s].f=((Fc)(m+0x15012f0))(l,obj,1,idx);break;
 case 6:r[s].f=((Fb)(m+0x1501220))(l,obj,w);break;}}
 calls++;nz+=r[0].i!=0;if(r[0].i!=r[1].i&&bad++<5)printf("DIFF k%d n%u %x %x\n",k,l->n,r[0].i,r[1].i);}
static double bench(u8*m,Lst*l,int same){F5 f=(F5)(m+0x1512354);volatile float s=0;static u64 q[4096];for(int i=0;i<4096;i++)q[i]=same?e[(i/64)%(l->n?l->n:1)].key:rnd()%7?e[rnd()%l->n].key:rnd();
 double t=now();for(int r=0;r<400;r++)for(int i=0;i<4096;i++){u64 k=q[i];s+=f(l,k>>56,0,(k>>40)&0xffff,(u32)k);}return(now()-t)*1e9/(400*4096.);}
int main(int c,char**v){im[0]=load(v[1]);im[1]=load(v[2]);for(int s=0;s<2;s++){jump(im[s]+0x13dbea8,yes);jump(im[s]+0x13db568,yes);}
 u16*tab=(u16*)(im[0]+0x150140e + 0x21d0456);
 for(int it=0;it<60000;it++){u32 n=it<3000?it%40:it%50==0?rnd()%70000:rnd()%300;int dup=1+rnd()%4;
  for(u32 i=0;i<n;i++){u64 t=(u64[]){0x33,0x36,0x0e,rnd()%4,rnd()&0xff}[rnd()%5],w=rnd()%2?tab[4*(rnd()%40)]:rnd()%(n/dup+2);e[i]=(E32){t<<56|w<<40|(rnd()%3?0:rnd()%5),0,(u64)objs[rnd()%8],(float)(int)(rnd()%2001-1000)/8,(float)(int)(rnd()%2001-1000)/8};}
  for(int i=0;i<8;i++){objs[i][3]=(u64)objs[i&3];}
  qsort(e,n,32,cmp);Lst l={0,n,e};
  for(int q=0;q<24;q++){E32 x=n&&rnd()%4?e[rnd()%n]:(E32){rnd()};u64 k=x.key;if(rnd()%8==0)k++;check(q%7,&l,k>>56,q%7==3?x.obj&&n?((u64*)x.obj)[3]:0:x.obj,(k>>40)&0xffff,(u32)k);}}
 printf("whole-function calls %ld (nonzero %ld) mismatches %ld\n",calls,nz,bad);
 int S[]={4,16,40,120,400,2000};for(int i=0;i<6;i++){u32 n=S[i];for(u32 j=0;j<n;j++)e[j]=(E32){rnd()};qsort(e,n,32,cmp);Lst l={0,n,e};
  printf("n %4u ns/lookup random stock %.1f patched %.1f | repeated stock %.1f patched %.1f\n",n,bench(im[0],&l,0),bench(im[1],&l,0),bench(im[0],&l,1),bench(im[1],&l,1));}
 if(c>3){u64 d=0;for(u64 n=0;n<=0xffffffffull;n++){u64 q,m=n;__asm__("mov $2,%%ecx\n mov %1,%%rax\n cqo\n idiv %%rcx":"=&a"(q):"r"(m):"rcx","rdx","cc");u64 r;__asm__("mov %1,%%rax\n shr $1,%%rax":"=&a"(r):"r"(m):"cc");d+=q!=r;}printf("all 2^32 counts: %lu differences\n",d);bad+=d;}
 return bad!=0;}
