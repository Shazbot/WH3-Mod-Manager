// Windows program (MSVC), run by read_files.py; nothing of the game runs.
//   fixture <stock.exe> <patched.exe> <second copy of patched.exe> <data block RVA> <state block RVA> <list of files>
//           <seed> <rounds> <threads>
// Maps the EXEs as Windows images, fills in their Windows functions and runs the REAL 6580c8 (raw entry) and 1358e74
// (packed entry) of stock and patched on real pack files, opened as the game opens them: same bytes, same reader state,
// same return value. The patched image has every package applied, so load.file-mapping (inside the view function) and
// load.read-files (around it) are tested together. Replaced by test code in all images: allocator, system info, the
// hard-disk lock, "is it an SSD", and the unpacker (which notes what it was given). The new code gets its Windows
// functions from GetProcAddress, so that is where ReadFile is watched and made to fail.
// The second copy is a separate module whose GetProcAddress lacks ReOpenFile: it must behave as stock and never read.
#define _CRT_SECURE_NO_WARNINGS
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
typedef unsigned long long u;typedef uint8_t B;
#define CHECK(x) do{if(!(x)){printf("FAILED line %d: %s (error %lu)\n",__LINE__,#x,GetLastError());ExitProcess(1);}}while(0)
static B*img[3];static int other=1;static int ssd=1;static u rva_ours;static HANDLE F[64],M[64];static u SZ[64];static int nf;static volatile LONG views,done,fail;static LONG64 reads;
static __declspec(thread) u seen[4];static __declspec(thread) int failopen;
static u rnd(u*s){*s^=*s<<13;*s^=*s>>7;*s^=*s<<17;return*s;}
static u hash(const B*p,size_t n){u h=1469598103934665603ull;size_t i;for(i=0;i+8<=n;i+=8){u v;memcpy(&v,p+i,8);h=(h^v)*1099511628211ull;h^=h>>29;}for(;i<n;i++)h=(h^p[i])*1099511628211ull;return h;}
static void*tnew(size_t n){return HeapAlloc(GetProcessHeap(),0,n);}static void tdel(void*p,size_t n){HeapFree(GetProcessHeap(),0,p);}static int tssd(void){return ssd;}
static void tgrow(void*v,unsigned n){((unsigned*)v)[0]=n;}
static int tdec(void*dst,unsigned out,const B*src,unsigned n,unsigned off,unsigned len){seen[0]=out;seen[1]=n;seen[2]=(u)off<<32|len;seen[3]=hash(src,n);return 1;}
static BOOL (WINAPI*real_read)(HANDLE,void*,DWORD,DWORD*,OVERLAPPED*);static volatile LONG inject,nre,lookups,lacking;static BOOL WINAPI tread(HANDLE h,void*b,DWORD n,DWORD*g,OVERLAPPED*o){InterlockedIncrement64(&reads);if(inject&&(InterlockedIncrement(&nre)%5)==0){SetLastError(ERROR_NOT_ENOUGH_MEMORY);return 0;}return real_read(h,b,n,g,o);}
static FARPROC WINAPI tproc(HMODULE m,LPCSTR n){InterlockedIncrement(&lookups);if(!strcmp(n,"ReadFile"))return(FARPROC)tread;return GetProcAddress(m,n);}
static FARPROC WINAPI tproc_lacking(HMODULE m,LPCSTR n){if(!strcmp(n,"ReOpenFile")){InterlockedIncrement(&lacking);return 0;}return tproc(m,n);}
static SYSTEM_INFO SI;static SYSTEM_INFO*tsi(void){return&SI;}static struct{int n;int p;CRITICAL_SECTION c;}CSX;static void*tcs(void){return&CSX;}
static void jmp(B*at,void*to){B c[14]={0xff,0x25,0,0,0,0};DWORD o;memcpy(c+6,&to,8);CHECK(VirtualProtect(at,14,PAGE_EXECUTE_READWRITE,&o));memcpy(at,c,14);}
static B*load(const char*p,void*proc){B*b=(B*)LoadLibraryExA(p,0,DONT_RESOLVE_DLL_REFERENCES);IMAGE_NT_HEADERS64*h;IMAGE_IMPORT_DESCRIPTOR*d;DWORD o;CHECK(b);h=(void*)(b+*(int*)(b+60));d=(void*)(b+h->OptionalHeader.DataDirectory[1].VirtualAddress);
 for(;d->Name;d++)if(!_stricmp((char*)b+d->Name,"KERNEL32.dll")){u*n=(u*)(b+(d->OriginalFirstThunk?d->OriginalFirstThunk:d->FirstThunk)),*t=(u*)(b+d->FirstThunk);for(;*n;n++,t++){const char*nm=(char*)b+*n+2;void*f=GetProcAddress(GetModuleHandleA("kernel32"),nm);CHECK(VirtualProtect(t,8,PAGE_READWRITE,&o));if(!strcmp(nm,"ReadFile")){real_read=f;f=tread;}if(!strcmp(nm,"GetProcAddress"))f=proc;*t=(u)f;}}
 jmp(b+0x4d58f0,tnew);jmp(b+0x53f910,tdel);jmp(b+0x658378,tssd);jmp(b+0x1358a04,tgrow);jmp(b+0x1347954,tdec);jmp(b+0x6582f0,tsi);jmp(b+0x13592e4,tcs);return b;}
static LONG WINAPI trap(EXCEPTION_POINTERS*e){B*p=e->ExceptionRecord->ExceptionAddress;int i;for(i=0;i<3;i++)printf("exception %lx at %p = image %d + %llx, address %llx\n",e->ExceptionRecord->ExceptionCode,p,i,(u)(p-img[i]),(u)e->ExceptionRecord->ExceptionInformation[1]);ExitProcess(3);}
typedef struct{u len,off;B tail[8];}RQ;
typedef unsigned (*FN)(B*rd,RQ*q,u base);
static void entry(u*s,int k){int f=(int)(rnd(s)%nf),packed=k&1,own=rnd(s)%16==0,i;static const u T[]={0x9fff,0xa000,0xa001,0xffff,0x10000,0x10001,0xfffff,0x100000,0x100001,0x2fffff};
 u len=rnd(s)%3?rnd(s)%0x60000+64:rnd(s)%2?T[rnd(s)%10]:rnd(s)%0x600000+64,off=rnd(s)%8==0?SZ[f]-len:rnd(s)%(SZ[f]-len),part=rnd(s)%3?0:rnd(s)%2?148:rnd(s)%0x20000+1,r[2],st[2][20],sn[2][4],h[2];
 for(i=0;i<2;i++){B rd[0xa0]={0};RQ q={0};B**v;FN fn=(FN)(img[i?other:0]+(packed?0x1358e74:0x6580c8));memset(seen,0,sizeof seen);h[i]=0;
  *(u*)(rd+8)=len;*(int*)(rd+0x14)=own;*(HANDLE*)(rd+0x18)=rnd(s)%40==0?INVALID_HANDLE_VALUE:F[f];*(HANDLE*)(rd+0x20)=M[f];
  if(packed){q.len=part;r[i]=fn(rd,&q,off);memcpy(sn[i],seen,32);}
  else{q.len=len;r[i]=fn(rd,&q,off);v=*(B***)(rd+0x28);CHECK(v&&v[0]);h[i]=hash(v[1],len);*(u*)(rd+0x28)=((u)v[1]&0xffff)|(u)v[2]<<16;UnmapViewOfFile(v[0]);tdel(v,0);}
  *(u*)(rd+0x18)=0;memcpy(st[i],rd,0xa0);sn[i][0]=packed?sn[i][0]:0;if(!packed)memset(sn[i],0,32);}
 if(r[0]!=r[1]||h[0]!=h[1]||memcmp(st[0],st[1],0xa0)||memcmp(sn[0],sn[1],32)){InterlockedIncrement(&fail);printf("DIFFERENT packed %d file %d off %llx len %llx part %llx ret %llx %llx\n",packed,f,off,len,part,r[0],r[1]);}
 InterlockedIncrement(&done);}
static int rounds;
static DWORD WINAPI th(void*p){u s=(u)p*0x9E3779B97F4A7C15ull|1;int i;for(i=0;i<rounds;i++)entry(&s,(int)(rnd(&s)&1));return 0;}
static void run(int n,unsigned seed){HANDLE h[64];int i;for(i=0;i<n;i++){h[i]=CreateThread(0,0,th,(void*)(u)(seed+i+1),0,0);CHECK(h[i]);}WaitForMultipleObjects(n,h,1,INFINITE);for(i=0;i<n;i++)CloseHandle(h[i]);}
int main(int c,char**a){char s[600];FILE*l;int n,i,m,seed,all;DWORD hc0,hc1;B*d,*state;
 CHECK(c==10);setvbuf(stdout,0,_IONBF,0);SetUnhandledExceptionFilter(trap);GetSystemInfo(&SI);InitializeCriticalSection(&CSX.c);
 img[0]=load(a[1],tproc);img[1]=load(a[2],tproc);img[2]=load(a[3],tproc_lacking);CHECK(img[0]!=img[1]&&img[1]!=img[2]);
 d=img[1]+strtoull(a[4],0,16);state=img[1]+strtoull(a[5],0,16);l=fopen(a[6],"r");CHECK(l);seed=atoi(a[7]);rounds=atoi(a[8]);n=atoi(a[9]);CHECK(n>0&&n<=64);
 while(nf<64&&fgets(s,600,l)){LARGE_INTEGER z;s[strcspn(s,"\r\n")]=0;F[nf]=CreateFileA(s,GENERIC_READ,FILE_SHARE_READ,0,OPEN_EXISTING,0x68000001,0);if(F[nf]==INVALID_HANDLE_VALUE)continue;GetFileSizeEx(F[nf],&z);SZ[nf]=z.QuadPart;if(SZ[nf]<0x1000000){CloseHandle(F[nf]);continue;}M[nf]=CreateFileMappingA(F[nf],0,PAGE_READONLY,0,0,0);nf++;}
 CHECK(nf>4);GetProcessHandleCount(GetCurrentProcess(),&hc0);
 // the first lookup by several threads at once, 200 times over: the state block is cleared each time
 all=rounds;rounds=8;for(i=0;i<200;i++){memset(state,0,48);run(n,seed*1000+i*64);CHECK(*(int*)state==1);for(m=1;m<6;m++)CHECK(((u*)state)[m]);}
 rounds=all;printf("first lookup raced 200 times: entries %ld, different %ld\n",done,fail);
 for(m=0;m<5;m++){LONG64 r0=reads;double t=GetTickCount();LONG d0=done;ssd=m!=1;inject=m==2;other=m==4?2:1;run(n,seed*1000+m*100+50000);
  printf("%s: entries %ld, different %ld, large reads %lld, %.1f s\n",m==0?"SSD":m==1?"hard disk (no reads allowed)":m==2?"every 5th read fails":m==3?"again":"without ReOpenFile (no reads allowed)",done-d0,fail,reads-r0,(GetTickCount()-t)/1000);if(m==1||m==4)CHECK(reads==r0);else CHECK(reads>r0);}
 CHECK(lacking>0);CHECK(*(int*)(img[2]+strtoull(a[5],0,16))==2);
 GetProcessHandleCount(GetCurrentProcess(),&hc1);printf("files %d, lookups %ld, handles added %ld\n",nf,lookups,(long)hc1-(long)hc0);{int k,busy=0;for(k=0;k<8;k++)busy+=*(int*)(d+512*32+k*64);printf("slots still taken %d\n",busy);CHECK(!busy);}
 printf(fail?"FAILED\n":"PASSED\n");return fail!=0;}
