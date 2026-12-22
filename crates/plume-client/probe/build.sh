#!/bin/sh
# Builds the two probe executables. Needs gcc-mingw-w64.
set -eu
cd "$(dirname "$0")"
flags="-O2 -s -nostdlib -ffreestanding -fno-builtin -fno-asynchronous-unwind-tables -Wl,--subsystem,console -Wl,--no-insert-timestamp"
x86_64-w64-mingw32-gcc $flags -Wl,-e,plume_probe probe.c -o probe-x86_64.exe -lkernel32
i686-w64-mingw32-gcc $flags -mstackrealign -Wl,-e,_plume_probe probe.c -o probe-x86.exe -lkernel32
