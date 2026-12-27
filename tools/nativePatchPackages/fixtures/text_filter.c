/* gcc -O2 -w fixture.c -o /tmp/sf && /tmp/sf stock.exe patched.exe : real 2adcf70 of both files */
#include "image.h"
typedef struct{u64 a,b;}S;typedef A u8(*Fn)(u8*,S*,u64,u64,u64);
static char pool[64][64];
static void mk(S*s,int id){int n=id%31;if(id&32&&n<15){char*c=(char*)s;memset(c,rnd(),16);memcpy(c,pool[id/2%8],n);c[15]=0x80|n;}   /* inline: bytes, top byte 0x8n */
 else{s->a=(rnd()<<32)|n;s->b=(u64)malloc(n?n:1);memcpy((void*)s->b,pool[id/2%8],n);}}
int main(int c,char**v){Fn f[2];for(int i=0;i<2;i++)f[i]=(Fn)(load(v[1+i])+0x2adcf70);for(int i=0;i<8;i++)for(int j=0;j<64;j++)pool[i][j]=i<4?'a':(j<20?'a':'a'+rnd()%3);
 static u8 rule[600][0x80];static S arg[600];for(int i=0;i<600;i++){for(int j=0;j<0x80;j++)rule[i][j]=rnd();mk((S*)(rule[i]+0x40),rnd()%4?rnd()%4096:0);mk(arg+i,rnd()%4096);for(int o=0x50;o<=0x60;o+=8)*(u64*)(rule[i]+o)=rnd()%3;}
 long bad=0,yes=0,N=30000000;for(long i=0;i<N;i++){u8*r=rule[rnd()%600];S*a=rnd()%5?arg+rnd()%600:(S*)(r+0x40);u64 x=rnd()%3,y=rnd()%3,z=rnd()%3;u8 p=f[0](r,a,x,y,z),q=f[1](r,a,x,y,z);yes+=p;if(p!=q&&bad++<5)printf("DIFF %d %d\n",p,q);}
 printf("calls %ld true %ld mismatches %ld\n",N,yes,bad);
 for(int k=0;k<2;k++)for(int i=0;i<2;i++){double t=now();volatile u8 s;for(long n=0;n<20000000;n++)s=f[i](rule[n%600],arg+7,1,1,1);printf("%s %.1f ns\n",i?"patched":"stock",(now()-t)*50);}return bad!=0;}
