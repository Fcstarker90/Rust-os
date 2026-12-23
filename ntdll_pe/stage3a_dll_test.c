/* Stage 3A end-to-end PE32+ DLL loader verification binary.
 * Uses REAL ntdll.dll, test_a.dll, and test_b.dll from C:\Windows\System32\.
 */
typedef unsigned char uint8_t;
typedef unsigned long long uint64_t;
typedef unsigned int uint32_t;
typedef unsigned short uint16_t;
typedef int int32_t;

typedef struct _UNICODE_STRING {
    uint16_t Length;
    uint16_t MaximumLength;
    uint32_t _pad;
    uint16_t *Buffer;
} UNICODE_STRING;

typedef struct _ANSI_STRING {
    uint16_t Length;
    uint16_t MaximumLength;
    uint32_t _pad;
    char *Buffer;
} ANSI_STRING;

extern int __declspec(dllimport) NtWriteFile(
    uint64_t h, uint64_t ev, void *apc, void *ctx,
    void *iosb, const void *buf, uint32_t len, void *off, void *key);
extern int __declspec(dllimport) NtTerminateProcess(uint64_t proc, int32_t status);
extern void *__declspec(dllimport) RtlAllocateHeap(void *heap, uint32_t flags, uint64_t size);
extern uint8_t __declspec(dllimport) RtlFreeHeap(void *heap, uint32_t flags, void *ptr);
extern int32_t __declspec(dllimport) LdrGetDllHandle(const uint16_t *p, uint32_t *f, const UNICODE_STRING *n, void **h);
extern int32_t __declspec(dllimport) LdrGetProcedureAddress(void *base, const ANSI_STRING *n, uint32_t ord, void **out);
extern int __declspec(dllimport) a_calc(int x, int y);
extern int __declspec(dllimport) a_forwarded_add(int x, int y);
extern int __declspec(dllimport) a_forwarded_mul(int x, int y);
extern const char *__declspec(dllimport) wine_get_version(void);

static void say(const char *s) {
    uint64_t iosb[2] = {0, 0};
    uint32_t n = 0;
    while (s[n]) n++;
    NtWriteFile(4, 0, (void *)0, (void *)0, iosb, s, n, (void *)0, (void *)0);
}

void mainCRTStartup(void) {
    say("STAGE3A: ring-3 start\n");
    int c1 = a_calc(20, 22);           /* 142 */
    int c2 = a_forwarded_add(17, 25);  /* 42 */
    int c3 = a_forwarded_mul(6, 7);    /* 42 */

    void *p1 = RtlAllocateHeap((void *)0, 0x08, 256);
    void *p2 = RtlAllocateHeap((void *)0, 0x08, 128);
    int heap_ok = (p1 != (void *)0) && (p2 != (void *)0) && (p1 != p2);
    if (p1) RtlFreeHeap((void *)0, 0, p1);
    if (p2) RtlFreeHeap((void *)0, 0, p2);

    /* Test LdrGetDllHandle + LdrGetProcedureAddress on forwarded export! */
    static uint16_t name_buf[] = {'t','e','s','t','_','a','.','d','l','l',0};
    UNICODE_STRING un = {20, 22, 0, name_buf};
    void *h_a = (void *)0;
    int32_t st1 = LdrGetDllHandle((void *)0, (void *)0, &un, &h_a);
    static char sym_buf[] = "a_forwarded_add";
    ANSI_STRING an = {15, 16, 0, sym_buf};
    void *fn_ptr = (void *)0;
    int32_t st2 = LdrGetProcedureAddress(h_a, &an, 0, &fn_ptr);
    int ldr_ok = 0;
    if (st1 == 0 && st2 == 0 && fn_ptr != (void *)0) {
        typedef int (*add_fn)(int, int);
        ldr_ok = (((add_fn)fn_ptr)(10, 32) == 42);
    }

    const char *wv = wine_get_version();
    say("STAGE3A: wine_get_version=");
    say(wv);
    say("\n");

    if (c1 == 142 && c2 == 42 && c3 == 42 && heap_ok && ldr_ok) {
        say("STAGE3A-PASS: recursive PE DLLs + DllMain order + forwarders + LdrGetProcedureAddress verified\n");
        NtTerminateProcess((uint64_t)-1, 0);
    } else {
        say("STAGE3A-FAIL\n");
        NtTerminateProcess((uint64_t)-1, 1);
    }
}
