/* Stage 3A test middle DLL: test_a.dll (depends on test_b.dll + forwards exports) */
typedef unsigned long long uint64_t;
typedef unsigned int uint32_t;

extern int __declspec(dllimport) NtWriteFile(
    uint64_t h, uint64_t ev, void *apc, void *ctx,
    void *iosb, const void *buf, uint32_t len, void *off, void *key);
extern int __declspec(dllimport) b_add(int a, int b);

static void say(const char *s) {
    uint64_t iosb[2] = {0, 0};
    uint32_t n = 0;
    while (s[n]) n++;
    NtWriteFile(4, 0, (void *)0, (void *)0, iosb, s, n, (void *)0, (void *)0);
}

int DllMain(uint64_t h, uint32_t reason, void *reserved) {
    (void)h; (void)reserved;
    if (reason == 1) {
        say("DLLMAIN: test_a.dll ATTACH\n");
    }
    return 1;
}

int a_calc(int x, int y) {
    return b_add(x, y) + 100;
}
