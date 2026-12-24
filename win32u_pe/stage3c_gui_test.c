/* Stage 3C: Unmodified Windows x64 GUI test executable.
 *
 * Imports ONLY standard Win32 DLLs (user32.dll + gdi32.dll + kernel32.dll + ucrtbase.dll),
 * which on Rust-os are genuine LGPL-2.1 Wine 10.0 PE32+ binaries loaded from
 * C:\Windows\System32\ over native ntdll.dll + win32u.dll — ZERO ldr/src/shim.rs!
 */
#include <windows.h>

static void raw_print(HANDLE h, const char *s) {
    DWORD written = 0;
    DWORD len = 0;
    while (s[len]) len++;
    WriteFile(h, s, len, &written, NULL);
}

static int g_painted = 0;
static int g_clicked = 0;

static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
    case WM_PAINT: {
        PAINTSTRUCT ps;
        HDC hdc = BeginPaint(hwnd, &ps);
        RECT rc = { 20, 50, 460, 290 };
        HBRUSH br = CreateSolidBrush(RGB(44, 44, 58));
        FillRect(hdc, &rc, br);
        DeleteObject(br);
        EndPaint(hwnd, &ps);
        g_painted = 1;
        return 0;
    }
    case WM_LBUTTONDOWN:
        g_clicked = 1;
        raw_print(GetStdHandle(STD_OUTPUT_HANDLE), "STAGE3C: WM_LBUTTONDOWN received!\n");
        PostQuitMessage(0);
        return 0;
    case WM_DESTROY:
        PostQuitMessage(0);
        return 0;
    default:
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
}

int main(void) {
    HANDLE out = GetStdHandle(STD_OUTPUT_HANDLE);
    raw_print(out, "STAGE3C: unmodified Win32 GUI exe starting on Wine 10.0 user32+gdi32!\n");

    WNDCLASSEXW wc;
    memset(&wc, 0, sizeof(wc));
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = WndProc;
    wc.hInstance = GetModuleHandleW(NULL);
    wc.lpszClassName = L"RustOsStage3C";
    if (!RegisterClassExW(&wc)) {
        raw_print(out, "STAGE3C-FAIL: RegisterClassExW failed\n");
        return 1;
    }

    HWND hwnd = CreateWindowExW(
        0, L"RustOsStage3C", L"Wine 10.0 Win32 Window",
        WS_OVERLAPPEDWINDOW, 180, 140, 480, 320,
        NULL, NULL, wc.hInstance, NULL
    );
    if (!hwnd) {
        raw_print(out, "STAGE3C-FAIL: CreateWindowExW failed\n");
        return 2;
    }
    ShowWindow(hwnd, SW_SHOW);
    /* Real message loop: WM_PAINT paints, WM_LBUTTONDOWN clicks
     * (HMP-injected) and posts quit; WM_DESTROY posts quit. */
    MSG msg;
    while (GetMessage(&msg, NULL, 0, 0)) {
        TranslateMessage(&msg);
        DispatchMessage(&msg);
    }
    if (g_painted && g_clicked) {
        raw_print(out, "STAGE3C-GUI-PASS: WM_PAINT + WM_LBUTTONDOWN verified on Wine 10.0 user32.dll + gdi32.dll over native win32u.dll + ntdll.dll (0 shims)\n");
        return 0;
    }
    raw_print(out, "STAGE3C-FAIL: loop ended without paint+click\n");
    return 3;
}
