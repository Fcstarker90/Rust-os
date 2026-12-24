/* Native Rust-os C:\Windows\System32\win32u.dll
 *
 * Bridges Wine 10.0 user32.dll and gdi32.dll directly onto Rust-os's
 * win32k multi-surface DWM compositor (SSDT 65..72).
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
#define STATUS_INVALID_PARAMETER ((NTSTATUS)0xC000000D)
#define TRUE  1
#define FALSE 0
#define NULL  ((void *)0)

/* SSDT indices (ABI_MAP.md — compositor surfaces & input, M3/M4) */
#define SSDT_GDI_CREATE_SURFACE   65
#define SSDT_GDI_DESTROY_SURFACE  66
#define SSDT_GDI_PRESENT_SURFACE  67
#define SSDT_GDI_MOVE_SURFACE     68
#define SSDT_GDI_RESIZE_SURFACE   69
#define SSDT_GDI_POLL_INPUT       70
#define SSDT_GDI_CAPTURE_SCREEN   71
#define SSDT_GDI_INJECT_INPUT     72

extern void ntdll_log_missing(const char *imp, const char *dll, const char *sym);

uint64_t raw_syscall6(
    uint64_t num, uint64_t a1, uint64_t a2, uint64_t a3,
    uint64_t a4, uint64_t a5, uint64_t a6
);
__asm__(
    ".text\n"
    ".globl raw_syscall6\n"
    "raw_syscall6:\n"
    "mov %rcx, %rax\n"
    "mov %rdx, %r10\n"
    "mov %r8,  %rdx\n"
    "mov %r9,  %r8\n"
    "mov 0x28(%rsp), %r9\n"
    "sub $0x48, %rsp\n"
    "mov 0x78(%rsp), %r11\n"
    "mov %r11, 0x20(%rsp)\n"
    "mov 0x80(%rsp), %r11\n"
    "mov %r11, 0x28(%rsp)\n"
    "syscall\n"
    "add $0x48, %rsp\n"
    "ret\n"
);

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
static uint32_t g_quit_code = 0;
static int32_t g_win_x = 180, g_win_y = 140;
static uint32_t g_win_w = 480, g_win_h = 320;
static uint64_t g_window_wndproc = 0;

/* Posted-message queue (depth 16, ring buffer). */
typedef struct _POSTED_MSG {
    HWND     hwnd;
    uint32_t message;
    uint64_t wParam;
    int64_t  lParam;
} POSTED_MSG;
static POSTED_MSG g_posted[16];
static int g_posted_head = 0;
static int g_posted_tail = 0;

static BOOL pop_posted(MSG *msg) {
    if (g_posted_head == g_posted_tail) return FALSE;
    POSTED_MSG *m = &g_posted[g_posted_head % 16];
    msg->hwnd = m->hwnd;
    msg->message = m->message;
    msg->wParam = m->wParam;
    msg->lParam = m->lParam;
    msg->time = 0;
    msg->pt.x = 0;
    msg->pt.y = 0;
    g_posted_head++;
    return TRUE;
}

/* Per-class registration table: Wine registers several internal
 * classes before the app class, so a single saved WNDCLASSEXW
 * would clobber the app's WndProc. Keep up to 4 entries. */
typedef struct _CLASS_ENTRY {
    uint16_t atom;
    uint64_t wndproc;
    WCHAR    name[64];
    uint16_t name_len;
    uint8_t  wc[128];
} CLASS_ENTRY;
static CLASS_ENTRY g_classes[4];
static int g_class_count = 0;
static uint16_t g_next_atom = 0xC001;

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
    if (code == 0x11) {
        /* PostQuitMessage(exit_code): arm the quit flag so the
         * next NtUserGetMessage returns FALSE with WM_QUIT. */
        g_quit_code = (uint32_t)param;
        g_quit_posted = 1;
        return 1;
    }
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

static int class_name_match(const WCHAR *name, uint16_t name_len, const WCHAR *other, uint16_t other_len) {
    if (name_len != other_len) return 0;
    for (int i = 0; i < (int)(name_len / 2); i++) {
        uint16_t a = name[i], b = other[i];
        if (a >= 'a' && a <= 'z') a = (uint16_t)(a - 32);
        if (b >= 'a' && b <= 'z') b = (uint16_t)(b - 32);
        if (a != b) return 0;
    }
    return 1;
}

HWND NtUserCreateWindowEx(
    uint32_t ex_style, UNICODE_STRING *class_name, UNICODE_STRING *version,
    UNICODE_STRING *window_name, uint32_t style,
    int32_t x, int32_t y, int32_t w, int32_t h,
    HWND parent, HANDLE menu, HANDLE inst, void *param, uint32_t flags, void *ctx
) {
    (void)ex_style; (void)version; (void)window_name;
    (void)style; (void)parent; (void)menu; (void)inst; (void)param; (void)flags; (void)ctx;
    if (w > 0 && w <= 1920) g_win_w = (uint32_t)w;
    if (h > 0 && h <= 1010) g_win_h = (uint32_t)h;
    if (x >= 0 && x < 1600) g_win_x = x;
    if (y >= 0 && y < 800) g_win_y = y;
    if (class_name && class_name->Buffer) {
        for (int i = 0; i < g_class_count; i++) {
            if (class_name_match(class_name->Buffer, class_name->Length,
                                 g_classes[i].name, g_classes[i].name_len)) {
                g_window_wndproc = g_classes[i].wndproc;
                break;
            }
        }
    }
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
        msg->wParam = g_quit_code;
        msg->lParam = 0;
        return FALSE;
    }
    if (pop_posted(msg)) {
        /* WM_QUIT posted via NtUserPostThreadMessage: signal quit
         * like the g_quit_posted path (Wine's GetMessage returns
         * FALSE on WM_QUIT). */
        if (msg->message == 0x0012) return FALSE;
        return TRUE;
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
    /* Block indefinitely (u32::MAX) so the message loop parks in
     * the kernel poll instead of spinning on WM_NULL. */
    if (g_surf_alive && raw_syscall6(SSDT_GDI_POLL_INPUT, g_surf.handle, 0xFFFFFFFFu, (uint64_t)&ev, 0, 0, 0) == STATUS_SUCCESS) {
        msg->hwnd = g_main_hwnd;
        msg->pt.x = ev.x;
        msg->pt.y = ev.y;
        msg->time = ev.timestamp_us / 1000;
        msg->lParam = ((int64_t)(ev.y & 0xFFFF) << 16) | (ev.x & 0xFFFF);
        if (ev.kind == 1 /* mouse move */) {
            msg->message = 0x0200; /* WM_MOUSEMOVE */
            msg->wParam = 0;
            return TRUE;
        }
        if (ev.kind == 2 /* mouse down */) {
            msg->message = 0x0201; /* WM_LBUTTONDOWN */
            msg->wParam = 1;
            return TRUE;
        }
        if (ev.kind == 3 /* mouse up */) {
            msg->message = 0x0202; /* WM_LBUTTONUP */
            msg->wParam = 0;
            return TRUE;
        }
        if (ev.kind == 5 /* key down */) {
            msg->message = 0x0100; /* WM_KEYDOWN */
            msg->wParam = ev.code;
            return TRUE;
        }
        if (ev.kind == 9 /* close */) {
            msg->message = 0x0010; /* WM_CLOSE */
            msg->wParam = 0;
            return TRUE;
        }
    }
    msg->hwnd = g_main_hwnd;
    msg->message = 0x0000; /* WM_NULL */
    return TRUE;
}

BOOL NtUserPeekMessage(MSG *msg, HWND hwnd, uint32_t min_f, uint32_t max_f, uint32_t remove) {
    (void)hwnd; (void)min_f; (void)max_f;
    if (!msg) return FALSE;
    if (pop_posted(msg)) {
        if (msg->message == 0x0012) return FALSE;
        return TRUE;
    }
    if (g_need_paint) {
        msg->hwnd = g_main_hwnd;
        msg->message = 0x000F;
        if (remove) g_need_paint = 0;
        return TRUE;
    }
    INPUT_EVENT ev;
    if (g_surf_alive && raw_syscall6(SSDT_GDI_POLL_INPUT, g_surf.handle, 0, (uint64_t)&ev, 0, 0, 0) == STATUS_SUCCESS) {
        msg->hwnd = g_main_hwnd;
        msg->pt.x = ev.x;
        msg->pt.y = ev.y;
        msg->time = ev.timestamp_us / 1000;
        msg->lParam = ((int64_t)(ev.y & 0xFFFF) << 16) | (ev.x & 0xFFFF);
        if (ev.kind == 2) { msg->message = 0x0201; msg->wParam = 1; return TRUE; }
        if (ev.kind == 3) { msg->message = 0x0202; msg->wParam = 0; return TRUE; }
        if (ev.kind == 1) { msg->message = 0x0200; msg->wParam = 0; return TRUE; }
        if (ev.kind == 5) { msg->message = 0x0100; msg->wParam = ev.code; return TRUE; }
        if (ev.kind == 9) { msg->message = 0x0010; msg->wParam = 0; return TRUE; }
    }
    return FALSE;
}

BOOL NtUserPostMessage(HWND hwnd, uint32_t msg, uint64_t wParam, int64_t lParam) {
    if (g_posted_tail == g_posted_head + 16) return FALSE; /* full */
    POSTED_MSG *m = &g_posted[g_posted_tail % 16];
    m->hwnd = hwnd;
    m->message = msg;
    m->wParam = wParam;
    m->lParam = lParam;
    g_posted_tail++;
    return TRUE;
}

void NtUserPostQuitMessage(uint32_t code) {
    g_quit_code = code;
    g_quit_posted = 1;
}

/* Wine's user32 PostQuitMessage posts WM_QUIT via
 * NtUserPostThreadMessage. Queue it like PostMessage. */
BOOL NtUserPostThreadMessage(HANDLE thread, uint32_t msg, uint64_t wParam, int64_t lParam) {
    (void)thread;
    return NtUserPostMessage(g_main_hwnd, msg, wParam, lParam);
}

int64_t NtUserDispatchMessage(MSG *msg) {
    if (!msg) return 0;
    if (!g_window_wndproc) return 0;
    typedef int64_t (*WNDPROC)(HWND, uint32_t, uint64_t, int64_t);
    WNDPROC proc = (WNDPROC)g_window_wndproc;
    return proc(msg->hwnd, msg->message, msg->wParam, msg->lParam);
}

/* Wine user32 dispatches through NtUserMessageCall, not
 * NtUserDispatchMessage. Same WndProc lookup. */
int64_t NtUserMessageCall(HWND hwnd, uint32_t msg, uint64_t wParam, int64_t lParam, uint32_t flags) {
    (void)flags;
    if (!g_window_wndproc) return 0;
    typedef int64_t (*WNDPROC)(HWND, uint32_t, uint64_t, int64_t);
    WNDPROC proc = (WNDPROC)g_window_wndproc;
    return proc(hwnd, msg, wParam, lParam);
}

BOOL NtUserTranslateMessage(MSG *msg) {
    (void)msg;
    return FALSE;
}

typedef struct _PAINTSTRUCT {
    HDC   hdc;
    uint32_t fErase;
    uint32_t fRestore;
    uint32_t fPaintDC;
    uint32_t fGraphicsMode;
    RECT  rcPaint;
    uint32_t eraseCount;
    uint32_t reserved1;
    uint32_t reserved2;
} PAINTSTRUCT;

HDC NtUserBeginPaint(HWND hwnd, PAINTSTRUCT *ps) {
    (void)hwnd;
    if (ps) {
        ps->hdc = (HDC)0xDC01;
        ps->fErase = 1;
        ps->fRestore = 0;
        ps->fPaintDC = 0;
        ps->fGraphicsMode = 1;
        ps->rcPaint.left = 0;
        ps->rcPaint.top = 0;
        ps->rcPaint.right = (int32_t)g_surf.width;
        ps->rcPaint.bottom = (int32_t)g_surf.height;
        ps->eraseCount = 0;
        ps->reserved1 = 0;
        ps->reserved2 = 0;
    }
    return (HDC)0xDC01;
}

BOOL NtUserEndPaint(HWND hwnd, PAINTSTRUCT *ps) {
    (void)hwnd; (void)ps;
    if (g_surf_alive) {
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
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

HDC NtUserGetWindowDC(HWND hwnd) {
    (void)hwnd;
    return g_surf_alive ? (HDC)0xDC01 : 0;
}

NTSTATUS NtUserQueryWindow(HWND hwnd, uint32_t field, void *data) {
    (void)hwnd;
    /* Single-window model: no parent/child/next/prev relations.
     * Return NULL handles for GW_* fields; Wine's DefWindowProcW
     * only inspects these and proceeds normally. */
    if (!data) return STATUS_INVALID_PARAMETER;
    *(uint64_t *)data = 0;
    (void)field;
    return STATUS_SUCCESS;
}

HWND NtUserWindowFromDC(HDC hdc) {
    (void)hdc;
    return g_surf_alive ? g_main_hwnd : 0;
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

BOOL NtGdiRectangle(HDC hdc, int32_t x, int32_t y, int32_t w, int32_t h) {
    (void)hdc;
    if (g_surf_alive) {
        fill_surface_rect(x, y, x + w, y + h, 0xFF3A3A4Cu);
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

BOOL NtGdiBitBlt(HDC dst, int32_t x, int32_t y, int32_t w, int32_t h, HDC src, int32_t sx, int32_t sy, uint32_t rop) {
    (void)src; (void)sx; (void)sy; (void)rop;
    if (g_surf_alive) {
        /* Self-blit only (same DC); otherwise fill black. */
        if (dst == src) {
            fill_surface_rect(x, y, x + w, y + h, 0xFF1E1E24u);
        } else {
            fill_surface_rect(x, y, x + w, y + h, 0xFF000000u);
        }
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

BOOL NtGdiExtTextOutW(HDC hdc, int32_t x, int32_t y, uint32_t flags, RECT *clip, WCHAR *str, uint32_t len, int32_t *adv) {
    (void)hdc; (void)x; (void)y; (void)flags; (void)clip; (void)str; (void)len; (void)adv;
    return FALSE;
}

HBRUSH NtGdiCreateSolidBrush(uint32_t color) {
    (void)color;
    return (HBRUSH)0xB001;
}

HANDLE NtGdiSelectObject(HDC hdc, HANDLE obj) {
    (void)hdc;
    return obj;
}

BOOL NtGdiFillRgn(HDC hdc, HANDLE rgn, HBRUSH brush) {
    (void)hdc; (void)rgn; (void)brush;
    return TRUE;
}

uint16_t NtUserRegisterClassExWOW(
    void *wc, UNICODE_STRING *name, UNICODE_STRING *version,
    void *class_menu, uint32_t fnid, uint32_t flags, uint32_t *wow
) {
    (void)version; (void)class_menu; (void)fnid; (void)flags; (void)wow;
    uint16_t atom = g_next_atom++;
    if (wc && g_class_count < 4) {
        CLASS_ENTRY *e = &g_classes[g_class_count++];
        e->atom = atom;
        e->wndproc = *(uint64_t *)((uint8_t *)wc + 8); /* lpfnWndProc @ offset 8 */
        if (name && name->Buffer && name->Length <= sizeof(e->name)) {
            for (int i = 0; i < (int)(name->Length / 2); i++) e->name[i] = name->Buffer[i];
            e->name_len = name->Length;
        } else {
            e->name_len = 0;
        }
        const uint8_t *src = (const uint8_t *)wc;
        for (int i = 0; i < 128; i++) e->wc[i] = src[i];
    }
    return atom;
}

BOOL NtUserGetClassInfoEx(HANDLE inst, UNICODE_STRING *name, void *wc, void *menu, BOOL ansi) {
    (void)inst; (void)menu; (void)ansi;
    if (!name || !name->Buffer) return FALSE;
    for (int i = 0; i < g_class_count; i++) {
        if (class_name_match(name->Buffer, name->Length, g_classes[i].name, g_classes[i].name_len)) {
            if (wc) {
                uint8_t *dst = (uint8_t *)wc;
                for (int j = 0; j < 128; j++) dst[j] = g_classes[i].wc[j];
            }
            return g_classes[i].atom;
        }
    }
    return FALSE;
}

uint32_t NtUserGetSystemDpiForProcess(HANDLE proc) {
    (void)proc;
    return 96;
}
