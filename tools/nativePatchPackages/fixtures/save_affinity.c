/* gcc -O2 -w fixture.c -o /tmp/sa && /tmp/sa stock.exe patched.exe
   1. the real save-job constructor 23a51c0 of both files for 0-64 job threads;
   2. the real queue insert 17a2cac: the save job lands in queue 5, never beyond the last queue;
   3. the real "get next job" 17aeda0 of both files on random queues (no save job: same choice; save job present: never given to threads 0-2, given to threads 3+). */
#include "image.h"
#include <sys/syscall.h>
#include <unistd.h>
static u8*im[2];static A void none(void){}
typedef A u64*(*Ctor)(u8*,u64,u64,u64,u64,u64);typedef A void(*Ins)(u8*,u64*,u64*,u64,u8);typedef A u64*(*Get)(u8*);
typedef struct{u32 lock,pad;u64 head,tail,count;}Q;
static int index_of(int mask){if(mask==-2)return 1;if(mask==-1||!mask)return 0;return 31-__builtin_clz((u32)mask)+2;}
int main(int c,char**v){im[0]=load(v[1]);im[1]=load(v[2]);long bad=0,n=0,taken=0,left=0,plain=0;
 for(int s=0;s<2;s++){jump(im[s]+0x4d5440,none);jump(im[s]+0x239a004,none);}
 static u64 tls[2048];static u8 teb[0x2000];static u64*slots[1];slots[0]=tls;*(u64*)(teb+0x58)=(u64)slots;((u8*)tls)[0x1c]=1;u32*who=(u32*)((u8*)tls+0x158);who[0]=who[1]=0;
 syscall(SYS_arch_prctl,0x1001,teb);
 static u64 sch[2][64];static Q q[2][80];static u32 cnt[2];
 for(int w=-1;w<=64;w++){u8 ob[2][0x300];int mask[2];
  for(int s=0;s<2;s++){memset(ob[s],0xa5,0x300);u64*S=sch[s];memset(S,0,sizeof sch[s]);S[2]=0x1000;S[3]=0x1000+8ull*(w<0?0:w);*(u64**)(im[s]+0x3f69b30)=w<0?0:S;
   u64*r=((Ctor)(im[s]+0x23a51c0))(ob[s],0x1111,0x2222,0x3333,0x4444,0x5555);bad+=(u8*)r!=ob[s];mask[s]=*(int*)(ob[s]+0x10);*(u64*)ob[s]-=(u64)im[s];}
  bad+=mask[0]!=-1;bad+=mask[1]!=(w>=4?8:-1);*(int*)(ob[1]+0x10)=-1;bad+=!!memcmp(ob[0],ob[1],0x300);n+=4;
  if(w>=1){int ix=index_of(mask[1]);u64*S=sch[1];memset(q,0,sizeof q);cnt[1]=0;for(int i=0;i<80;i++)q[1][i].count=(u64)&cnt[1];S[0x110/8]=(u64)q[1];S[0x118/8]=(u64)(q[1]+3+w);
    u64 t[70]={0};((u32*)t)[4]=ix;((Ins)(im[1]+0x17a2cac))((u8*)S,t,t,1,1);int at=-1,m=0;for(int i=0;i<80;i++)if(q[1][i].head){at=i;m++;}
    bad+=m!=1||cnt[1]!=1||at>=3+w;bad+=w>=4?at!=5:at!=1;n++;}}
 printf("constructor and insert: checks %ld failed %ld\n",n,bad);
 static u64 job[2][400][4];
 for(long it=0;it<1500000;it++){int w=1+rnd()%12,nq=3+w,save=w>=4&&rnd()%2,me=rnd()%(w+1);u64 dens=rnd()%4;u32 nj=0;int kind[400];
  int plan[20][4],len[20];for(int i=0;i<nq;i++){len[i]=rnd()%4<dens?rnd()%4:0;if(i==0)len[i]=0;for(int k=0;k<len[i];k++)plan[i][k]=i>=3&&rnd()%3==0?(i==5?0:i):(i==5&&save&&rnd()%2)?5:i==2?2:0;}
  u64*got[2];who[0]=me;who[1]=0;
  for(int s=0;s<2;s++){u64*S=sch[s];memset(S,0,sizeof sch[s]);S[2]=0x1000;S[3]=0x1000+8ull*w;S[0x110/8]=(u64)q[s];S[0x118/8]=(u64)(q[s]+nq);cnt[s]=1000;nj=0;
   for(int i=0;i<nq;i++){Q*x=&q[s][i];memset(x,0,32);x->count=(u64)&cnt[s];for(int k=0;k<len[i];k++){u64*j=job[s][nj];memset(j,0,32);((u32*)j)[4]=plan[i][k];kind[nj]=plan[i][k];nj++;if(x->tail)*(u64*)x->tail=(u64)j;else x->head=(u64)j;x->tail=(u64)j;}}
   got[s]=((Get)(im[s]+0x17aeda0))((u8*)S);for(int i=0;i<nq;i++)bad+=q[s][i].lock!=0;bad+=cnt[s]!=1000-(got[s]!=0);}
  long a=got[0]?(got[0]-job[0][0])/4:-1,b=got[1]?(got[1]-job[1][0])/4:-1;n++;
  int head5=q[0][5].head&&nq>5?1:0;int has=0;for(u32 i=0;i<nj;i++)has|=kind[i]==5;
  if(!has){bad+=a!=b;plain++;}
  else{if(me<3){bad+=a!=b;bad+=b>=0&&kind[b]==5;left++;}else if(b>=0&&kind[b]==5)taken++;
   if(me>=3&&a>=0&&b<0)bad++;}
 }
 printf("get next job: no save job %ld, threads 0-2 with a save job queued %ld, save job taken by threads 3+ %ld; checks %ld failed %ld\n",plain,left,taken,n,bad);return bad!=0;}
