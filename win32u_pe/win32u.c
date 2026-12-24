/* Native Rust-os C:\Windows\System32\win32u.dll
 *
 * Bridges Wine 10.0 user32.dll and gdi32.dll directly onto Rust-os's
 * win32k multi-surface DWM compositor (SSDT 56..72).
 * Zero external dependencies other than native ntdll.dll.
 */
#include <stdint.h>

typedef int32_t  NTSTATUS;
typedef uint32_t DWORD;
typedef int32_t  BOOL;
typedef uint16_t WCHAR;
typedef uint64_t HANDLE;
typedef uint64_t HWND;
typedef uint64_t HDC;
typedef uint64_t HBRUSH;
typedef uint64_t HFONT;
typedef uint64_t SIZE_T;

#define STATUS_SUCCESS         ((NTSTATUS)0x00000000)
#define STATUS_NOT_IMPLEMENTED ((NTSTATUS)0xC0000002)
#define TRUE  1
#define FALSE 0
#define NULL  ((void *)0)

/* SSDT indices (ABI_MAP.md — compositor surfaces & input, M3/M4) */
#define SSDT_GDI_CREATE_SURFACE   56
#define SSDT_GDI_DESTROY_SURFACE  57
#define SSDT_GDI_PRESENT_SURFACE  58
#define SSDT_GDI_MOVE_SURFACE     59
#define SSDT_GDI_RESIZE_SURFACE   60
#define SSDT_GDI_POLL_INPUT       62
#define SSDT_GDI_CAPTURE_SCREEN   63

extern void ntdll_log_missing(const char *imp, const char *dll, const char *sym);

static inline uint64_t raw_syscall6(
    uint64_t num, uint64_t a1, uint64_t a2, uint64_t a3,
    uint64_t a4, uint64_t a5, uint64_t a6
) {
    uint64_t ret;
    __asm__ volatile(
        "sub $0x48, %%rsp\n\t"
        "mov %6, 0x20(%%rsp)\n\t"
        "mov %7, 0x28(%%rsp)\n\t"
        "mov %1, %%rax\n\t"
        "mov %2, %%r10\n\t"
        "mov %3, %%rdx\n\t"
        "mov %4, %%r8\n\t"
        "mov %5, %%r9\n\t"
        "syscall\n\t"
        "add $0x48, %%rsp\n\t"
        : "=a"(ret)
        : "r"(num), "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a5), "r"(a6)
        : "rcx", "rdx", "r8", "r9", "r10", "r11", "memory"
    );
    return ret;
}

typedef struct _UNICODE_STRING {
    uint16_t Length;
    uint16_t MaximumLength;
    WCHAR   *Buffer;
} UNICODE_STRING;

typedef struct _RECT {
    int32_t left, top, right, bottom;
} RECT;

typedef struct _POINT {
    int32_t x, y;
} POINT;

typedef struct _MSG {
    HWND     hwnd;
    uint32_t message;
    uint64_t wParam;
    int64_t  lParam;
    uint32_t time;
    POINT    pt;
} MSG;

typedef struct _SURFACE_INFO {
    uint64_t handle;
    uint64_t user_va;
    uint32_t stride;
    uint32_t width;
    uint32_t height;
    uint32_t flags;
} SURFACE_INFO;

typedef struct _INPUT_EVENT {
    uint32_t kind;
    int32_t  x;
    int32_t  y;
    uint32_t code;
    uint32_t modifiers;
    uint32_t char_u32;
    int32_t  wheel_delta;
    uint32_t timestamp_us;
} INPUT_EVENT;

/* Minimal tracked window state for native Stage 3C bring-up. */
static SURFACE_INFO g_surf;
static int g_surf_alive = 0;
static HWND g_main_hwnd = 0x10010;
static int g_need_paint = 0;
static int g_quit_posted = 0;
static int32_t g_win_x = 180, g_win_y = 140;
static uint32_t g_win_w = 480, g_win_h = 320;

static void fill_surface_rect(int32_t x0, int32_t y0, int32_t x1, int32_t y1, uint32_t argb) {
    if (!g_surf_alive || !g_surf.user_va) return;
    if (x0 < 0) x0 = 0;
    if (y0 < 0) y0 = 0;
    if (x1 > (int32_t)g_surf.width) x1 = (int32_t)g_surf.width;
    if (y1 > (int32_t)g_surf.height) y1 = (int32_t)g_surf.height;
    uint8_t *base = (uint8_t *)g_surf.user_va;
    for (int32_t y = y0; y < y1; y++) {
        uint32_t *row = (uint32_t *)(base + (uint64_t)y * g_surf.stride);
        for (int32_t x = x0; x < x1; x++) {
            row[x] = argb;
        }
    }
}

BOOL DllMain(void *inst, DWORD reason, void *reserved) {
    (void)inst; (void)reason; (void)reserved;
    return TRUE;
}

/* Core NtUser* hooks wired to win32k multi-surface compositor */
uint64_t NtUserCallOneParam(uint64_t param, uint32_t code) {
    (void)param; (void)code;
    return 0;
}

uint64_t NtUserCallNoParam(uint32_t code) {
    (void)code;
    return 0;
}

uint64_t NtUserCallTwoParam(uint64_t a, uint64_t b, uint32_t code) {
    (void)a; (void)b; (void)code;
    return 0;
}

BOOL NtUserShowWindow(HWND hwnd, int32_t cmd) {
    (void)hwnd; (void)cmd;
    if (g_surf_alive) {
        g_need_paint = 1;
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

HWND NtUserCreateWindowEx(
    uint32_t ex_style, UNICODE_STRING *class_name, UNICODE_STRING *version,
    UNICODE_STRING *window_name, uint32_t style,
    int32_t x, int32_t y, int32_t w, int32_t h,
    HWND parent, HANDLE menu, HANDLE inst, void *param, uint32_t flags, void *ctx
) {
    (void)ex_style; (void)class_name; (void)version; (void)window_name;
    (void)style; (void)parent; (void)menu; (void)inst; (void)param; (void)flags; (void)ctx;
    if (w > 0 && w <= 1920) g_win_w = (uint32_t)w;
    if (h > 0 && h <= 1010) g_win_h = (uint32_t)h;
    if (x >= 0 && x < 1600) g_win_x = x;
    if (y >= 0 && y < 800) g_win_y = y;
    NTSTATUS st = (NTSTATUS)raw_syscall6(
        SSDT_GDI_CREATE_SURFACE,
        g_win_w, g_win_h, (uint64_t)g_win_x, (uint64_t)g_win_y, 0, (uint64_t)&g_surf
    );
    if (st == STATUS_SUCCESS && g_surf.user_va) {
        g_surf_alive = 1;
        fill_surface_rect(0, 0, (int32_t)g_surf.width, (int32_t)g_surf.height, 0xFF1E1E24u);
        fill_surface_rect(0, 0, (int32_t)g_surf.width, 32, 0xFF2B2B36u);
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    g_need_paint = 1;
    return g_main_hwnd;
}

BOOL NtUserDestroyWindow(HWND hwnd) {
    (void)hwnd;
    if (g_surf_alive) {
        raw_syscall6(SSDT_GDI_DESTROY_SURFACE, g_surf.handle, 0, 0, 0, 0, 0);
        g_surf_alive = 0;
    }
    g_quit_posted = 1;
    return TRUE;
}

BOOL NtUserGetMessage(MSG *msg, HWND hwnd, uint32_t min_f, uint32_t max_f) {
    (void)min_f; (void)max_f;
    if (!msg) return FALSE;
    if (g_quit_posted) {
        msg->hwnd = hwnd;
        msg->message = 0x0012; /* WM_QUIT */
        msg->wParam = 0;
        msg->lParam = 0;
        return FALSE;
    }
    if (g_need_paint) {
        g_need_paint = 0;
        msg->hwnd = g_main_hwnd;
        msg->message = 0x000F; /* WM_PAINT */
        msg->wParam = 0;
        msg->lParam = 0;
        return TRUE;
    }
    INPUT_EVENT ev;
    if (g_surf_alive && raw_syscall6(SSDT_GDI_POLL_INPUT, g_surf.handle, (uint64_t)&ev, 100, 0, 0, 0) == STATUS_SUCCESS) {
        msg->hwnd = g_main_hwnd;
        msg->pt.x = ev.x;
        msg->pt.y = ev.y;
        msg->time = ev.timestamp_us / 1000;
        if (ev.kind == 2 /* mouse down */) {
            msg->message = 0x0201; /* WM_LBUTTONDOWN */
            msg->wParam = 1;
            msg->lParam = ((int64_t)(ev.y & 0xFFFF) << 16) | (ev.x & 0xFFFF);
            return TRUE;
        }
        if (ev.kind == 9 /* close */) {
            msg->message = 0x0010; /* WM_CLOSE */
            return TRUE;
        }
    }
    msg->hwnd = g_main_hwnd;
    msg->message = 0x0000; /* WM_NULL */
    return TRUE;
}

BOOL NtUserPeekMessage(MSG *msg, HWND hwnd, uint32_t min_f, uint32_t max_f, uint32_t remove) {
    (void)hwnd; (void)min_f; (void)max_f; (void)remove;
    if (g_need_paint && msg) {
        msg->hwnd = g_main_hwnd;
        msg->message = 0x000F;
        if (remove) g_need_paint = 0;
        return TRUE;
    }
    return FALSE;
}

uint32_t NtUserGetSystemMetrics(int32_t idx) {
    if (idx == 0) return 1920; /* SM_CXSCREEN */
    if (idx == 1) return 1080; /* SM_CYSCREEN */
    if (idx == 4) return 32;   /* SM_CYCAPTION */
    return 0;
}

BOOL NtUserSystemParametersInfo(uint32_t action, uint32_t param, void *pv, uint32_t win_ini) {
    (void)action; (void)param; (void)pv; (void)win_ini;
    return FALSE;
}

HDC NtUserGetDC(HWND hwnd) {
    (void)hwnd;
    return g_surf_alive ? (HDC)0xDC01 : 0;
}

int32_t NtUserReleaseDC(HWND hwnd, HDC hdc) {
    (void)hwnd; (void)hdc;
    return 1;
}

/* Core NtGdi* hooks */
HDC NtGdiCreateCompatibleDC(HDC hdc) {
    (void)hdc;
    return (HDC)0xDC02;
}

BOOL NtGdiDeleteObjectApp(HANDLE obj) {
    (void)obj;
    return TRUE;
}

int32_t NtGdiGetDeviceCaps(HDC hdc, int32_t idx) {
    (void)hdc;
    if (idx == 8) return 1920;   /* HORZRES */
    if (idx == 10) return 1080;  /* VERTRES */
    if (idx == 12) return 32;    /* BITSPIXEL */
    if (idx == 88) return 96;    /* LOGPIXELSX */
    if (idx == 90) return 96;    /* LOGPIXELSY */
    return 0;
}

BOOL NtGdiPatBlt(HDC hdc, int32_t x, int32_t y, int32_t w, int32_t h, uint32_t rop) {
    (void)hdc; (void)rop;
    if (g_surf_alive) {
        fill_surface_rect(x, y, x + w, y + h, 0xFF3A3A4Cu);
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

static uint16_t g_next_atom = 0xC001;
static uint8_t  g_saved_wc[128];
static uint16_t g_saved_atom = 0;

uint16_t NtUserRegisterClassExWOW(
    void *wc, UNICODE_STRING *name, UNICODE_STRING *version,
    void *class_menu, uint32_t fnid, uint32_t flags, uint32_t *wow
) {
    (void)name; (void)version; (void)class_menu; (void)fnid; (void)flags; (void)wow;
    uint16_t atom = g_next_atom++;
    if (wc) {
        const uint8_t *src = (const uint8_t *)wc;
        for (int i = 0; i < 80; i++) g_saved_wc[i] = src[i];
        g_saved_atom = atom;
    }
    return atom;
}

BOOL NtUserGetClassInfoEx(HANDLE inst, UNICODE_STRING *name, void *wc, void *menu, BOOL ansi) {
    (void)inst; (void)name; (void)menu; (void)ansi;
    if (!g_saved_atom) return FALSE;
    if (wc) {
        uint8_t *dst = (uint8_t *)wc;
        for (int i = 0; i < 80; i++) dst[i] = g_saved_wc[i];
    }
    return g_saved_atom;
}

uint32_t NtUserGetSystemDpiForProcess(HANDLE proc) {
    (void)proc;
    return 96;
}
