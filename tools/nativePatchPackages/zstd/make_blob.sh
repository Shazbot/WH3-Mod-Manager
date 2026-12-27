#!/bin/bash
# make_blob.sh: wh3.c + src (zstd 1.5.6, BSD licence, unchanged) -> blob.dll (clang from WSL, Microsoft linker). patch.py takes code, constants and unwind data from it.
cd "$(dirname "$0")" || exit 1
L="/mnt/d/Microsoft Visual Studio/2022/Community/VC/Tools/MSVC/14.44.35207/bin/Hostx64/x64/link.exe"
clang --target=x86_64-pc-windows-msvc -fmsc-version=0 -fno-ms-compatibility -fno-ms-extensions -fgnuc-version=11.0 ${O:--O3} -ffreestanding -nostdinc -isystem "$(clang -print-resource-dir)/include" -isystem shim -mtune=haswell -fno-stack-protector -mno-stack-arg-probe -fno-ident -fasynchronous-unwind-tables -ffunction-sections -fdata-sections -w -c wh3.c -o blob.obj || exit 1
"$L" /nologo /DLL /NOENTRY /NODEFAULTLIB /OPT:REF /OPT:ICF /EXPORT:wh3_zstd /MERGE:.rdata=.text /BREPRO /OUT:blob.dll blob.obj || exit 1
rm -f blob.obj blob.exp blob.lib; objdump -h blob.dll | grep -A1 "^ *[0-9]"; sha256sum blob.dll
