/* One pass over the executable sections. Each pattern has seven fixed bytes (its anchor window), so every match
   has a four-byte piece of that window at an address divisible by four: only those addresses are looked at, and a
   bitmap of hashed pieces rejects almost all of them. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include "resolver.h"

typedef struct { const char *name; const unsigned char *bytes, *mask; unsigned short length, anchor; } ApiPattern;
typedef struct { unsigned char pattern, api; unsigned short offset; } ApiRef;
#include "api_generated.h"

#define STEP 4

typedef char api_count_must_match[API_COUNT==WH3_API_COUNT?1:-1];

typedef struct {
    unsigned char bitmap[8192];
    uint32_t anchors[PATTERN_COUNT][STEP];
    const unsigned char *match[PATTERN_COUNT];
    unsigned matches[PATTERN_COUNT];
} Scan;

static uint32_t anchor_hash(uint32_t value) { return (value*0x9E3779B1u)>>16; }

static int matches_at(const ApiPattern *p, const unsigned char *at) {
    size_t i;
    for(i=0;i<p->length;++i) if((at[i]&p->mask[i])!=p->bytes[i]) return 0;
    return 1;
}

static void scan_range(Scan *scan, const unsigned char *start, const unsigned char *end) {
    const unsigned char *at;
    int i, k;
    if(end-start<4) return;
    for(at=start+((STEP-((uintptr_t)start&(STEP-1)))&(STEP-1));at<=end-4;at+=STEP) {
        uint32_t value, hash;
        memcpy(&value,at,4);
        hash=anchor_hash(value);
        if(!(scan->bitmap[hash>>3]&(1u<<(hash&7)))) continue;
        for(i=0;i<PATTERN_COUNT;++i) {
            const ApiPattern *p=&patterns[i];
            const unsigned char *begin;
            if(!p->length) continue;
            for(k=0;k<STEP;++k) {
                if(scan->anchors[i][k]!=value || at-start<p->anchor+k) continue;
                begin=at-p->anchor-k;
                if(end-begin<p->length || !matches_at(p,begin)) continue;
                scan->match[i]=begin;
                ++scan->matches[i];
            }
        }
    }
}

static int readable(const MEMORY_BASIC_INFORMATION *m) {
    return m->State==MEM_COMMIT && !(m->Protect&(PAGE_GUARD|PAGE_NOACCESS))
        && (m->Protect&(PAGE_READONLY|PAGE_READWRITE|PAGE_WRITECOPY|PAGE_EXECUTE_READ|PAGE_EXECUTE_READWRITE|PAGE_EXECUTE_WRITECOPY));
}

/* Scans each run of readable pages inside [start, end); adjacent regions are joined so no match is split. */
static void scan_section(Scan *scan, const unsigned char *start, const unsigned char *end) {
    const unsigned char *at=start, *run=NULL;
    while(at<end) {
        MEMORY_BASIC_INFORMATION m;
        const unsigned char *next;
        if(!VirtualQuery(at,&m,sizeof(m))) break;
        next=(const unsigned char*)m.BaseAddress+m.RegionSize;
        if(next<=at) break;
        if(next>end) next=end;
        if(readable(&m)) { if(!run) run=at; }
        else if(run) { scan_range(scan,run,at); run=NULL; }
        at=next;
    }
    if(run) scan_range(scan,run,at);
}

const char *wh3_api_name(int index) { return patterns[index].name; }

int wh3_resolve_api(const unsigned char *base, uintptr_t api[WH3_API_COUNT], char *error, size_t error_size) {
    const IMAGE_DOS_HEADER *dos=(const IMAGE_DOS_HEADER*)base;
    const IMAGE_NT_HEADERS64 *nt;
    const IMAGE_SECTION_HEADER *section;
    uintptr_t found[API_COUNT]={0};
    static Scan scan; /* callers serialize: the DLL resolves once per process */
    DWORD image_size;
    size_t r;
    int i, j, k;

    if(dos->e_magic!=IMAGE_DOS_SIGNATURE || dos->e_lfanew<0 || dos->e_lfanew>0x1000-(LONG)sizeof(IMAGE_NT_HEADERS64))
        goto unsupported;
    nt=(const IMAGE_NT_HEADERS64*)(base+dos->e_lfanew);
    if(nt->Signature!=IMAGE_NT_SIGNATURE || nt->FileHeader.Machine!=IMAGE_FILE_MACHINE_AMD64
        || nt->OptionalHeader.Magic!=IMAGE_NT_OPTIONAL_HDR64_MAGIC) goto unsupported;
    image_size=nt->OptionalHeader.SizeOfImage;

    memset(&scan,0,sizeof(scan));
    for(i=0;i<PATTERN_COUNT;++i) if(patterns[i].length) for(k=0;k<STEP;++k) {
        uint32_t hash;
        memcpy(&scan.anchors[i][k],patterns[i].bytes+patterns[i].anchor+k,4);
        hash=anchor_hash(scan.anchors[i][k]);
        scan.bitmap[hash>>3]|=(unsigned char)(1u<<(hash&7));
    }
    section=IMAGE_FIRST_SECTION(nt);
    for(i=0;i<nt->FileHeader.NumberOfSections;++i,++section) {
        DWORD rva=section->VirtualAddress, size=section->Misc.VirtualSize;
        if(!(section->Characteristics&IMAGE_SCN_MEM_EXECUTE) || rva>=image_size) continue;
        if(size>image_size-rva) size=image_size-rva;
        scan_section(&scan,base+rva,base+rva+size);
    }

    for(i=0;i<PATTERN_COUNT;++i) if(patterns[i].length && scan.matches[i]!=1) {
        _snprintf_s(error,error_size,_TRUNCATE,"%s: %s",patterns[i].name,scan.matches[i]?"more than one match":"not found");
        return 0;
    }
    for(i=0;i<API_COUNT;++i) if(patterns[i].length) found[i]=(uintptr_t)scan.match[i];
    for(r=0;r<sizeof(refs)/sizeof(refs[0]);++r) {
        const unsigned char *field=scan.match[refs[r].pattern]+refs[r].offset;
        int32_t relative;
        uintptr_t target;
        memcpy(&relative,field,4);
        target=(uintptr_t)(field+4)+(intptr_t)relative;
        if(target<(uintptr_t)base || target-(uintptr_t)base>=image_size) goto disagrees;
        if(!found[refs[r].api]) found[refs[r].api]=target;
        else if(found[refs[r].api]!=target) goto disagrees;
    }
    for(i=0;i<API_COUNT;++i) {
        if(!found[i]) { _snprintf_s(error,error_size,_TRUNCATE,"%s: not found",patterns[i].name); return 0; }
        for(j=0;j<i;++j) if(found[j]==found[i]) {
            _snprintf_s(error,error_size,_TRUNCATE,"%s and %s resolve to one address",patterns[j].name,patterns[i].name);
            return 0;
        }
    }
    memcpy(api,found,sizeof(found));
    return 1;
disagrees:
    _snprintf_s(error,error_size,_TRUNCATE,"%s: %s calls another address",patterns[refs[r].api].name,patterns[refs[r].pattern].name);
    return 0;
unsupported:
    _snprintf_s(error,error_size,_TRUNCATE,"unsupported host image");
    return 0;
}
