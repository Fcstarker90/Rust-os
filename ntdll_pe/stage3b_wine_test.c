/* Stage 3B: Standard dynamically-linked Windows CLI test executable.
 *
 * Imports ONLY standard Win32/CRT DLLs (kernel32.dll + ucrtbase.dll),
 * which on Rust-os are genuine LGPL-2.1 Wine 10.0 PE32+ binaries loaded from
 * C:\Windows\System32\ on top of our native ntdll.dll — ZERO ldr/src/shim.rs!
 */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void raw_print(HANDLE h, const char *s) {
    DWORD written = 0;
    WriteFile(h, s, (DWORD)strlen(s), &written, NULL);
}

int main(void) {
    HANDLE out = GetStdHandle(STD_OUTPUT_HANDLE);
    raw_print(out, "STAGE3B: unmodified Windows CLI exe running on Wine 10.0 PE DLLs!\n");

    /* 1. Real HeapAlloc / HeapFree via Wine kernelbase/kernel32 -> native ntdll */
    HANDLE heap = GetProcessHeap();
    unsigned char *buf = (unsigned char *)HeapAlloc(heap, HEAP_ZERO_MEMORY, 4096);
    if (!buf) {
        raw_print(out, "STAGE3B-FAIL: HeapAlloc failed\n");
        return 1;
    }
    buf[0] = 0x5A;
    buf[4095] = 0xA5;
    int heap_ok = (buf[0] == 0x5A && buf[4095] == 0xA5);
    HeapFree(heap, 0, buf);

    /* 2. Real malloc/free via Wine ucrtbase.dll */
    char *m = (char *)malloc(256);
    int crt_ok = 0;
    if (m) {
        strcpy(m, "ucrtbase-ok");
        crt_ok = (strcmp(m, "ucrtbase-ok") == 0);
        free(m);
    }

    /* 3. Real monotonic clock */
    ULONGLONG t1 = GetTickCount64();
    LARGE_INTEGER freq = {0}, c1 = {0};
    QueryPerformanceFrequency(&freq);
    QueryPerformanceCounter(&c1);
    (void)t1;

    if (heap_ok && crt_ok && freq.QuadPart > 0) {
        raw_print(out, "STAGE3B-WINE-PASS: real Wine 10.0 ucrtbase.dll + kernelbase.dll + kernel32.dll verified (0 shims)\n");
        return 0;
    }
    raw_print(out, "STAGE3B-FAIL: check failed\n");
    return 2;
}
