/*
 * Plume's x86 probe: the program the Windows-support self test runs to show that x86 code
 * really executes (through FEXCore on an ARM64 device). It does some integer and floating
 * point work whose result is known, and prints one line. No C runtime, only kernel32.
 *
 * Rebuild with ./build.sh (needs mingw-w64); the two .exe files are committed.
 */
#include <windows.h>

#ifdef _WIN64
#define ARCH "x86_64"
#else
#define ARCH "x86"
#endif

/* Keeps the compiler from computing the answers at build time. */
static volatile unsigned int seed = 2166136261u;
static volatile int terms = 100000;

static char *put(char *out, const char *text)
{
    while (*text) *out++ = *text++;
    return out;
}

static char *put_hex(char *out, unsigned int value)
{
    int shift;
    for (shift = 28; shift >= 0; shift -= 4) *out++ = "0123456789abcdef"[(value >> shift) & 15];
    return out;
}

void plume_probe(void)
{
    char line[128], *out = line;
    unsigned int hash = seed;
    double sum = 0.0;
    int i, count = terms;
    DWORD written;

    for (i = 1; i <= count; i++) {
        hash = (hash ^ (unsigned int)i) * 16777619u; /* FNV-1a over the counter */
        sum += 1.0 / ((double)i * (double)i);        /* tends to pi^2 / 6 */
    }

    out = put(out, "plume-probe " ARCH " int=");
    out = put_hex(out, hash);
    out = put(out, " float=");
    out = put_hex(out, (unsigned int)(sum * 1000000.0));
    out = put(out, "\r\n");
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), line, (DWORD)(out - line), &written, NULL);
    ExitProcess(0);
}
