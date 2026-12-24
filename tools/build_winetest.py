#!/usr/bin/env python3
"""Build a standalone Wine-10.0-API conformance test binary (`WINETEST.EXE`).

Exercises Rust-os's native `C:\\Windows\\System32\\ntdll.dll` + Wine 10.0
`kernel32.dll`/`kernelbase.dll` (0 `ldr/src/shim.rs` shims) across 5 core
conformance suites modeled directly on `.ref/wine-10.0/dlls/ntdll/tests/`:
  - rtlbitmap  (RtlInitializeBitMap, RtlSetBits, RtlClearBits, RtlAreBitsSet/Clear, RtlFindClearBitsAndSet)
  - rtlstr     (RtlInitUnicodeString, RtlInitAnsiString, RtlInitString, RtlCompareUnicodeString, RtlCompareString, RtlEqualUnicodeString, RtlUpcaseUnicodeChar)
  - heap       (GetProcessHeap, HeapAlloc, HeapReAlloc, HeapSize, HeapFree)
  - virtual    (VirtualAlloc, VirtualQuery, VirtualProtect, VirtualFree)
  - file       (CreateFileW, ReadFile, GetFileSizeEx, GetVolumeInformationW, CloseHandle)

Prints exact PASS/FAIL/SKIP counts per suite to stdout/serial.
"""
import os
import subprocess

CC = "x86_64-w64-mingw32-gcc"

SRC = r'''
#include <windows.h>
#include <stdio.h>
#include <stdint.h>
#include <string.h>

typedef struct _UNICODE_STRING {
    USHORT Length;
    USHORT MaximumLength;
    PWSTR  Buffer;
} MY_UNICODE_STRING;

typedef struct _ANSI_STRING {
    USHORT Length;
    USHORT MaximumLength;
    PSTR   Buffer;
} MY_ANSI_STRING;

typedef struct _RTL_BITMAP {
    ULONG  SizeOfBitMap;
    PULONG Buffer;
} MY_RTL_BITMAP;

static int g_pass = 0, g_fail = 0, g_skip = 0;
static int s_pass = 0, s_fail = 0, s_skip = 0;

#define CHECK(cond, msg) do { \
    if (cond) { g_pass++; s_pass++; } \
    else { g_fail++; s_fail++; printf("  FAIL: %s (line %d)\n", msg, __LINE__); } \
} while (0)

#define SKIP(msg) do { g_skip++; s_skip++; printf("  SKIP: %s\n", msg); } while (0)

static void begin_suite(const char *name) {
    s_pass = s_fail = s_skip = 0;
    printf("WINETEST: suite=%s\n", name);
}
static void end_suite(const char *name) {
    printf("WINETEST: result %s pass=%d fail=%d skip=%d\n", name, s_pass, s_fail, s_skip);
}

int main(void) {
    HMODULE hnt = GetModuleHandleA("ntdll.dll");
    CHECK(hnt != NULL, "GetModuleHandleA(ntdll.dll)");
    HMODULE hnt_w = GetModuleHandleW(L"ntdll.dll");
    CHECK(hnt_w != NULL && hnt_w == hnt, "GetModuleHandleW(ntdll.dll) matches A");

    /* --- 1. rtlbitmap --- */
    begin_suite("rtlbitmap");
    typedef VOID (WINAPI *fn_init_bm)(MY_RTL_BITMAP*, PULONG, ULONG);
    typedef VOID (WINAPI *fn_bits)(MY_RTL_BITMAP*, ULONG, ULONG);
    typedef BOOLEAN (WINAPI *fn_are)(MY_RTL_BITMAP*, ULONG, ULONG);
    typedef ULONG (WINAPI *fn_fcbs)(MY_RTL_BITMAP*, ULONG, ULONG);
    fn_init_bm pInit = (fn_init_bm)GetProcAddress(hnt, "RtlInitializeBitMap");
    fn_bits pSet = (fn_bits)GetProcAddress(hnt, "RtlSetBits");
    fn_bits pClr = (fn_bits)GetProcAddress(hnt, "RtlClearBits");
    fn_are pAreSet = (fn_are)GetProcAddress(hnt, "RtlAreBitsSet");
    fn_are pAreClr = (fn_are)GetProcAddress(hnt, "RtlAreBitsClear");
    fn_fcbs pFcbs = (fn_fcbs)GetProcAddress(hnt, "RtlFindClearBitsAndSet");
    if (pInit && pSet && pClr && pAreSet && pAreClr && pFcbs) {
        ULONG buf[8];
        memset(buf, 0, sizeof(buf));
        MY_RTL_BITMAP bm;
        pInit(&bm, buf, 256);
        CHECK(bm.SizeOfBitMap == 256, "bitmap size == 256");
        CHECK(pAreClr(&bm, 0, 256) == TRUE, "initially all clear");
        CHECK(pAreSet(&bm, 0, 1) == FALSE, "initially not set");
        pSet(&bm, 5, 10);
        CHECK(pAreSet(&bm, 5, 10) == TRUE, "range [5,15) set");
        CHECK(pAreClr(&bm, 0, 5) == TRUE, "range [0,5) still clear");
        CHECK(pAreClr(&bm, 15, 20) == TRUE, "range [15,35) still clear");
        ULONG idx = pFcbs(&bm, 4, 0);
        CHECK(idx == 0, "FindClearBitsAndSet(4,0) == 0");
        CHECK(pAreSet(&bm, 0, 4) == TRUE, "allocated range [0,4) set");
        pClr(&bm, 5, 10);
        CHECK(pAreClr(&bm, 5, 10) == TRUE, "range [5,15) cleared");
        CHECK(pAreSet(&bm, 0, 4) == TRUE, "range [0,4) unaffected");
    } else {
        SKIP("missing Rtl*BitMap exports");
    }
    end_suite("rtlbitmap");

    /* --- 2. rtlstr --- */
    begin_suite("rtlstr");
    typedef VOID (WINAPI *fn_iu)(MY_UNICODE_STRING*, PCWSTR);
    typedef VOID (WINAPI *fn_is)(MY_ANSI_STRING*, PCSTR);
    typedef LONG (WINAPI *fn_cu)(const MY_UNICODE_STRING*, const MY_UNICODE_STRING*, BOOLEAN);
    typedef LONG (WINAPI *fn_cs)(const MY_ANSI_STRING*, const MY_ANSI_STRING*, BOOLEAN);
    typedef BOOLEAN (WINAPI *fn_eu)(const MY_UNICODE_STRING*, const MY_UNICODE_STRING*, BOOLEAN);
    typedef WCHAR (WINAPI *fn_up)(WCHAR);
    fn_iu pIu = (fn_iu)GetProcAddress(hnt, "RtlInitUnicodeString");
    fn_is pIs = (fn_is)GetProcAddress(hnt, "RtlInitString");
    fn_cu pCu = (fn_cu)GetProcAddress(hnt, "RtlCompareUnicodeString");
    fn_cs pCs = (fn_cs)GetProcAddress(hnt, "RtlCompareString");
    fn_eu pEu = (fn_eu)GetProcAddress(hnt, "RtlEqualUnicodeString");
    fn_up pUp = (fn_up)GetProcAddress(hnt, "RtlUpcaseUnicodeChar");
    if (pIu && pIs && pCu && pCs && pEu && pUp) {
        MY_UNICODE_STRING u1, u2, u3;
        pIu(&u1, L"RustOS");
        pIu(&u2, L"rustos");
        pIu(&u3, L"Other");
        CHECK(u1.Length == 12 && u1.MaximumLength == 14, "RtlInitUnicodeString lengths");
        CHECK(pCu(&u1, &u2, TRUE) == 0, "RtlCompareUnicodeString ci equal");
        CHECK(pCu(&u1, &u2, FALSE) != 0, "RtlCompareUnicodeString cs not equal");
        CHECK(pEu(&u1, &u2, TRUE) == TRUE, "RtlEqualUnicodeString ci true");
        CHECK(pEu(&u1, &u3, TRUE) == FALSE, "RtlEqualUnicodeString false");
        CHECK(pUp(L'z') == L'Z' && pUp(L'A') == L'A', "RtlUpcaseUnicodeChar");
        MY_ANSI_STRING a1, a2;
        pIs(&a1, "Wine");
        pIs(&a2, "WINE");
        CHECK(a1.Length == 4 && a1.MaximumLength == 5, "RtlInitString lengths");
        CHECK(pCs(&a1, &a2, TRUE) == 0, "RtlCompareString ci equal");
        CHECK(pCs(&a1, &a2, FALSE) != 0, "RtlCompareString cs not equal");
    } else {
        SKIP("missing Rtl*String exports");
    }
    end_suite("rtlstr");

    /* --- 3. heap --- */
    begin_suite("heap");
    HANDLE hp = GetProcessHeap();
    CHECK(hp != NULL, "GetProcessHeap != NULL");
    unsigned char *p = (unsigned char *)HeapAlloc(hp, HEAP_ZERO_MEMORY, 256);
    CHECK(p != NULL, "HeapAlloc(256)");
    if (p) {
        CHECK(p[0] == 0 && p[255] == 0, "HEAP_ZERO_MEMORY cleared");
        for (int i = 0; i < 256; i++) p[i] = (unsigned char)i;
        SIZE_T sz = HeapSize(hp, 0, p);
        CHECK(sz >= 256, "HeapSize >= 256");
        unsigned char *p2 = (unsigned char *)HeapReAlloc(hp, 0, p, 1024);
        CHECK(p2 != NULL, "HeapReAlloc(1024)");
        if (p2) {
            CHECK(p2[0] == 0 && p2[127] == 127 && p2[255] == 255, "HeapReAlloc preserved data");
            CHECK(HeapFree(hp, 0, p2) != 0, "HeapFree");
        }
    }
    end_suite("heap");

    /* --- 4. virtual --- */
    begin_suite("virtual");
    void *va = VirtualAlloc(NULL, 65536, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    CHECK(va != NULL, "VirtualAlloc(64K RW)");
    if (va) {
        memset(va, 0x5A, 4096);
        CHECK(((unsigned char *)va)[4095] == 0x5A, "VirtualAlloc writable");
        MEMORY_BASIC_INFORMATION mbi;
        SIZE_T q = VirtualQuery(va, &mbi, sizeof(mbi));
        CHECK(q == sizeof(mbi), "VirtualQuery returned full MBI");
        CHECK(mbi.State == MEM_COMMIT, "VirtualQuery State == MEM_COMMIT");
        DWORD old = 0;
        CHECK(VirtualProtect(va, 4096, PAGE_READONLY, &old) != 0, "VirtualProtect RO");
        CHECK(VirtualProtect(va, 4096, PAGE_READWRITE, &old) != 0, "VirtualProtect RW");
        CHECK(VirtualFree(va, 0, MEM_RELEASE) != 0, "VirtualFree RELEASE");
    }
    end_suite("virtual");

    /* --- 5. file & volume --- */
    begin_suite("file");
    HANDLE hf = CreateFileW(L"C:\\HELLO.TXT", GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    CHECK(hf != INVALID_HANDLE_VALUE, "CreateFileW(C:\\HELLO.TXT)");
    if (hf != INVALID_HANDLE_VALUE) {
        LARGE_INTEGER fsz;
        fsz.QuadPart = 0;
        CHECK(GetFileSizeEx(hf, &fsz) && fsz.QuadPart > 0, "GetFileSizeEx > 0");
        char buf[128];
        DWORD rd = 0;
        memset(buf, 0, sizeof(buf));
        CHECK(ReadFile(hf, buf, sizeof(buf) - 1, &rd, NULL) && rd > 0, "ReadFile > 0 bytes");
        CHECK(strstr(buf, "hello") != NULL, "HELLO.TXT contains 'hello'");
        CHECK(CloseHandle(hf) != 0, "CloseHandle");
    }
    WCHAR vname[64], fsname[64];
    DWORD serial = 0, mcl = 0, flags = 0;
    BOOL vok = GetVolumeInformationW(L"C:\\", vname, 64, &serial, &mcl, &flags, fsname, 64);
    CHECK(vok != 0, "GetVolumeInformationW(C:\\)");
    if (vok) {
        CHECK(serial == 0x52555354u, "volume serial == RUST");
        CHECK(wcscmp(fsname, L"FAT32") == 0, "fsname == FAT32");
    }
    end_suite("file");

    /* --- 6. path --- */
    begin_suite("path");
    typedef ULONG (WINAPI *fn_fpn)(PCWSTR, ULONG, PWSTR, PWSTR*);
    typedef ULONG (WINAPI *fn_dev)(PCWSTR);
    fn_fpn pFpn = (fn_fpn)GetProcAddress(hnt, "RtlGetFullPathName_U");
    fn_dev pDev = (fn_dev)GetProcAddress(hnt, "RtlIsDosDeviceName_U");
    if (pFpn && pDev) {
        WCHAR pbuf[128];
        PWSTR fpart = NULL;
        ULONG plen = pFpn(L"hello.txt", sizeof(pbuf), pbuf, &fpart);
        CHECK(plen > 0 && wcscmp(pbuf, L"C:\\hello.txt") == 0, "RtlGetFullPathName_U relative");
        CHECK(fpart != NULL && wcscmp(fpart, L"hello.txt") == 0, "RtlGetFullPathName_U file_part");
        CHECK(pFpn(L"C:/Windows/System32", sizeof(pbuf), pbuf, &fpart) > 0 && wcscmp(pbuf, L"C:\\Windows\\System32") == 0, "RtlGetFullPathName_U slashes");
        CHECK(pDev(L"CON") != 0, "RtlIsDosDeviceName_U(CON)");
        CHECK(pDev(L"NUL") != 0, "RtlIsDosDeviceName_U(NUL)");
        CHECK(pDev(L"COM1") != 0, "RtlIsDosDeviceName_U(COM1)");
        CHECK(pDev(L"hello.txt") == 0, "RtlIsDosDeviceName_U(hello.txt)==0");
    } else {
        SKIP("missing RtlGetFullPathName_U / RtlIsDosDeviceName_U");
    }
    end_suite("path");

    /* --- 7. sync --- */
    begin_suite("sync");
    HANDLE ev = CreateEventW(NULL, TRUE, FALSE, NULL);
    CHECK(ev != NULL, "CreateEventW");
    if (ev) {
        CHECK(WaitForSingleObject(ev, 0) == WAIT_TIMEOUT, "event initially nonsignaled");
        CHECK(SetEvent(ev) != 0, "SetEvent");
        CHECK(WaitForSingleObject(ev, 0) == WAIT_OBJECT_0, "event signaled");
        CHECK(ResetEvent(ev) != 0, "ResetEvent");
        CHECK(CloseHandle(ev) != 0, "CloseHandle(event)");
    }
    end_suite("sync");

    /* --- 8. reg --- */
    begin_suite("reg");
    HMODULE hadv = LoadLibraryA("advapi32.dll");
    typedef LONG (WINAPI *fn_rokw)(HKEY, LPCWSTR, DWORD, REGSAM, PHKEY);
    typedef LONG (WINAPI *fn_rck)(HKEY);
    fn_rokw pRegOpen = hadv ? (fn_rokw)GetProcAddress(hadv, "RegOpenKeyExW") : NULL;
    fn_rck pRegClose = hadv ? (fn_rck)GetProcAddress(hadv, "RegCloseKey") : NULL;
    if (pRegOpen && pRegClose) {
        HKEY hk = NULL;
        LONG rc = pRegOpen(HKEY_LOCAL_MACHINE, L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", 0, KEY_READ, &hk);
        if (rc != 0) printf("  RegOpenKeyExW rc=%ld hk=%p\n", rc, hk);
        CHECK(rc == 0 && hk != NULL, "RegOpenKeyExW(CurrentVersion)");
        if (rc == 0 && hk) {
            CHECK(pRegClose(hk) == 0, "RegCloseKey");
        }
    } else {
        SKIP("advapi32.dll RegOpenKeyExW unavailable");
    }
    end_suite("reg");

    /* --- 9. user32 --- */
    begin_suite("user32");
    HMODULE hu32 = LoadLibraryA("user32.dll");
    typedef ATOM (WINAPI *fn_rcw)(const WNDCLASSW*);
    typedef HWND (WINAPI *fn_cwex)(DWORD, LPCWSTR, LPCWSTR, DWORD, int, int, int, int, HWND, HMENU, HINSTANCE, LPVOID);
    typedef BOOL (WINAPI *fn_gcr)(HWND, LPRECT);
    typedef BOOL (WINAPI *fn_dw)(HWND);
    typedef BOOL (WINAPI *fn_pm)(HWND, UINT, WPARAM, LPARAM);
    typedef BOOL (WINAPI *fn_pk)(LPMSG, HWND, UINT, UINT, UINT);
    typedef LRESULT (WINAPI *fn_sm)(HWND, UINT, WPARAM, LPARAM);
    typedef LRESULT (WINAPI *fn_dwproc)(HWND, UINT, WPARAM, LPARAM);
    fn_rcw pRegCls = hu32 ? (fn_rcw)GetProcAddress(hu32, "RegisterClassW") : NULL;
    fn_cwex pCreateW = hu32 ? (fn_cwex)GetProcAddress(hu32, "CreateWindowExW") : NULL;
    fn_gcr pGetCR = hu32 ? (fn_gcr)GetProcAddress(hu32, "GetClientRect") : NULL;
    fn_dw pDestroyW = hu32 ? (fn_dw)GetProcAddress(hu32, "DestroyWindow") : NULL;
    fn_pm pPostM = hu32 ? (fn_pm)GetProcAddress(hu32, "PostMessageW") : NULL;
    fn_pk pPeekM = hu32 ? (fn_pk)GetProcAddress(hu32, "PeekMessageW") : NULL;
    fn_sm pSendM = hu32 ? (fn_sm)GetProcAddress(hu32, "SendMessageW") : NULL;
    fn_dwproc pDefW = hu32 ? (fn_dwproc)GetProcAddress(hu32, "DefWindowProcW") : NULL;
    if (pRegCls && pCreateW && pGetCR && pDestroyW && pPostM && pPeekM && pSendM && pDefW) {
        WNDCLASSW wc;
        memset(&wc, 0, sizeof(wc));
        wc.lpfnWndProc = pDefW;
        wc.hInstance = GetModuleHandleW(NULL);
        wc.lpszClassName = L"WTTestClass";
        ATOM atom = pRegCls(&wc);
        CHECK(atom != 0, "RegisterClassW(WTTestClass)");
        HWND hw = pCreateW(0, L"WTTestClass", L"WT Parent", WS_OVERLAPPEDWINDOW, 40, 40, 320, 200, NULL, NULL, wc.hInstance, NULL);
        CHECK(hw != NULL, "CreateWindowExW(parent)");
        if (hw) {
            RECT rc;
            memset(&rc, 0, sizeof(rc));
            CHECK(pGetCR(hw, &rc) != 0 && rc.right > 0 && rc.bottom > 0, "GetClientRect(parent)");
            HWND hc = pCreateW(0, L"EDIT", L"hi", WS_CHILD | WS_VISIBLE, 10, 10, 180, 24, hw, NULL, wc.hInstance, NULL);
            CHECK(hc != NULL, "CreateWindowExW(child EDIT)");
            CHECK(pPostM(hw, WM_USER + 7, 0x1234, 0x5678) != 0, "PostMessageW(WM_USER+7)");
            MSG msg;
            memset(&msg, 0, sizeof(msg));
            BOOL got = pPeekM(&msg, hw, WM_USER + 7, WM_USER + 7, PM_REMOVE);
            CHECK(got && msg.message == WM_USER + 7 && msg.wParam == 0x1234, "PeekMessageW(WM_USER+7)");
            if (hc) CHECK(pDestroyW(hc) != 0, "DestroyWindow(child)");
            CHECK(pDestroyW(hw) != 0, "DestroyWindow(parent)");
        }
    } else {
        SKIP("user32.dll exports unavailable");
    }
    end_suite("user32");

    printf("WINETEST-SUMMARY: total_pass=%d total_fail=%d total_skip=%d\n", g_pass, g_fail, g_skip);
    return g_fail == 0 ? 0 : 1;
}
'''


def main():
    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out_dir = os.path.join(repo, "target", "stage3a")
    os.makedirs(out_dir, exist_ok=True)
    c_path = os.path.join(out_dir, "winetest.c")
    exe_path = os.path.join(out_dir, "winetest.exe")
    with open(c_path, "w", encoding="utf-8") as f:
        f.write(SRC)
    subprocess.check_call([CC, "-O2", c_path, "-lkernel32", "-o", exe_path])
    print(f"wrote {exe_path} ({os.path.getsize(exe_path)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
