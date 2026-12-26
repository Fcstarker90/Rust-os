/* Native Rust-os C:\Windows\System32\win32u.dll
 *
 * Bridges Wine 10.0 user32.dll and gdi32.dll directly onto Rust-os's
 * win32k multi-surface DWM compositor (SSDT 65..72).
 * Zero external dependencies other than native ntdll.dll.
 *
 * Phase W2: multi-HWND parent/child tree, real GDI objects (memory bitmaps,
 * brushes, pens, regions, clipping, DC state, StretchBlt/StretchDIBits,
 * MoveTo/LineTo, built-in bitmap text in ExtTextOutW), caret, menus,
 * CF_UNICODETEXT clipboard, and crisp titlebar + immediate X close teardown.
 */
#include <stdint.h>
#include <stddef.h>

typedef int32_t  NTSTATUS;
typedef uint32_t DWORD;
typedef int32_t  BOOL;
typedef uint16_t WCHAR;
typedef uint64_t HANDLE;
typedef uint64_t HWND;
typedef uint64_t HDC;
typedef uint64_t HBRUSH;
typedef uint64_t HPEN;
typedef uint64_t HFONT;
typedef uint64_t HBITMAP;
typedef uint64_t HRGN;
typedef uint64_t HMENU;
typedef uint64_t HCURSOR;
typedef uint64_t SIZE_T;

#define STATUS_SUCCESS           ((NTSTATUS)0x00000000)
#define STATUS_NOT_IMPLEMENTED   ((NTSTATUS)0xC0000002)
#define STATUS_INVALID_PARAMETER   ((NTSTATUS)0xC000000D)
#define TRUE  1
#define FALSE 0
#define NULL  ((void *)0)

/* Win32 error codes (per winerror.h) used by get/set_window_long* paths. */
#define ERROR_INVALID_WINDOW_HANDLE 1400
#define ERROR_INVALID_INDEX         1410
#define ERROR_MESSAGE_SYNC_ONLY     1150
#define ERROR_INVALID_PARAMETER      87

void RtlSetLastWin32Error(uint32_t err);

/* Window styles */
#define WS_CHILD   0x40000000u
#define WS_VISIBLE 0x10000000u

/* Window messages */
#define WM_NULL        0x0000
#define WM_CREATE      0x0001
#define WM_DESTROY     0x0002
#define WM_MOVE        0x0003
#define WM_SIZE        0x0005
#define WM_SETFOCUS    0x0007
#define WM_KILLFOCUS   0x0008
#define WM_PAINT       0x000F
#define WM_CLOSE       0x0010
#define WM_QUIT        0x0012
#define WM_KEYDOWN     0x0100
#define WM_KEYUP       0x0101
#define WM_CHAR        0x0102
#define WM_COMMAND     0x0111
#define WM_TIMER       0x0113
#define WM_MOUSEMOVE   0x0200
#define WM_LBUTTONDOWN 0x0201
#define WM_LBUTTONUP   0x0202
#define WM_RBUTTONDOWN 0x0204
#define WM_RBUTTONUP   0x0205

/* SSDT indices (ABI_MAP.md - compositor surfaces & input, M3/M4) */
#define SSDT_GDI_CREATE_SURFACE   65
#define SSDT_GDI_DESTROY_SURFACE  66
#define SSDT_GDI_PRESENT_SURFACE  67
#define SSDT_GDI_MOVE_SURFACE     68
#define SSDT_GDI_RESIZE_SURFACE   69
#define SSDT_GDI_POLL_INPUT       70
#define SSDT_GDI_CAPTURE_SCREEN   71
#define SSDT_GDI_INJECT_INPUT     72
#define SSDT_DEBUG_TRACE_STUB     73
/* Commit #3: TrueType text rendering via ntfont (SSDT 111..=113) */
#define SSDT_GDI_EXT_TEXT_OUT_W   111
#define SSDT_GDI_GET_TEXT_METRICS_W 112
#define SSDT_GDI_GET_TEXT_EXTENT_EX_W 113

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

static void w32_log3(const char *tag, uint64_t a, uint64_t b, uint64_t c) {
    char buf[128];
    int p = 0;
    const char *px = "W32:";
    for (int i = 0; px[i] && p < 120; i++) buf[p++] = px[i];
    for (int i = 0; tag[i] && p < 120; i++) buf[p++] = tag[i];
    uint64_t vals[3] = { a, b, c };
    static const char hx[] = "0123456789abcdef";
    for (int v = 0; v < 3; v++) {
        if (p < 110) buf[p++] = ' ';
        if (p < 110) buf[p++] = '0';
        if (p < 110) buf[p++] = 'x';
        int started = 0;
        for (int sh = 60; sh >= 0; sh -= 4) {
            uint8_t d = (uint8_t)((vals[v] >> sh) & 0xFu);
            if (d || started || sh == 0) {
                started = 1;
                if (p < 126) buf[p++] = hx[d];
            }
        }
    }
    raw_syscall6(SSDT_DEBUG_TRACE_STUB, (uint64_t)(uintptr_t)buf, (uint64_t)p, 0, 0, 0, 0);
}

typedef struct _UNICODE_STRING {
    uint16_t Length;
    uint16_t MaximumLength;
    uint32_t _pad;
    WCHAR   *Buffer;
} UNICODE_STRING;

typedef struct _RECT {
    int32_t left, top, right, bottom;
} RECT;

typedef struct _POINT {
    int32_t x, y;
} POINT;

typedef struct _SIZE {
    int32_t cx, cy;
} SIZE;

typedef struct _MSG {
    HWND     hwnd;
    uint32_t message;
    uint64_t wParam;
    int64_t  lParam;
    uint32_t time;
    POINT    pt;
} MSG;

/* Compile-time Win64 ABI checks verified against .ref/phnt/ & .ref/wine-10.0/include/. */
_Static_assert(sizeof(UNICODE_STRING) == 16, "UNICODE_STRING size");
_Static_assert(__builtin_offsetof(UNICODE_STRING, Buffer) == 8, "UNICODE_STRING.Buffer");
_Static_assert(sizeof(RECT) == 16, "RECT size");
_Static_assert(sizeof(POINT) == 8, "POINT size");
_Static_assert(sizeof(SIZE) == 8, "SIZE size");
_Static_assert(sizeof(MSG) == 48, "MSG size");
_Static_assert(__builtin_offsetof(MSG, message) == 8, "MSG.message");
_Static_assert(__builtin_offsetof(MSG, wParam) == 16, "MSG.wParam");
_Static_assert(__builtin_offsetof(MSG, lParam) == 24, "MSG.lParam");
_Static_assert(__builtin_offsetof(MSG, time) == 32, "MSG.time");
_Static_assert(__builtin_offsetof(MSG, pt) == 36, "MSG.pt");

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

typedef struct _PAINTSTRUCT {
    HDC      hdc;
    uint32_t fErase;
    uint32_t fRestore;
    uint32_t fPaintDC;
    uint32_t fGraphicsMode;
    RECT     rcPaint;
    uint32_t eraseCount;
    uint32_t reserved1;
    uint32_t reserved2;
} PAINTSTRUCT;

/* -------------------------------------------------------------------------
 * Minimal 5x7 ASCII glyph table for crisp built-in ExtTextOutW rendering
 * ------------------------------------------------------------------------- */
static uint8_t glyph_row(uint8_t ch, int r) {
    if (ch >= 'a' && ch <= 'z') ch = (uint8_t)(ch - 32);
    if (ch == ' ') return 0;
    static const uint8_t alpha[26][7] __attribute__((aligned(4096))) = {
        {0x0E,0x11,0x11,0x1F,0x11,0x11,0x11}, /* A */
        {0x1E,0x11,0x11,0x1E,0x11,0x11,0x1E}, /* B */
        {0x0E,0x11,0x10,0x10,0x10,0x11,0x0E}, /* C */
        {0x1C,0x12,0x11,0x11,0x11,0x12,0x1C}, /* D */
        {0x1F,0x10,0x10,0x1E,0x10,0x10,0x1F}, /* E */
        {0x1F,0x10,0x10,0x1E,0x10,0x10,0x10}, /* F */
        {0x0E,0x11,0x10,0x17,0x11,0x11,0x0E}, /* G */
        {0x11,0x11,0x11,0x1F,0x11,0x11,0x11}, /* H */
        {0x0E,0x04,0x04,0x04,0x04,0x04,0x0E}, /* I */
        {0x07,0x02,0x02,0x02,0x12,0x12,0x0C}, /* J */
        {0x11,0x12,0x14,0x18,0x14,0x12,0x11}, /* K */
        {0x10,0x10,0x10,0x10,0x10,0x10,0x1F}, /* L */
        {0x11,0x1B,0x15,0x15,0x11,0x11,0x11}, /* M */
        {0x11,0x19,0x15,0x13,0x11,0x11,0x11}, /* N */
        {0x0E,0x11,0x11,0x11,0x11,0x11,0x0E}, /* O */
        {0x1E,0x11,0x11,0x1E,0x10,0x10,0x10}, /* P */
        {0x0E,0x11,0x11,0x11,0x15,0x12,0x0D}, /* Q */
        {0x1E,0x11,0x11,0x1E,0x14,0x12,0x11}, /* R */
        {0x0F,0x10,0x10,0x0E,0x01,0x01,0x1E}, /* S */
        {0x1F,0x04,0x04,0x04,0x04,0x04,0x04}, /* T */
        {0x11,0x11,0x11,0x11,0x11,0x11,0x0E}, /* U */
        {0x11,0x11,0x11,0x11,0x11,0x0A,0x04}, /* V */
        {0x11,0x11,0x11,0x15,0x15,0x1B,0x11}, /* W */
        {0x11,0x11,0x0A,0x04,0x0A,0x11,0x11}, /* X */
        {0x11,0x11,0x0A,0x04,0x04,0x04,0x04}, /* Y */
        {0x1F,0x01,0x02,0x04,0x08,0x10,0x1F}, /* Z */
    };
    static const uint8_t digits[10][7] = {
        {0x0E,0x11,0x13,0x15,0x19,0x11,0x0E}, /* 0 */
        {0x04,0x0C,0x04,0x04,0x04,0x04,0x0E}, /* 1 */
        {0x0E,0x11,0x01,0x06,0x08,0x10,0x1F}, /* 2 */
        {0x1F,0x02,0x04,0x02,0x01,0x11,0x0E}, /* 3 */
        {0x02,0x06,0x0A,0x12,0x1F,0x02,0x02}, /* 4 */
        {0x1F,0x10,0x1E,0x01,0x01,0x11,0x0E}, /* 5 */
        {0x06,0x08,0x10,0x1E,0x11,0x11,0x0E}, /* 6 */
        {0x1F,0x01,0x02,0x04,0x08,0x08,0x08}, /* 7 */
        {0x0E,0x11,0x11,0x0E,0x11,0x11,0x0E}, /* 8 */
        {0x0E,0x11,0x11,0x0F,0x01,0x02,0x0C}, /* 9 */
    };
    if (ch >= 'A' && ch <= 'Z') return alpha[ch - 'A'][r];
    if (ch >= '0' && ch <= '9') return digits[ch - '0'][r];
    if (ch == ':') return (r == 2 || r == 5) ? 0x04 : 0;
    if (ch == '.') return (r == 6) ? 0x04 : 0;
    if (ch == '-') return (r == 3) ? 0x1F : 0;
    if (ch == '_') return (r == 6) ? 0x1F : 0;
    if (ch == '\\') { static const uint8_t s[7]={0x10,0x08,0x08,0x04,0x02,0x02,0x01}; return s[r]; }
    if (ch == '/')  { static const uint8_t s[7]={0x01,0x02,0x02,0x04,0x08,0x08,0x10}; return s[r]; }
    if (ch == '=')  return (r == 2 || r == 4) ? 0x1F : 0;
    if (ch == '+')  return (r == 3) ? 0x1F : ((r >= 1 && r <= 5) ? 0x04 : 0);
    if (ch == 'X' || ch == 'x') return alpha['X' - 'A'][r];
    if (ch == '!')  return (r == 5) ? 0 : ((r == 6) ? 0x04 : 0x04);
    if (ch == ',')  return (r == 5 || r == 6) ? 0x04 : 0;
    if (ch == '(')  return (r == 0 || r == 6) ? 0x02 : 0x04;
    if (ch == ')')  return (r == 0 || r == 6) ? 0x08 : 0x04;
    return (r == 0 || r == 6) ? 0x0E : 0x00;
}

static uint32_t colorref_to_argb(uint32_t cref) {
    uint32_t r = cref & 0xFFu;
    uint32_t g = (cref >> 8) & 0xFFu;
    uint32_t b = (cref >> 16) & 0xFFu;
    return 0xFF000000u | (r << 16) | (g << 8) | b;
}

static uint32_t argb_to_colorref(uint32_t argb) {
    uint32_t r = (argb >> 16) & 0xFFu;
    uint32_t g = (argb >> 8) & 0xFFu;
    uint32_t b = argb & 0xFFu;
    return r | (g << 8) | (b << 16);
}

/* -------------------------------------------------------------------------
 * Multi-HWND window tree (top-level compositor surface + child windows)
 * ------------------------------------------------------------------------- */
#define MAX_HWNDS 64
#define MAX_WIN_PROPS 32
typedef struct _WIN_PROP {
    int      used;
    int      is_atom;
    uint16_t atom;
    WCHAR    name[64];
    uint64_t value;
} WIN_PROP;
/* Window extra memory (cbWndExtra) lives at a flat LE-addressed offset, per
 * Wine win32u get_window_long_size / set_window_long (.ref/wine-10.0/dlls/win32u/window.c). */
#define MAX_WIN_EXTRA 256
static uint16_t mem_read_le16(const uint8_t *p) { return (uint16_t)(p[0] | (p[1] << 8)); }
static uint32_t mem_read_le32(const uint8_t *p) { return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24); }
static uint64_t mem_read_le64(const uint8_t *p) {
    uint64_t v = 0; for (int i = 0; i < 8; i++) v |= (uint64_t)p[i] << (8 * i); return v;
}
static void mem_write_le16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)(v & 0xFF); p[1] = (uint8_t)((v >> 8) & 0xFF); }
static void mem_write_le32(uint8_t *p, uint32_t v) { p[0] = (uint8_t)(v & 0xFF); p[1] = (uint8_t)((v >> 8) & 0xFF); p[2] = (uint8_t)((v >> 16) & 0xFF); p[3] = (uint8_t)((v >> 24) & 0xFF); }
static void mem_write_le64(uint8_t *p, uint64_t v) { for (int i = 0; i < 8; i++) p[i] = (uint8_t)((v >> (8 * i)) & 0xFF); }

typedef struct _WND_ENTRY {
    int      used;
    HWND     hwnd;
    HWND     parent;
    HWND     owner;            /* GWLP_HWNDPARENT for top-level */
    uint32_t style;
    uint32_t ex_style;
    int32_t  x, y, w, h;
    uint64_t wndproc;
    int64_t  user_data;        /* GWLP_USERDATA */
    uint64_t id_or_menu;       /* GWLP_ID */
    int      visible;
    int      enabled;
    uint32_t cb_extra;         /* cbWndExtra (bytes) */
    uint64_t hinstance;        /* GWLP_HINSTANCE */
    int      class_idx;        /* index into g_classes, -1 if none */
    uint8_t  extra[MAX_WIN_EXTRA]; /* byte-addressed window extra memory */
    WCHAR    text[64];
    uint16_t text_len;
    WIN_PROP props[MAX_WIN_PROPS];
} WND_ENTRY;

static WND_ENTRY *find_wnd(HWND hwnd);

static WND_ENTRY g_hwnds[MAX_HWNDS];
static HWND g_next_hwnd = 0x10010;
static HWND g_main_hwnd = 0;
static HWND g_focus_hwnd = 0;
static HWND g_active_hwnd = 0;
static HWND g_capture_hwnd = 0;

static SURFACE_INFO g_surf;
static int g_surf_alive = 0;
static int g_need_paint = 0;
static int g_quit_posted = 0;
static uint32_t g_quit_code = 0;
static int32_t g_win_x = 180, g_win_y = 140;
static uint32_t g_win_w = 480, g_win_h = 320;
static uint64_t g_window_wndproc = 0;
static int32_t g_cursor_x = 0, g_cursor_y = 0;
static HCURSOR g_cursor = 0;
static uint8_t g_key_state[256];

/* Caret state */
static HWND g_caret_hwnd = 0;
static int32_t g_caret_x = 0, g_caret_y = 0, g_caret_w = 2, g_caret_h = 16;
static int g_caret_visible = 0;

/* Shared CF_UNICODETEXT clipboard */
static HWND g_clip_owner = 0;
static int g_clip_open = 0;
static uint32_t g_clip_fmt = 0;
static HANDLE g_clip_data = 0;
static uint32_t g_clip_len = 0;
static uint8_t g_clip_buf[8192];

/* Timers (up to 16) */
typedef struct _TIMER_ENTRY {
    int      used;
    HWND     hwnd;
    uint64_t id;
    uint32_t elapse;
    uint64_t proc;
} TIMER_ENTRY;
static TIMER_ENTRY g_timers[16];

/* Posted-message queue (depth 32, ring buffer) */
typedef struct _POSTED_MSG {
    HWND     hwnd;
    uint32_t message;
    uint64_t wParam;
    int64_t  lParam;
} POSTED_MSG;
static POSTED_MSG g_posted[32];
static int g_posted_head = 0;
static int g_posted_tail = 0;

/* Class registration table (128 classes: comctl32 + app + builtins) */
typedef struct _CLASS_ENTRY {
    uint16_t atom;
    uint64_t wndproc;
    WCHAR    name[64];
    uint16_t name_len;
    uint8_t  wc[128];
} CLASS_ENTRY;
static CLASS_ENTRY g_classes[128];
static int g_class_count = 0;
static uint16_t g_next_atom = 0xC001;
/* Wine user32 builtin procs (NtUserInitializeClientPfnArrays, fnid index
 * per .ref/wine-10.0/include/ntuser.h enum ntuser_client_procs). */
static uint64_t g_builtin_a[17];
static uint64_t g_builtin_w[17];
static int g_builtins_registered = 0;
static uint64_t g_self_base = 0;
#define BUILTIN_WINPROC_ENC(fnid) (((uint64_t)(fnid)) | (0xFFFFull << 16))
#define IS_BUILTIN_PROC(p) (((p) >> 16) == 0xFFFFull)
typedef int64_t (*WINPROC_FN)(HWND, uint32_t, uint64_t, int64_t);

/* win_proc_params layout per .ref/wine-10.0/include/ntuser.h:175-189 (72 bytes x64):
 * func@0 hwnd@8 msg@16 wparam@24 lparam@32 ansi@40 ansi_dst@44 mapping@48
 * dpi_context@52 procA@56 procW@64 */
typedef struct _WIN_PROC_PARAMS {
    uint64_t func;
    HWND     hwnd;
    uint32_t msg;
    uint32_t _pad16;
    uint64_t wparam;
    int64_t  lparam;
    int32_t  ansi;
    int32_t  ansi_dst;
    int32_t  mapping;
    int32_t  dpi_context;
    uint64_t procA;
    uint64_t procW;
} WIN_PROC_PARAMS;
_Static_assert(sizeof(WIN_PROC_PARAMS) == 72, "win_proc_params must be 72 bytes");
_Static_assert(offsetof(WIN_PROC_PARAMS, func) == 0, "func@0");
_Static_assert(offsetof(WIN_PROC_PARAMS, hwnd) == 8, "hwnd@8");
_Static_assert(offsetof(WIN_PROC_PARAMS, msg) == 16, "msg@16");
_Static_assert(offsetof(WIN_PROC_PARAMS, wparam) == 24, "wparam@24");
_Static_assert(offsetof(WIN_PROC_PARAMS, lparam) == 32, "lparam@32");
_Static_assert(offsetof(WIN_PROC_PARAMS, ansi) == 40, "ansi@40");
_Static_assert(offsetof(WIN_PROC_PARAMS, ansi_dst) == 44, "ansi_dst@44");
_Static_assert(offsetof(WIN_PROC_PARAMS, mapping) == 48, "mapping@48");
_Static_assert(offsetof(WIN_PROC_PARAMS, dpi_context) == 52, "dpi_context@52");
_Static_assert(offsetof(WIN_PROC_PARAMS, procA) == 56, "procA@56");
_Static_assert(offsetof(WIN_PROC_PARAMS, procW) == 64, "procW@64");

/* Resolve a (possibly builtin-encoded) proc pointer to a real callable address,
 * mirroring Wine get_winproc_params / fixup_ansi_dst (class.c:204-238). */
static int64_t builtin_window_proc(HWND hwnd, uint32_t msg, uint64_t wParam, int64_t lParam) {
    /* Our own builtin window proc for Wine builtin classes (Button, Edit, ListBox,
     * SysTreeView32, SysListView32, Static, ComboBox, etc.). Our WND_ENTRY structures
     * are not binary-compatible with Wine's internal WND struct, so we cannot call
     * Wine's real builtin procs from user32.dll — they would dereference NULL/invalid
     * offsets and crash (cr2=0x70). We handle the messages Win32 apps actually need
     * and let DefWindowProc-style defaults take care of the rest. */
    (void)hwnd; (void)wParam; (void)lParam;
    switch (msg) {
    case 0x0001: /* WM_CREATE */   return 0;
    case 0x0002: /* WM_DESTROY */  return 0;
    case 0x0081: /* WM_NCCREATE */ return 1;
    case 0x0082: /* WM_NCDESTROY */return 0;
    case 0x000F: /* WM_PAINT */    return 0;
    case 0x0005: /* WM_SIZE */     return 0;
    case 0x0010: /* WM_CLOSE */    return 0;
    case 0x0012: /* WM_QUIT */     return 0;
    default:                         return 0;
    }
}

static uint64_t resolve_winproc(uint64_t proc, int ansi) {
    if (!proc) return (uint64_t)(uintptr_t)builtin_window_proc;
    if (IS_BUILTIN_PROC(proc)) {
        uint32_t fnid = (uint32_t)(proc & 0xFFFF);
        if (fnid >= 17) return (uint64_t)(uintptr_t)builtin_window_proc;
        /* Return OUR builtin window proc, not Wine user32.dll's address.
         * Our WND_ENTRY is not binary-compatible with Wine's WND struct, so
         * calling Wine's real builtin proc would crash (NULL deref at cr2=0x70).
         * user32.dll registers these fnids via NtUserInitializeClientPfnArrays,
         * but pfnW may point to app memory (Notepad's code) — never trust it. */
        return (uint64_t)(uintptr_t)builtin_window_proc;
    }
    return proc;
}

static int fill_win_proc_params(WIN_PROC_PARAMS *p, HWND hwnd, uint32_t msg,
                                uint64_t wparam, int64_t lparam, int ansi,
                                int mapping) {
    WND_ENTRY *w = find_wnd(hwnd);
    if (!w) return 0;
    if (!p->func) {
        p->func = w->wndproc ? w->wndproc : g_window_wndproc;
    }
    p->hwnd = hwnd;
    p->msg = msg;
    p->wparam = wparam;
    p->lparam = lparam;
    p->ansi = ansi ? 1 : 0;
    p->ansi_dst = !(w->wndproc && 0); /* placeholder, fixed by caller below */
    p->mapping = mapping;
    p->dpi_context = 0;
    uint64_t func = p->func;
    p->procA = resolve_winproc(func, 1);
    p->procW = resolve_winproc(func, 0);
    /* fixup_ansi_dst: pick ansi_dst based on which side exists. */
    if (ansi) {
        p->ansi_dst = p->procA ? 1 : (p->procW ? 0 : 0);
    } else {
        p->ansi_dst = p->procW ? 0 : (p->procA ? 1 : 0);
    }
    if (!p->procA) p->procA = func;
    if (!p->procW) p->procW = func;
    return (p->procA || p->procW) ? 1 : 0;
}

static int g_wndproc_depth = 0;
static int64_t call_wndproc(uint64_t proc, HWND hwnd, uint32_t msg, uint64_t w, int64_t l, int ansi) {
    if (!proc || g_wndproc_depth >= 16) return 0;
    uint64_t target = resolve_winproc(proc, ansi);
    if (!target) return 0;
    g_wndproc_depth++;
    int64_t r = ((WINPROC_FN)target)(hwnd, msg, w, l);
    g_wndproc_depth--;
    return r;
}
static void store_class_entry(uint16_t atom, const WCHAR *name, uint16_t name_len_bytes,
                              uint64_t wndproc, const uint8_t *wc) {
    if (g_class_count >= 128) return;
    CLASS_ENTRY *e = &g_classes[g_class_count++];
    e->atom = atom;
    e->wndproc = wndproc;
    e->name_len = name_len_bytes;
    for (int i = 0; i < 64; i++) e->name[i] = 0;
    if (name) {
        int n = name_len_bytes / 2;
        if (n > 63) n = 63;
        for (int i = 0; i < n; i++) e->name[i] = name[i];
    }
    for (int i = 0; i < 128; i++) e->wc[i] = wc ? wc[i] : 0;
}
/* Register Wine builtin classes (win32u/class.c builtin_classes[]) with
 * BUILTIN_WINPROC-encoded procs so NtUserCallWindowProc dispatch via the
 * client pfn arrays reaches Wine user32's real control procs. */
static void ensure_builtin_classes(void) {
    if (g_builtins_registered) return;
    g_builtins_registered = 1;
    struct { const char *name; uint16_t atom; uint32_t fnid; uint32_t style; uint32_t extra; } tbl[] = {
        { "ScrollBar", 0, 0, 0x8003, 32 },
        { "", 32768, 2, 0x4103, 8 },        /* PopupMenu */
        { "", 32769, 3, 0x0002, 0 },        /* Desktop */
        { "", 32772, 5, 0, 0 },             /* IconTitle */
        { "Button", 0, 7, 0x800B, 24 },
        { "ComboBox", 0, 8, 0x8023, 8 },
        { "ComboLBox", 0, 9, 0x0082, 8 },
        { "", 32770, 10, 0x0083, 30 },      /* Dialog */
        { "Edit", 0, 11, 0x0000, 8 },
        { "ListBox", 0, 12, 0x8002, 8 },
        { "MDIClient", 0, 13, 0x1246, 16 },
        { "Static", 0, 14, 0x8021, 16 },
        { "IME", 0, 15, 0, 16 },
    };
    for (unsigned t = 0; t < sizeof(tbl) / sizeof(tbl[0]); t++) {
        uint8_t wc[128];
        for (int i = 0; i < 128; i++) wc[i] = 0;
        *(uint32_t *)(wc + 0) = 80;
        *(uint32_t *)(wc + 4) = tbl[t].style;
        *(uint64_t *)(wc + 8) = BUILTIN_WINPROC_ENC(tbl[t].fnid);
        *(uint32_t *)(wc + 20) = tbl[t].extra;
        *(uint64_t *)(wc + 24) = g_self_base;
        *(uint64_t *)(wc + 40) = 32512; /* IDC_ARROW */
        WCHAR wname[64];
        int wn = 0;
        for (const char *p = tbl[t].name; *p && wn < 63; p++) wname[wn++] = (WCHAR)(unsigned char)*p;
        uint16_t atom = tbl[t].atom ? tbl[t].atom : g_next_atom++;
        store_class_entry(atom, tbl[t].name[0] ? wname : NULL,
                          tbl[t].name[0] ? (uint16_t)(wn * 2) : 0,
                          BUILTIN_WINPROC_ENC(tbl[t].fnid), wc);
    }
}
static int class_name_is_atom(UNICODE_STRING *name) {
    return name && name->Length == 0 && name->Buffer && (uint64_t)(uintptr_t)name->Buffer < 0x10000
        && (uint64_t)(uintptr_t)name->Buffer != 0;
}

/* -------------------------------------------------------------------------
 * GDI object & DC tables (brushes, pens, regions, bitmaps, DC state)
 * ------------------------------------------------------------------------- */
#define GDI_TYPE_NONE   0
#define GDI_TYPE_BRUSH  1
#define GDI_TYPE_PEN    2
#define GDI_TYPE_RGN    3
#define GDI_TYPE_BITMAP 4
#define GDI_TYPE_FONT   5

#define MAX_GDI_OBJS 128
typedef struct _GDI_OBJ {
    int      used;
    uint32_t type;
    uint32_t color;    /* ARGB for brush/pen */
    uint32_t pen_w;
    int32_t  x0, y0, x1, y1; /* rect for region */
    int32_t  bm_w, bm_h;
    uint32_t *bm_bits; /* optional external DIB pointer */
    int      bm_slot;  /* index into static bitmap pool, or -1 */
} GDI_OBJ;
static GDI_OBJ g_objs[MAX_GDI_OBJS];

/* Small static offscreen bitmap pool (4 x 256x256 ARGB = 1 MiB) */
#define MAX_BM_POOL 4
#define BM_POOL_PIX (256 * 256)
static uint32_t g_bm_pool[MAX_BM_POOL][BM_POOL_PIX];
static int g_bm_pool_used[MAX_BM_POOL];

#define MAX_DCS 16
typedef struct _DC_STATE {
    int      used;
    int      is_mem;
    HANDLE   brush;
    HANDLE   pen;
    HANDLE   bitmap;
    HANDLE   font;
    RECT     clip;
    int      has_clip;
    int32_t  pos_x, pos_y;
    int32_t  org_x, org_y;
    int32_t  win_w, win_h;
    uint32_t bk_color;   /* ARGB */
    uint32_t text_color; /* ARGB */
    int32_t  bk_mode;    /* 1=TRANSPARENT, 2=OPAQUE */
} DC_STATE;
static __attribute__((aligned(4096))) DC_STATE g_dcs[MAX_DCS];
static HANDLE g_sys_brushes[32];
static HANDLE g_sys_pens[32];

static uint32_t sys_color_ref(int32_t idx) {
    switch (idx) {
    case 0:  return 0x00C8C8C8u; /* COLOR_SCROLLBAR */
    case 1:  return 0x00241E1Eu; /* COLOR_DESKTOP */
    case 2:  return 0x00D1B499u; /* COLOR_ACTIVECAPTION */
    case 3:  return 0x00DBCEBFu; /* COLOR_INACTIVECAPTION */
    case 4:  return 0x00F0F0F0u; /* COLOR_MENU */
    case 5:  return 0x00FFFFFFu; /* COLOR_WINDOW (white) */
    case 6:  return 0x00646464u; /* COLOR_WINDOWFRAME */
    case 7:  return 0x00000000u; /* COLOR_MENUTEXT */
    case 8:  return 0x00000000u; /* COLOR_WINDOWTEXT (black) */
    case 9:  return 0x00000000u; /* COLOR_CAPTIONTEXT */
    case 10: return 0x00B4B4B4u; /* COLOR_ACTIVEBORDER */
    case 11: return 0x00DCDCDCu; /* COLOR_INACTIVEBORDER */
    case 12: return 0x00ABABABu; /* COLOR_APPWORKSPACE */
    case 13: return 0x00D77800u; /* COLOR_HIGHLIGHT (RGB 0,120,215) */
    case 14: return 0x00FFFFFFu; /* COLOR_HIGHLIGHTTEXT */
    case 15: return 0x00F0F0F0u; /* COLOR_BTNFACE */
    case 16: return 0x00A0A0A0u; /* COLOR_BTNSHADOW */
    case 17: return 0x006D6D6Du; /* COLOR_GRAYTEXT */
    case 18: return 0x00000000u; /* COLOR_BTNTEXT */
    case 20: return 0x00FFFFFFu; /* COLOR_BTNHIGHLIGHT */
    case 21: return 0x00696969u; /* COLOR_3DDKSHADOW */
    case 22: return 0x00E3E3E3u; /* COLOR_3DLIGHT */
    case 23: return 0x00000000u; /* COLOR_INFOTEXT */
    case 24: return 0x00E1FFFFu; /* COLOR_INFOBK */
    case 26: return 0x00CC6600u; /* COLOR_HOTLIGHT */
    case 29: return 0x00D77800u; /* COLOR_MENUHILIGHT */
    case 30: return 0x00F0F0F0u; /* COLOR_MENUBAR */
    default: return 0x00F0F0F0u;
    }
}

static WND_ENTRY *find_wnd(HWND h);
static DC_STATE *find_dc(HDC hdc);
static void bind_dc_to_hwnd(HDC hdc, HWND hwnd) {
    DC_STATE *dc = find_dc(hdc);
    dc->has_clip = 0;
    dc->org_x = 0;
    dc->org_y = 32; /* titlebar height */
    dc->win_w = (int32_t)g_surf.width;
    dc->win_h = (int32_t)g_surf.height - 32;
    if (dc->win_h < 0) dc->win_h = 0;
    WND_ENTRY *w = find_wnd(hwnd);
    if (!w) return;
    if (hwnd == g_main_hwnd) {
        dc->org_x = 0;
        dc->org_y = 32;
        dc->win_w = w->w > 0 ? w->w : (int32_t)g_surf.width;
        dc->win_h = w->h > 0 ? w->h : (int32_t)g_surf.height - 32;
        return;
    }
    int32_t ox = 0, oy = 0;
    WND_ENTRY *cur = w;
    for (int depth = 0; depth < 8 && cur && cur->hwnd != g_main_hwnd; depth++) {
        ox += cur->x;
        oy += cur->y;
        if (!cur->parent) break;
        cur = find_wnd(cur->parent);
    }
    dc->org_x = ox;
    dc->org_y = oy + 32;
    dc->win_w = w->w > 0 ? w->w : (int32_t)g_surf.width;
    dc->win_h = w->h > 0 ? w->h : (int32_t)g_surf.height - 32;
}

static WND_ENTRY *find_wnd(HWND h) {
    for (int i = 0; i < MAX_HWNDS; i++) {
        if (g_hwnds[i].used && g_hwnds[i].hwnd == h) return &g_hwnds[i];
    }
    return NULL;
}

static GDI_OBJ *find_obj(HANDLE h) {
    if (h < 0xB000 || h >= 0xB000 + MAX_GDI_OBJS) return NULL;
    GDI_OBJ *o = &g_objs[h - 0xB000];
    return o->used ? o : NULL;
}

/* Wine GDI_HANDLE_ENTRY layout (include/ntgdi.h:35-61), 32 bytes:
 * offset 0: UINT64 Object
 * offset 8: ULONG Owner (union with USHORT ProcessId + bitfields)
 * offset 12: USHORT Unique (union with UCHAR ExtType:7 + StockFlag:1 + UCHAR Generation)
 * offset 14: UCHAR Type
 * offset 15: UCHAR Flags
 * offset 16-23: padding
 * offset 24: UINT64 UserPointer
 *
 * Wine's handle_entry() checks Handles[LOWORD(handle)].Type != 0 and
 * compares HIWORD(handle) with Handles[...].Unique. get_any_obj_ptr()
 * reads entry->ExtType << 16 to get the NTGDI_OBJ_* type.
 */
typedef struct _GDI_HANDLE_ENTRY_MIN {
    uint64_t Object;           // offset 0, size 8
    uint32_t OwnerValue;       // offset 8, size 4 (Owner union Value)
    uint16_t ExtUnique;        // offset 12, size 2 (ExtType:7 bits, StockFlag:1 bit, Generation:8 bits)
    uint8_t  Type;             // offset 14, size 1
    uint8_t  Flags;            // offset 15, size 1
    uint8_t  pad[6];           // offset 16-21, padding
    uint64_t UserPointer;      // offset 24, size 8
} GDI_HANDLE_ENTRY_MIN;
_Static_assert(sizeof(GDI_HANDLE_ENTRY_MIN) == 32, "GDI_HANDLE_ENTRY size");

static GDI_HANDLE_ENTRY_MIN g_gdi_table[0x10000];

/* Return the ExtType value (type >> 16) for Wine's GDI handle entry. */
static inline uint8_t gdi_type_to_nt(uint32_t t) {
    if (t == GDI_TYPE_BRUSH)  return 0x10;  /* NTGDI_OBJ_BRUSH >> 16 */
    if (t == GDI_TYPE_PEN)    return 0x30;  /* NTGDI_OBJ_PEN >> 16 */
    if (t == GDI_TYPE_FONT)   return 0x0A;  /* NTGDI_OBJ_FONT >> 16 */
    if (t == GDI_TYPE_BITMAP) return 0x09;  /* NTGDI_OBJ_BITMAP >> 16 */
    return 0x04;  /* NTGDI_OBJ_REGION >> 16 */
}

static inline void register_gdi_table_entry(uint64_t h, uint32_t nt_type, void *obj_ptr) {
    uint16_t idx = (uint16_t)(h & 0xFFFFu);
    g_gdi_table[idx].Object = (uint64_t)(uintptr_t)obj_ptr;
    g_gdi_table[idx].OwnerValue = 1;
    /* nt_type is an NTGDI_OBJ_* value (e.g. 0x050000 for SURF).
     * ExtType = bits 16-22 of nt_type, Unique low byte = 1. */
    g_gdi_table[idx].ExtUnique = (uint16_t)(((nt_type >> 16) & 0x7Fu) | 0x0100u);
    g_gdi_table[idx].Type = (uint8_t)(nt_type >> 16);  /* non-zero so handle_entry considers entry valid */
    g_gdi_table[idx].Flags = 0;
    g_gdi_table[idx].UserPointer = 0;
}

static HANDLE alloc_obj(uint32_t type) {
    for (int i = 1; i < MAX_GDI_OBJS; i++) {
        if (!g_objs[i].used) {
            g_objs[i].used = 1;
            g_objs[i].type = type;
            g_objs[i].color = 0xFF000000u;
            g_objs[i].pen_w = 1;
            g_objs[i].x0 = g_objs[i].y0 = g_objs[i].x1 = g_objs[i].y1 = 0;
            g_objs[i].bm_w = g_objs[i].bm_h = 0;
            g_objs[i].bm_bits = NULL;
            g_objs[i].bm_slot = -1;
            HANDLE h = (HANDLE)(0xB000u + (uint64_t)i);
            register_gdi_table_entry(h, gdi_type_to_nt(type), &g_objs[i]);
            return h;
        }
    }
    return 0;
}

static DC_STATE *find_dc(HDC hdc) {
    if (hdc < 0xDC01 || hdc >= 0xDC01 + MAX_DCS) return &g_dcs[0];
    return &g_dcs[hdc - 0xDC01];
}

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

static void draw_pixel_clipped(HDC hdc, int32_t x, int32_t y, uint32_t argb) {
    if (!g_surf_alive || !g_surf.user_va) return;
    DC_STATE *dc = find_dc(hdc);
    if (dc->has_clip) {
        if (x < dc->clip.left || x >= dc->clip.right || y < dc->clip.top || y >= dc->clip.bottom) return;
    }
    if (dc->is_mem && dc->bitmap) {
        GDI_OBJ *bm = find_obj(dc->bitmap);
        if (bm && bm->type == GDI_TYPE_BITMAP && bm->bm_bits) {
            if (x >= 0 && x < bm->bm_w && y >= 0 && y < bm->bm_h) {
                bm->bm_bits[y * bm->bm_w + x] = argb;
            }
            return;
        }
    }
    int32_t sx = x + dc->org_x;
    int32_t sy = y + dc->org_y;
    if (sx < 0 || sy < 0 || sx >= (int32_t)g_surf.width || sy >= (int32_t)g_surf.height) return;
    uint32_t *row = (uint32_t *)((uint8_t *)g_surf.user_va + (uint64_t)sy * g_surf.stride);
    row[sx] = argb;
}

static void draw_titlebar_chrome(void) {
    if (!g_surf_alive || !g_surf.user_va) return;
    int32_t w = (int32_t)g_surf.width;
    fill_surface_rect(0, 0, w, 32, 0xFF2B2B36u);
    /* Crisp close button [X] at top-right */
    int32_t bx0 = w - 36, bx1 = w - 4, by0 = 4, by1 = 28;
    fill_surface_rect(bx0, by0, bx1, by1, 0xFFC42B1Cu);
    for (int i = 0; i < 10; i++) {
        int32_t y = by0 + 7 + i;
        if (y >= 0 && y < (int32_t)g_surf.height) {
            uint32_t *row = (uint32_t *)((uint8_t *)g_surf.user_va + (uint64_t)y * g_surf.stride);
            int32_t x1 = bx0 + 11 + i, x2 = bx0 + 20 - i;
            if (x1 >= 0 && x1 < w) row[x1] = 0xFFFFFFFFu;
            if (x2 >= 0 && x2 < w) row[x2] = 0xFFFFFFFFu;
        }
    }
}

static BOOL pop_posted(MSG *msg) {
    if (g_posted_head == g_posted_tail) return FALSE;
    POSTED_MSG *m = &g_posted[g_posted_head % 32];
    msg->hwnd = m->hwnd;
    msg->message = m->message;
    msg->wParam = m->wParam;
    msg->lParam = m->lParam;
    msg->time = 0;
    msg->pt.x = g_cursor_x;
    msg->pt.y = g_cursor_y;
    g_posted_head++;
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

BOOL DllMain(void *inst, DWORD reason, void *reserved) {
    (void)reason; (void)reserved;
    g_self_base = (uint64_t)(uintptr_t)inst;
    if (reason == 1 /* DLL_PROCESS_ATTACH */) {
        g_dcs[0].used = 1;
        g_dcs[0].is_mem = 0;
        g_dcs[0].bk_color = 0xFFFFFFFFu;
        g_dcs[0].text_color = 0xFF000000u;
        g_dcs[0].bk_mode = 2;
        g_dcs[0].org_x = 0;
        g_dcs[0].org_y = 32;
        g_objs[1].used = 1;
        g_objs[1].type = GDI_TYPE_BRUSH;
        g_objs[1].color = 0xFFFFFFFFu;
        /* Wire PEB->GdiSharedHandleTable (PEB+0xF8) per Wine ntgdi.h. */
        uint64_t peb = 0;
        __asm__ volatile("mov %%gs:0x60, %0" : "=r"(peb));
        if (peb) {
            *(uint64_t *)(uintptr_t)(peb + 0xF8) = (uint64_t)(uintptr_t)g_gdi_table;
        }
        /* Register handles at Wine's GDI handle index (LOWORD(handle)).
         * handle_entry(0xDC01) looks up g_gdi_table[0xDC01], so register
         * 0xDC01 there as NTGDI_OBJ_SURF so gdi32's GDI_GetObjPtr type-check
         * passes when NtGdiGetDCObject returns this handle. Without this,
         * GDI_GetObjPtr returns NULL and gdi32 dereferences it at offset 0x70
         * (cr2=0x70). */
        register_gdi_table_entry(0xDC01u, 0x00050000u /* NTGDI_OBJ_SURF */, &g_dcs[0]);
        register_gdi_table_entry(0xB001u, 0x00100000u /* NTGDI_OBJ_BRUSH */, &g_objs[1]);
    }
    return TRUE;
}

/* -------------------------------------------------------------------------
 * Core NtUser* exports
 * ------------------------------------------------------------------------- */
uint32_t NtUserGetSystemMetrics(int32_t idx);
uint64_t NtUserCallOneParam(uint64_t param, uint32_t code) {
    /* Codes per .ref/wine-10.0/include/ntuser.h (NtUserCallOneParam enum). */
    switch (code) {
    case 2: return 0x4D01; /* CreateMenu: opaque menu handle */
    case 6: /* GetClipCursor: RECT* = full 1920x1080 screen */
        if (param) { int32_t *r = (int32_t *)(uintptr_t)param; r[0] = 0; r[1] = 0; r[2] = 1920; r[3] = 1080; }
        return 1;
    case 7: /* GetCursorPos: POINT* = last known cursor */
        if (param) { int32_t *p = (int32_t *)(uintptr_t)param; p[0] = g_cursor_x; p[1] = g_cursor_y; }
        return 1;
    case 11: /* NtUserCallOneParam_GetSysColor */
        return sys_color_ref((int32_t)param);
    case 12: { /* NtUserCallOneParam_GetSysColorBrush */
        int32_t idx = (int32_t)param;
        if (idx < 0 || idx >= 32) return 0;
        if (!g_sys_brushes[idx]) {
            HANDLE h = alloc_obj(GDI_TYPE_BRUSH);
            GDI_OBJ *o = find_obj(h);
            if (o) o->color = colorref_to_argb(sys_color_ref(idx));
            g_sys_brushes[idx] = h;
        }
        return (uint64_t)g_sys_brushes[idx];
    }
    case 13: { /* NtUserCallOneParam_GetSysColorPen */
        int32_t idx = (int32_t)param;
        if (idx < 0 || idx >= 32) return 0;
        if (!g_sys_pens[idx]) {
            HANDLE h = alloc_obj(GDI_TYPE_PEN);
            GDI_OBJ *o = find_obj(h);
            if (o) { o->color = colorref_to_argb(sys_color_ref(idx)); o->pen_w = 1; }
            g_sys_pens[idx] = h;
        }
        return (uint64_t)g_sys_pens[idx];
    }
    case 14: return NtUserGetSystemMetrics((int32_t)param);
    case 16: return 1; /* MessageBeep: no audio device */
    case 17: /* PostQuitMessage */
        g_quit_code = (uint32_t)param;
        g_quit_posted = 1;
        return 1;
    case 19: return 1; /* ReplyMessage */
    default: return 0;
    }
}

/* NtUserCallHwnd codes per ntuser.h enum (ActivateOtherWindow=0 ...). */
uint64_t NtUserCallHwnd(HWND hwnd, uint32_t code) {
    WND_ENTRY *w = find_wnd(hwnd);
    switch (code) {
    case 2: return 1; /* DrawMenuBar */
    case 3: return w && w->class_idx >= 0 ? 1 : 0; /* GetDialogInfo */
    case 4: return 96; /* GetDpiForWindow */
    case 5: return (uint64_t)(uintptr_t)hwnd; /* GetLastActivePopup */
    case 6: return w && w->class_idx >= 0 ? (uint64_t)w->class_idx : 0; /* GetMDIClientInfo (extra@8) */
    case 7: return w ? (uint64_t)(uintptr_t)w->parent : 0; /* GetParent */
    case 8: return 0; /* GetWindowContextHelpId */
    case 9: return 1; /* GetWindowDpiAwarenessContext */
    case 10: return 0; /* GetWindowInputContext */
    case 11: return 0; /* GetWindowSysSubMenu */
    case 12: return w ? w->text_len : 0; /* GetWindowTextLengthW */
    case 13: return w ? 1 : 0; /* IsWindow */
    case 14: return (w && w->enabled) ? 1 : 0;
    case 15: return w ? 1 : 0; /* IsWindowUnicode */
    case 16: return (w && w->visible) ? 1 : 0;
    case 17: if (w) { g_focus_hwnd = hwnd; g_active_hwnd = hwnd; } return w ? 1 : 0;
    case 20: return (uint64_t)(uintptr_t)hwnd; /* GetFullWindowHandle */
    case 21: return w ? (uint64_t)(uintptr_t)hwnd : 0; /* IsCurrentProcessWindow: returns full HWND! */
    case 22: return w ? (uint64_t)(uintptr_t)hwnd : 0; /* IsCurrentThreadWindow: returns full HWND! */
    default: w32_log3("CHW?", hwnd, code, 0); return 0;
    }
}

/* ---- get_window_long_val / set_window_long_val (Wine win32u/window.c:987-1456) ----
 * Negative offsets: -16 GWL_STYLE, -20 GWL_EXSTYLE, -21 GWLP_USERDATA,
 * -12 GWLP_ID, -6 GWLP_HINSTANCE, -4 GWLP_WNDPROC, -8 GWLP_HWNDPARENT.
 * offset >= 0: byte-addressed window extra memory (cb_extra), LE reads/writes.
 * Returns 1 on success (value in *out for get), 0 on failure with last error set. */
static int get_window_long_val(WND_ENTRY *w, int32_t offset, int size, int ansi,
                               uint64_t *out) {
    if (!w) { RtlSetLastWin32Error(ERROR_INVALID_WINDOW_HANDLE); return 0; }
    if (offset >= 0) {
        /* Window extra memory, byte-addressed LE. */
        if ((uint32_t)offset > w->cb_extra - (uint32_t)size || w->cb_extra < (uint32_t)size) {
            RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0;
        }
        const uint8_t *p = w->extra + (uint32_t)offset;
        if (size == 2) *out = mem_read_le16(p);
        else if (size == 4) *out = mem_read_le32(p);
        else *out = mem_read_le64(p);
        return 1;
    }
    switch (offset) {
    case -21: /* GWLP_USERDATA */ *out = (uint64_t)w->user_data; return 1;
    case -16: /* GWL_STYLE */         *out = w->style; return 1;
    case -20: /* GWL_EXSTYLE */       *out = w->ex_style; return 1;
    case -12: /* GWLP_ID */           *out = w->id_or_menu; return 1;
    case -6:  /* GWLP_HINSTANCE */    *out = w->hinstance; return 1;
    case -4:  /* GWLP_WNDPROC */      *out = w->wndproc; return 1;
    case -8:  /* GWLP_HWNDPARENT */   *out = w->owner ? w->owner : w->parent; return 1;
    default: RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0;
    }
}

static int set_window_long_val(WND_ENTRY *w, int32_t offset, int size, int ansi,
                               uint64_t val, uint64_t *old_out) {
    if (!w) { RtlSetLastWin32Error(ERROR_INVALID_WINDOW_HANDLE); return 0; }
    uint64_t old = 0;
    if (offset >= 0) {
        if ((uint32_t)offset > w->cb_extra - (uint32_t)size || w->cb_extra < (uint32_t)size) {
            RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0;
        }
        uint8_t *p = w->extra + (uint32_t)offset;
        if (size == 2) { old = mem_read_le16(p); mem_write_le16(p, (uint16_t)val); }
        else if (size == 4) { old = mem_read_le32(p); mem_write_le32(p, (uint32_t)val); }
        else { old = mem_read_le64(p); mem_write_le64(p, val); }
        if (old_out) *old_out = old;
        return 1;
    }
    switch (offset) {
    case -21: old = (uint64_t)w->user_data; w->user_data = (int64_t)val; break;
    case -16: old = w->style; w->style = (uint32_t)val; break;
    case -20: old = w->ex_style; w->ex_style = (uint32_t)val; break;
    case -12: old = w->id_or_menu; w->id_or_menu = val; break;
    case -6:  old = w->hinstance; w->hinstance = val; break;
    case -4:  old = (uint64_t)w->wndproc; w->wndproc = val; break;
    case -8: old = w->owner ? w->owner : w->parent; w->owner = val; break;
    default: RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0;
    }
    if (old_out) *old_out = old;
    return 1;
}

/* NtUserCallHwndParam codes per ntuser.h enum (ClientToScreen=0 ...,
 * NtUserSetWindowStyle=32). */
uint64_t NtUserCallHwndParam(HWND hwnd, uint64_t param, uint32_t code) {
    WND_ENTRY *w = find_wnd(hwnd);
    switch (code) {
    case 0: return 1; /* ClientToScreen: identity (screen == client coords) */
    case 1: { /* EnableWindow: returns previous state */
        if (!w) return 0;
        uint64_t prev = w->enabled ? 1 : 0;
        w->enabled = param ? 1 : 0;
        return prev;
    }
    case 2: /* GetChildRect: window rect relative to parent */
        if (w && param) { int32_t *r = (int32_t *)(uintptr_t)param; r[0] = w->x; r[1] = w->y; r[2] = w->x + w->w; r[3] = w->y + w->h; return 1; }
        return 0;
    case 3: case 4: case 5: case 6: { /* GetClassLong(W)(Ptr) from matched class wc */
        if (!w || w->class_idx < 0) { RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0; }
        const uint8_t *wc = g_classes[w->class_idx].wc;
        uint32_t off = 0;
        switch (code) {
        case 3: off = 4; break;   /* GetClassLongA: style @wc+4 */
        case 4: off = 4; break;   /* GetClassLongW: style @wc+4 */
        case 5: off = 8; break;   /* GetClassLongPtrA: wndproc @wc+8 */
        case 6: off = 8; break;   /* GetClassLongPtrW: wndproc @wc+8 */
        }
        uint64_t v = 0;
        if (code == 3 || code == 4) v = mem_read_le32(wc + off);
        else v = mem_read_le64(wc + off);
        return v;
    }
    case 7: { /* GetClassWord: size 2, ansi TRUE; negative except GWLP_USERDATA invalid */
        if (!w || w->class_idx < 0) { RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0; }
        int32_t off = (int32_t)param;
        if (off >= 0) {
            const uint8_t *wc = g_classes[w->class_idx].wc;
            if ((uint32_t)off > 128u - 2u) { RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0; }
            return mem_read_le16(wc + (uint32_t)off);
        }
        if (off == -21) return (uint64_t)(uint16_t)w->user_data; /* GWLP_USERDATA */
        RtlSetLastWin32Error(ERROR_INVALID_INDEX); return 0;
    }
    case 8: return 1; /* GetScrollInfo: placeholder */
    case 9: return 1; /* GetWindowInfo: placeholder */
    case 10: case 11: case 12: case 13: { /* GetWindowLong(W)(Ptr) */
        if (!w) return 0;
        uint64_t v = 0;
        int size = (code == 12 || code == 13) ? 8 : 4;
        int ansi = (code == 10 || code == 12) ? 1 : 0;
        if (!get_window_long_val(w, (int32_t)param, size, ansi, &v)) return 0;
        return v;
    }
    case 14: { /* NtUserCallHwndParam_GetWindowRects: { RECT *rect; BOOL client; UINT dpi; } */
        if (!w || !param) return 0;
        uint64_t rect_ptr = *(uint64_t *)(uintptr_t)param;
        int32_t is_client = *(int32_t *)(uintptr_t)(param + 8);
        if (!rect_ptr) return 0;
        int32_t *r = (int32_t *)(uintptr_t)rect_ptr;
        if (is_client) {
            r[0] = 0; r[1] = 0; r[2] = w->w; r[3] = w->h;
        } else {
            r[0] = w->x; r[1] = w->y; r[2] = w->x + w->w; r[3] = w->y + w->h;
        }
        return 1;
    }
    case 15: { /* GetWindowRelative: get_window_relative(hwnd, param) */
        if (!w) return 0;
        uint32_t cmd = (uint32_t)param;
        HWND target = 0;
        if (cmd == 4) target = w->owner ? w->owner : w->parent;   /* GW_OWNER */
        else if (cmd == 2) { /* GW_HWNDNEXT */ }                  /* not tracked */
        else if (cmd == 3) { /* GW_HWNDPREV */ }
        return target;
    }
    case 16: { /* GetWindowThread: write tid to (DWORD*)param if non-null, return tid */
        if (param) { uint32_t *tid = (uint32_t *)(uintptr_t)param; *tid = 1; }
        return 1;
    }
    case 18: { /* IsChild: walk parent chain */
        HWND p = param ? (HWND)(uintptr_t)param : 0;
        WND_ENTRY *c = w;
        while (c && c->parent) { if (c->parent == p) return 1; c = find_wnd(c->parent); }
        return 0;
    }
    case 20: return 1; /* MapWindowPoints: placeholder */
    case 22: return 1; /* MonitorFromWindow: primary monitor */
    case 23: return 1; /* ScreenToClient: identity */
    case 32: { /* NtUserSetWindowStyle: STYLESTRUCT{styleOld, styleNew};
                  new = (old | styleNew) & ~styleOld; do NOT write styleOld back. */
        uint32_t *s = (uint32_t *)(uintptr_t)param;
        if (!s || !w) return 0;
        uint32_t old = w->style;
        uint32_t set_bits = s[1];
        uint32_t clear_bits = s[0]; /* caller passes styleOld as clear_bits per Wine */
        uint32_t new_style = (old | set_bits) & ~clear_bits;
        if (new_style == old) return new_style;
        w->style = new_style;
        return old;
    }
    default: return 0;
    }
}

uint64_t NtUserCallNoParam(uint32_t code) {
    (void)code;
    return 0;
}

uint64_t NtUserCallTwoParam(uint64_t a, uint64_t b, uint32_t code) {
    /* Codes per .ref/wine-10.0/include/ntuser.h (NtUserCallTwoParam enum):
     * 0 GetDialogProc, 1 GetMenuInfo, 2 GetMonitorInfo, 3 GetSystemMetricsForDpi,
     * 4 MonitorFromRect, 5 SetCaretPos, 6 SetIconParam, 7 SetIMECompositionRect,
     * 8 UnhookWindowsHook, 9 AdjustWindowRect, 10 GetVirtualScreenRect, 11 NtUserAllocWinProc */
    switch (code) {
    case 0: /* GetDialogProc: resolve builtin if encoded, else return a */
        return resolve_winproc(a, 0);
    case 2: { /* GetMonitorInfo: MONITORINFO{cbSize,rcMonitor,rcWork,dwFlags} = 1920x1080 */
        if (b) {
            uint8_t *mi = (uint8_t *)(uintptr_t)b;
            mem_write_le32(mi + 0, 40);            /* cbSize */
            mem_write_le32(mi + 4, 0);             /* rcMonitor.left */
            mem_write_le32(mi + 8, 0);             /* rcMonitor.top */
            mem_write_le32(mi + 12, 1920);         /* rcMonitor.right */
            mem_write_le32(mi + 16, 1080);         /* rcMonitor.bottom */
            mem_write_le32(mi + 20, 0);            /* rcWork.left */
            mem_write_le32(mi + 24, 0);            /* rcWork.top */
            mem_write_le32(mi + 28, 1920);         /* rcWork.right */
            mem_write_le32(mi + 32, 1080);         /* rcWork.bottom */
            mem_write_le32(mi + 36, 1);            /* dwFlags = MONITORINFOF_PRIMARY */
        }
        return 1;
    }
    case 3: return (uint64_t)NtUserGetSystemMetrics((int32_t)a);
    case 4: return 1; /* MonitorFromRect: primary monitor */
    case 5: g_caret_x = (int32_t)a; g_caret_y = (int32_t)b; return 1; /* SetCaretPos */
    case 9: { /* AdjustWindowRect: RECT* at arg2 */
        if (b) {
            int32_t *r = (int32_t *)(uintptr_t)b;
            /* thin frame: add caption + borders approx */
            r[3] += 32; r[1] -= 4; r[2] += 8; r[0] -= 4;
        }
        return 1;
    }
    case 10: { /* GetVirtualScreenRect: {0,0,1920,1080} */
        if (a) {
            int32_t *r = (int32_t *)(uintptr_t)a;
            r[0] = 0; r[1] = 0; r[2] = 1920; r[3] = 1080;
        }
        return 1;
    }
    case 11: return a; /* NtUserAllocWinProc: identity */
    default: return 0;
    }
}

BOOL NtUserInitializeClientPfnArrays(void *pfnA, void *pfnW, void *pfnWorker, void *hMod) {
    (void)pfnWorker; (void)hMod;
    /* ntuser_client_func_ptr is uint64_t[1] on x64: 17 entries each. */
    if (pfnA) { const uint64_t *s = (const uint64_t *)pfnA; for (int i = 0; i < 17; i++) g_builtin_a[i] = s[i]; }
    if (pfnW) { const uint64_t *s = (const uint64_t *)pfnW; for (int i = 0; i < 17; i++) g_builtin_w[i] = s[i]; }
    return TRUE;
}

typedef struct _CREATESTRUCTW_MIN {
    void     *lpCreateParams;
    HANDLE    hInstance;
    HANDLE    hMenu;
    HWND      hwndParent;
    int32_t   cy;
    int32_t   cx;
    int32_t   y;
    int32_t   x;
    int32_t   style;
    const WCHAR *lpszName;
    const WCHAR *lpszClass;
    uint32_t  dwExStyle;
} CREATESTRUCTW_MIN;

BOOL NtUserShowWindow(HWND hwnd, int32_t cmd) {
    WND_ENTRY *w = find_wnd(hwnd);
    uint64_t wp = (w && w->wndproc) ? w->wndproc : 0;
    if (w) w->visible = (cmd != 0);
    w32_log3("ShowW", hwnd, (uint64_t)cmd, wp);
    if (cmd != 0) {
        if (wp) {
            call_wndproc(wp, hwnd, 0x0018 /* WM_SHOWWINDOW */, 1, 0, 0);
        }
        /* WM_ERASEBKGND / WM_PAINT are delivered via the message loop
         * (g_need_paint → WM_PAINT for g_main_hwnd → app wndproc handles
         * its own client + child painting). Direct paint here would hit
         * non-builtin children (e.g. comctl32 StatusBar) whose internal
         * paint code dereferences NULL internals. */
    }
    if (g_surf_alive && (hwnd == g_main_hwnd || !w)) {
        g_need_paint = 1;
        draw_titlebar_chrome();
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
    (void)version; (void)param; (void)flags; (void)ctx;
    int is_child = ((style & WS_CHILD) != 0) || (parent != 0 && parent != g_main_hwnd && find_wnd(parent) != NULL);
    HWND hwnd = g_next_hwnd++;
    uint64_t wndproc = 0;
    uint32_t cb_extra = 0;
    uint64_t cls_hinst = 0;
    int class_idx = -1;
    if (class_name && class_name->Buffer) {
        ensure_builtin_classes();
        for (int i = 0; i < g_class_count; i++) {
            int match = class_name_is_atom(class_name)
                ? (g_classes[i].atom == (uint16_t)(uint64_t)(uintptr_t)class_name->Buffer)
                : class_name_match(class_name->Buffer, class_name->Length,
                                   g_classes[i].name, g_classes[i].name_len);
            if (match) {
                wndproc = g_classes[i].wndproc;
                class_idx = i;
                /* Wine WNDCLASS layout: cbWndExtra @wc+20 (u32), hInstance @wc+24 (u64). */
                cb_extra = mem_read_le32(g_classes[i].wc + 20);
                cls_hinst = mem_read_le64(g_classes[i].wc + 24);
                w32_log3("CLM", hwnd, g_classes[i].atom, wndproc);
                break;
            }
        }
        w32_log3("CLM", hwnd, class_idx, wndproc);
    }
    /* Clamp cbWndExtra to our fixed extra[] window extra memory. */
    if (cb_extra > MAX_WIN_EXTRA) cb_extra = MAX_WIN_EXTRA;
    for (int i = 0; i < MAX_HWNDS; i++) {
        if (!g_hwnds[i].used) {
            WND_ENTRY *e = &g_hwnds[i];
            e->used = 1;
            e->hwnd = hwnd;
            e->parent = parent;
            e->owner = 0;
            e->style = style;
            e->ex_style = ex_style;
            e->x = (x >= 0 && x < 1920) ? x : 0;
            e->y = (y >= 0 && y < 1080) ? y : 0;
            e->w = (w > 0 && w <= 1920) ? w : (is_child ? 480 : 480);
            e->h = (h > 0 && h <= 1080) ? h : (is_child ? 320 : 320);
            e->wndproc = wndproc;
            e->user_data = 0;
            e->id_or_menu = menu;
            e->visible = (style & WS_VISIBLE) ? 1 : 0;
            e->enabled = 1;
            e->cb_extra = cb_extra;
            e->hinstance = inst ? inst : cls_hinst;
            e->class_idx = class_idx;
            for (int k = 0; k < MAX_WIN_EXTRA; k++) e->extra[k] = 0;
            e->text_len = 0;
            for (int pi = 0; pi < MAX_WIN_PROPS; pi++) e->props[pi].used = 0;
            if (window_name && window_name->Buffer) {
                uint16_t chars = window_name->Length / 2;
                if (chars > 63) chars = 63;
                for (uint16_t j = 0; j < chars; j++) e->text[j] = window_name->Buffer[j];
                e->text[chars] = 0;
                e->text_len = chars;
            }
            break;
        }
    }
    if (!is_child && !g_surf_alive) {
        g_main_hwnd = hwnd;
        g_active_hwnd = hwnd;
        g_focus_hwnd = hwnd;
        if (wndproc) g_window_wndproc = wndproc;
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
            fill_surface_rect(0, 0, (int32_t)g_surf.width, (int32_t)g_surf.height, 0xFFF0F0F0u);
            draw_titlebar_chrome();
            raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
        }
        g_need_paint = 1;
    }
    w32_log3("CreateW", hwnd, (uint64_t)parent, wndproc);
    w32_log3("CreateW2", (uint64_t)is_child, (uint64_t)w, (uint64_t)h);
    if (wndproc) {
        WND_ENTRY *we = find_wnd(hwnd);
        int32_t ew = we ? we->w : w;
        int32_t eh = we ? we->h : h;
        CREATESTRUCTW_MIN cs;
        cs.lpCreateParams = param;
        cs.hInstance = inst;
        cs.hMenu = menu;
        cs.hwndParent = parent;
        cs.cy = eh;
        cs.cx = ew;
        cs.y = we ? we->y : y;
        cs.x = we ? we->x : x;
        cs.style = (int32_t)style;
        cs.lpszName = (window_name && window_name->Buffer) ? window_name->Buffer : NULL;
        cs.lpszClass = (class_name && class_name->Buffer) ? class_name->Buffer : NULL;
        cs.dwExStyle = ex_style;
        int64_t ncr = call_wndproc(wndproc, hwnd, 0x0081 /* WM_NCCREATE */, 0, (int64_t)(uintptr_t)&cs, 0);
        w32_log3("NCR", hwnd, (uint64_t)ncr, (uint64_t)is_child);
        if (ncr != 0 || is_child) {
            int64_t wcr = call_wndproc(wndproc, hwnd, 0x0001 /* WM_CREATE */, 0, (int64_t)(uintptr_t)&cs, 0);
            w32_log3("WCR", hwnd, (uint64_t)wcr, 0);
            call_wndproc(wndproc, hwnd, 0x0005 /* WM_SIZE */, 0,
                         (int64_t)(((uint32_t)eh << 16) | ((uint32_t)ew & 0xFFFFu)), 0);
        }
    }
    return hwnd;
}

BOOL NtUserDestroyWindow(HWND hwnd) {
    WND_ENTRY *w = find_wnd(hwnd);
    if (w && hwnd != g_main_hwnd && ((w->style & WS_CHILD) != 0 || w->parent != 0)) {
        w->used = 0;
        g_need_paint = 1;
        return TRUE;
    }
    for (int i = 0; i < MAX_HWNDS; i++) {
        if (g_hwnds[i].used && (g_hwnds[i].hwnd == hwnd || g_hwnds[i].parent == hwnd)) {
            g_hwnds[i].used = 0;
        }
    }
    if (g_surf_alive && (hwnd == g_main_hwnd || hwnd == 0 || !w)) {
        raw_syscall6(SSDT_GDI_DESTROY_SURFACE, g_surf.handle, 0, 0, 0, 0, 0);
        g_surf_alive = 0;
        g_quit_posted = 1;
    }
    return TRUE;
}

BOOL NtUserMoveWindow(HWND hwnd, int32_t x, int32_t y, int32_t w, int32_t h, BOOL repaint) {
    WND_ENTRY *we = find_wnd(hwnd);
    if (we) { we->x = x; we->y = y; we->w = w; we->h = h; }
    if (hwnd == g_main_hwnd && g_surf_alive) {
        g_win_x = x; g_win_y = y;
        raw_syscall6(SSDT_GDI_MOVE_SURFACE, g_surf.handle, (uint64_t)x, (uint64_t)y, 0, 0, 0);
        if (w > 0 && h > 0 && ((uint32_t)w != g_win_w || (uint32_t)h != g_win_h)) {
            g_win_w = (uint32_t)w; g_win_h = (uint32_t)h;
            raw_syscall6(SSDT_GDI_RESIZE_SURFACE, g_surf.handle, (uint64_t)w, (uint64_t)h, 0, 0, 0);
        }
    }
    if (repaint) g_need_paint = 1;
    return TRUE;
}

BOOL NtUserSetWindowPos(HWND hwnd, HWND after, int32_t x, int32_t y, int32_t cx, int32_t cy, uint32_t flags) {
    (void)after;
    if (!(flags & 0x0002 /* SWP_NOMOVE */)) {
        WND_ENTRY *we = find_wnd(hwnd);
        if (we) { we->x = x; we->y = y; }
        if (hwnd == g_main_hwnd && g_surf_alive) {
            g_win_x = x; g_win_y = y;
            raw_syscall6(SSDT_GDI_MOVE_SURFACE, g_surf.handle, (uint64_t)x, (uint64_t)y, 0, 0, 0);
        }
    }
    if (!(flags & 0x0001 /* SWP_NOSIZE */) && cx > 0 && cy > 0) {
        WND_ENTRY *we = find_wnd(hwnd);
        if (we) { we->w = cx; we->h = cy; }
        if (hwnd == g_main_hwnd && g_surf_alive) {
            g_win_w = (uint32_t)cx; g_win_h = (uint32_t)cy;
            raw_syscall6(SSDT_GDI_RESIZE_SURFACE, g_surf.handle, (uint64_t)cx, (uint64_t)cy, 0, 0, 0);
        }
    }
    if (!(flags & 0x0008 /* SWP_NOREDRAW */)) g_need_paint = 1;
    return TRUE;
}

HWND NtUserSetParent(HWND child, HWND new_parent) {
    WND_ENTRY *w = find_wnd(child);
    if (!w) return 0;
    HWND old = w->parent;
    w->parent = new_parent;
    return old;
}

/* Per-window properties (NtUserGetProp/SetProp/RemoveProp). Wine user32
 * GetPropW passes either an atom (IS_INTRESOURCE) or a NUL-terminated wide
 * string straight through to win32u, as does comctl32 SetWindowSubclass. */
static int prop_key_eq(const WIN_PROP *p, const WCHAR *str) {
    if ((uint64_t)(uintptr_t)str < 0x10000ull) {
        return p->is_atom && p->atom == (uint16_t)(uint64_t)(uintptr_t)str;
    }
    if (p->is_atom || !str) return 0;
    for (int i = 0; i < 63; i++) {
        if (p->name[i] != str[i]) return 0;
        if (str[i] == 0) return 1;
    }
    return p->name[63] == 0;
}

static WIN_PROP *find_prop(WND_ENTRY *w, const WCHAR *str) {
    if (!w || !str) return NULL;
    for (int i = 0; i < MAX_WIN_PROPS; i++) {
        if (w->props[i].used && prop_key_eq(&w->props[i], str)) return &w->props[i];
    }
    return NULL;
}

HANDLE NtUserGetProp(HWND hwnd, const WCHAR *str) {
    WIN_PROP *p = find_prop(find_wnd(hwnd), str);
    return p ? (HANDLE)p->value : 0;
}

BOOL NtUserSetProp(HWND hwnd, const WCHAR *str, HANDLE handle) {
    WND_ENTRY *w = find_wnd(hwnd);
    if (!w || !str) return FALSE;
    WIN_PROP *p = find_prop(w, str);
    if (!p) {
        for (int i = 0; i < MAX_WIN_PROPS; i++) {
            if (!w->props[i].used) { p = &w->props[i]; break; }
        }
        if (!p) return FALSE;
        p->used = 1;
        p->atom = 0;
        for (int j = 0; j < 64; j++) p->name[j] = 0;
        if ((uint64_t)(uintptr_t)str < 0x10000ull) {
            p->is_atom = 1;
            p->atom = (uint16_t)(uint64_t)(uintptr_t)str;
        } else {
            p->is_atom = 0;
            for (int j = 0; j < 63 && str[j]; j++) p->name[j] = str[j];
        }
    }
    p->value = handle;
    return TRUE;
}

HANDLE NtUserRemoveProp(HWND hwnd, const WCHAR *str) {
    WIN_PROP *p = find_prop(find_wnd(hwnd), str);
    if (!p) return 0;
    HANDLE v = (HANDLE)p->value;
    p->used = 0;
    p->value = 0;
    return v;
}

HWND NtUserGetAncestor(HWND hwnd, uint32_t ga_flags) {
    (void)ga_flags;
    WND_ENTRY *w = find_wnd(hwnd);
    if (!w) return 0;
    if (ga_flags == 1 /* GA_PARENT */) return w->parent;
    while (w && w->parent != 0) {
        WND_ENTRY *p = find_wnd(w->parent);
        if (!p) break;
        w = p;
    }
    return w ? w->hwnd : g_main_hwnd;
}

HWND NtUserSetFocus(HWND hwnd) {
    HWND old = g_focus_hwnd;
    if (old && old != hwnd) {
        WND_ENTRY *wo = find_wnd(old);
        if (wo && wo->wndproc) call_wndproc(wo->wndproc, old, WM_KILLFOCUS, (uint64_t)(uintptr_t)hwnd, 0, 0);
    }
    g_focus_hwnd = hwnd;
    if (hwnd) {
        WND_ENTRY *wn = find_wnd(hwnd);
        if (wn && wn->wndproc) call_wndproc(wn->wndproc, hwnd, WM_SETFOCUS, (uint64_t)(uintptr_t)old, 0, 0);
    }
    return old;
}

HWND NtUserSetActiveWindow(HWND hwnd) {
    HWND old = g_active_hwnd;
    g_active_hwnd = hwnd;
    return old;
}

HWND NtUserGetForegroundWindow(void) {
    return g_active_hwnd ? g_active_hwnd : g_main_hwnd;
}

HWND NtUserSetCapture(HWND hwnd) {
    HWND old = g_capture_hwnd;
    g_capture_hwnd = hwnd;
    return old;
}

BOOL NtUserInvalidateRect(HWND hwnd, const RECT *rc, BOOL erase) {
    (void)hwnd; (void)rc; (void)erase;
    g_need_paint = 1;
    return TRUE;
}

BOOL NtUserValidateRect(HWND hwnd, const RECT *rc) {
    (void)hwnd; (void)rc;
    return TRUE;
}

BOOL NtUserRedrawWindow(HWND hwnd, const RECT *rc, HRGN rgn, uint32_t flags) {
    (void)hwnd; (void)rc; (void)rgn; (void)flags;
    g_need_paint = 1;
    if (g_surf_alive) {
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

uint64_t NtUserSetTimer(HWND hwnd, uint64_t id, uint32_t elapse, uint64_t proc, uint32_t tol) {
    (void)tol;
    for (int i = 0; i < 16; i++) {
        if (!g_timers[i].used || (g_timers[i].hwnd == hwnd && g_timers[i].id == id)) {
            g_timers[i].used = 1;
            g_timers[i].hwnd = hwnd;
            g_timers[i].id = id ? id : (uint64_t)(i + 1);
            g_timers[i].elapse = elapse;
            g_timers[i].proc = proc;
            return g_timers[i].id;
        }
    }
    return 0;
}

BOOL NtUserKillTimer(HWND hwnd, uint64_t id) {
    for (int i = 0; i < 16; i++) {
        if (g_timers[i].used && g_timers[i].hwnd == hwnd && g_timers[i].id == id) {
            g_timers[i].used = 0;
            return TRUE;
        }
    }
    return FALSE;
}

int32_t NtUserSetWindowLong(HWND hwnd, int32_t idx, int32_t val, BOOL ansi) {
    WND_ENTRY *w = find_wnd(hwnd);
    if (!w) return 0;
    uint64_t old = 0;
    if (!set_window_long_val(w, idx, 4, ansi ? 1 : 0, (uint64_t)(uint32_t)val, &old))
        return 0;
    return (int32_t)old;
}

int64_t NtUserSetWindowLongPtr(HWND hwnd, int32_t idx, int64_t val, BOOL ansi) {
    WND_ENTRY *w = find_wnd(hwnd);
    if (!w) return 0;
    uint64_t old = 0;
    if (!set_window_long_val(w, idx, 8, ansi ? 1 : 0, (uint64_t)val, &old))
        return 0;
    if (idx == -4) w32_log3("SWL", hwnd, old, val);
    return (int64_t)old;
}

int64_t NtUserGetWindowLongPtr(HWND hwnd, int32_t idx, BOOL ansi) {
    WND_ENTRY *w = find_wnd(hwnd);
    if (!w) return 0;
    uint64_t out = 0;
    if (!get_window_long_val(w, idx, 8, ansi ? 1 : 0, &out))
        return 0;
    if (idx == -4) w32_log3("GWL", hwnd, out, 0);
    return (int64_t)out;
}

/* Caret */
BOOL NtUserCreateCaret(HWND hwnd, HBITMAP bm, int32_t w, int32_t h) {
    (void)bm;
    g_caret_hwnd = hwnd;
    g_caret_w = w > 0 ? w : 2;
    g_caret_h = h > 0 ? h : 16;
    g_caret_visible = 0;
    return TRUE;
}
BOOL NtUserShowCaret(HWND hwnd) { (void)hwnd; g_caret_visible = 1; return TRUE; }
BOOL NtUserHideCaret(HWND hwnd) { (void)hwnd; g_caret_visible = 0; return TRUE; }

/* Clipboard */
BOOL NtUserOpenClipboard(HWND hwnd, void *empty) {
    (void)empty;
    g_clip_owner = hwnd;
    g_clip_open = 1;
    return TRUE;
}
BOOL NtUserCloseClipboard(void) { g_clip_open = 0; return TRUE; }
BOOL NtUserEmptyClipboard(void) { g_clip_fmt = 0; g_clip_data = 0; g_clip_len = 0; return TRUE; }
/* Wine win32u signatures (include/ntuser.h):
 *   NTSTATUS NtUserSetClipboardData(UINT, HANDLE, struct set_clipboard_params*)
 *     params = { void *data; size_t size; BOOL cache_only; UINT seqno; }
 *   HANDLE NtUserGetClipboardData(UINT, struct get_clipboard_params*)
 *     params = { void *data; size_t size; size_t data_size; UINT seqno; BOOL data_only; }
 * Set copies params->data[0..params->size] into our static store and
 * returns STATUS_SUCCESS (0). Get copies the stored bytes into the
 * caller's params->data buffer (capacity params->size) and returns
 * params->data as the HGLOBAL. CF_UNICODETEXT<->CF_TEXT conversion is
 * done here when the requested/stored formats differ. */
typedef struct _SET_CLIP_PARAMS { void *data; uint64_t size; int32_t cache_only; uint32_t seqno; } SET_CLIP_PARAMS;
typedef struct _GET_CLIP_PARAMS { void *data; uint64_t size; uint64_t data_size; uint32_t seqno; int32_t data_only; } GET_CLIP_PARAMS;
static uint32_t g_clip_seq = 0;
int32_t NtUserSetClipboardData(uint32_t fmt, HANDLE h, SET_CLIP_PARAMS *params) {
    (void)h;
    if (!g_clip_open) return (int32_t)0xC000000D; /* STATUS_INVALID_PARAMETER */
    if (!params || !params->data) return (int32_t)0xC000000D;
    uint32_t cap = (uint32_t)sizeof(g_clip_buf);
    uint32_t n = (uint32_t)params->size;
    if (n > cap) n = cap;
    const uint8_t *src = (const uint8_t *)params->data;
    for (uint32_t i = 0; i < n; i++) g_clip_buf[i] = src[i];
    g_clip_len = n;
    g_clip_fmt = fmt;
    g_clip_data = (HANDLE)g_clip_buf;
    g_clip_seq++;
    params->seqno = g_clip_seq;
    return 0; /* STATUS_SUCCESS */
}
HANDLE NtUserGetClipboardData(uint32_t fmt, GET_CLIP_PARAMS *params) {
    if (!params || !params->data || !g_clip_data) return 0;
    uint8_t *dst = (uint8_t *)params->data;
    uint32_t cap = (uint32_t)params->size;
    if (fmt == g_clip_fmt) {
        uint32_t n = g_clip_len;
        if (n > cap) { params->data_size = (uint64_t)~0ULL; return 0; }
        for (uint32_t i = 0; i < n; i++) dst[i] = g_clip_buf[i];
        params->size = n;
        params->data_size = n;
        params->seqno = g_clip_seq;
        return (HANDLE)(uintptr_t)params->data;
    }
    if (fmt == 1 /* CF_TEXT */ && g_clip_fmt == 13 /* CF_UNICODETEXT */) {
        uint32_t o = 0;
        for (uint32_t i = 0; i + 1 < g_clip_len && o + 1 < cap; i += 2) {
            uint16_t wc = (uint16_t)(g_clip_buf[i] | ((uint16_t)g_clip_buf[i + 1] << 8));
            if (!wc) break;
            dst[o++] = (uint8_t)(wc & 0x7F);
        }
        if (o < cap) dst[o++] = 0;
        params->size = o;
        params->data_size = o;
        params->seqno = g_clip_seq;
        return (HANDLE)(uintptr_t)params->data;
    }
    if (fmt == 13 && g_clip_fmt == 1) {
        uint32_t o = 0;
        for (uint32_t i = 0; i < g_clip_len && g_clip_buf[i] && o + 1 < cap; i++) {
            dst[o++] = g_clip_buf[i];
            dst[o++] = 0;
        }
        if (o + 1 < cap) { dst[o++] = 0; dst[o++] = 0; }
        params->size = o;
        params->data_size = o;
        params->seqno = g_clip_seq;
        return (HANDLE)(uintptr_t)params->data;
    }
    return 0;
}
BOOL NtUserIsClipboardFormatAvailable(uint32_t fmt) {
    return (fmt == g_clip_fmt && g_clip_data != 0) ? TRUE : FALSE;
}

/* Menus */
BOOL NtUserDestroyMenu(HMENU menu) { (void)menu; return TRUE; }
BOOL NtUserSetMenu(HWND hwnd, HMENU menu) {
    WND_ENTRY *w = find_wnd(hwnd);
    if (w) w->id_or_menu = menu;
    return TRUE;
}
BOOL NtUserTrackPopupMenuEx(HMENU menu, uint32_t flags, int32_t x, int32_t y, HWND hwnd, void *tpm) {
    (void)menu; (void)flags; (void)x; (void)y; (void)hwnd; (void)tpm;
    return FALSE;
}

/* Hit-testing & input state */
HWND NtUserChildWindowFromPointEx(HWND parent, POINT pt, uint32_t flags) {
    (void)flags;
    for (int i = MAX_HWNDS - 1; i >= 0; i--) {
        WND_ENTRY *w = &g_hwnds[i];
        if (!w->used || w->parent != parent || !w->visible) continue;
        if (pt.x >= w->x && pt.x < w->x + w->w && pt.y >= w->y && pt.y < w->y + w->h) {
            return w->hwnd;
        }
    }
    return parent;
}

HWND NtUserWindowFromPoint(POINT pt) {
    if (g_surf_alive && pt.x >= g_win_x && pt.x < g_win_x + (int32_t)g_win_w &&
        pt.y >= g_win_y && pt.y < g_win_y + (int32_t)g_win_h) {
        return g_main_hwnd;
    }
    return 0;
}

BOOL NtUserSetCursorPos(int32_t x, int32_t y) { g_cursor_x = x; g_cursor_y = y; return TRUE; }
HCURSOR NtUserSetCursor(HCURSOR c) { HCURSOR o = g_cursor; g_cursor = c; return o; }
int16_t NtUserGetKeyState(int32_t vk) { return (vk >= 0 && vk < 256) ? (int16_t)(g_key_state[vk] ? 0x8000 : 0) : 0; }
int16_t NtUserGetAsyncKeyState(int32_t vk) { return NtUserGetKeyState(vk); }
BOOL NtUserGetKeyboardState(uint8_t *out) {
    if (!out) return FALSE;
    for (int i = 0; i < 256; i++) out[i] = g_key_state[i];
    return TRUE;
}
uint32_t NtUserGetQueueStatus(uint32_t flags) {
    (void)flags;
    return (g_posted_head != g_posted_tail || g_need_paint) ? 0x00010001u : 0;
}
uint32_t NtUserMsgWaitForMultipleObjectsEx(uint32_t count, const HANDLE *handles, uint32_t ms, uint32_t mask, uint32_t flags) {
    (void)count; (void)handles; (void)ms; (void)mask; (void)flags;
    return 0x00000102u; /* WAIT_TIMEOUT */
}

static HWND target_hwnd_for_input(void) {
    /* Route keyboard input to the focus window if live, else the main hwnd. */
    if (g_focus_hwnd && find_wnd(g_focus_hwnd)) return g_focus_hwnd;
    return g_main_hwnd;
}

static BOOL translate_input_event(const INPUT_EVENT *ev, MSG *msg) {
    g_cursor_x = ev->x;
    g_cursor_y = ev->y;
    msg->pt.x = ev->x;
    msg->pt.y = ev->y;
    msg->time = ev->timestamp_us / 1000;
    msg->lParam = ((int64_t)(ev->y & 0xFFFF) << 16) | (ev->x & 0xFFFF);
    if (ev->kind == 9 /* CLOSE */) {
        msg->hwnd = g_main_hwnd;
        msg->message = WM_CLOSE;
        msg->wParam = 0;
        return TRUE;
    }
    if (ev->kind == 2 /* MOUSE_DOWN */) {
        /* Clicking the top-right [X] button sends immediate WM_CLOSE. */
        if (ev->y >= 0 && ev->y < 36 && ev->x >= (int32_t)g_surf.width - 40 && ev->x < (int32_t)g_surf.width) {
            msg->hwnd = g_main_hwnd;
            msg->message = WM_CLOSE;
            msg->wParam = 0;
            return TRUE;
        }
        HWND hit = NtUserChildWindowFromPointEx(g_main_hwnd, msg->pt, 0);
        msg->hwnd = hit ? hit : g_main_hwnd;
        if (hit && hit != g_main_hwnd) {
            WND_ENTRY *cw = find_wnd(hit);
            if (cw) {
                msg->lParam = ((int64_t)((ev->y - cw->y) & 0xFFFF) << 16) | ((ev->x - cw->x) & 0xFFFF);
            }
        }
        msg->message = WM_LBUTTONDOWN;
        msg->wParam = 1;
        return TRUE;
    }
    if (ev->kind == 3 /* MOUSE_UP */) {
        msg->hwnd = target_hwnd_for_input();
        msg->message = WM_LBUTTONUP;
        msg->wParam = 0;
        return TRUE;
    }
    if (ev->kind == 1 /* MOUSE_MOVE */) {
        msg->hwnd = target_hwnd_for_input();
        msg->message = WM_MOUSEMOVE;
        msg->wParam = 0;
        return TRUE;
    }
    if (ev->kind == 5 /* KEY_DOWN */) {
        if (ev->code < 256) g_key_state[ev->code] = 0x80;
        msg->hwnd = target_hwnd_for_input();
        msg->message = WM_KEYDOWN;
        msg->wParam = ev->code;
        return TRUE;
    }
    if (ev->kind == 6 /* KEY_UP */) {
        if (ev->code < 256) g_key_state[ev->code] = 0;
        msg->hwnd = target_hwnd_for_input();
        msg->message = WM_KEYUP;
        msg->wParam = ev->code;
        return TRUE;
    }
    return FALSE;
}

BOOL NtUserGetMessage(MSG *msg, HWND hwnd, uint32_t min_f, uint32_t max_f) {
    (void)min_f; (void)max_f;
    if (!msg) return FALSE;
    if (g_quit_posted) {
        msg->hwnd = hwnd;
        msg->message = WM_QUIT;
        msg->wParam = g_quit_code;
        msg->lParam = 0;
        return FALSE;
    }
    if (pop_posted(msg)) {
        if (msg->message == WM_QUIT) return FALSE;
        return TRUE;
    }
    if (g_need_paint) {
        g_need_paint = 0;
        msg->hwnd = g_main_hwnd;
        msg->message = WM_PAINT;
        msg->wParam = 0;
        msg->lParam = 0;
        return TRUE;
    }
    INPUT_EVENT ev;
    if (g_surf_alive && raw_syscall6(SSDT_GDI_POLL_INPUT, g_surf.handle, 0xFFFFFFFFu, (uint64_t)&ev, 0, 0, 0) == STATUS_SUCCESS) {
        if (translate_input_event(&ev, msg)) return TRUE;
    }
    msg->hwnd = g_main_hwnd;
    msg->message = WM_NULL;
    return TRUE;
}

BOOL NtUserPeekMessage(MSG *msg, HWND hwnd, uint32_t min_f, uint32_t max_f, uint32_t remove) {
    (void)hwnd; (void)min_f; (void)max_f;
    if (!msg) return FALSE;
    if (pop_posted(msg)) {
        if (msg->message == WM_QUIT) return FALSE;
        return TRUE;
    }
    if (g_need_paint) {
        msg->hwnd = g_main_hwnd;
        msg->message = WM_PAINT;
        if (remove) g_need_paint = 0;
        return TRUE;
    }
    INPUT_EVENT ev;
    if (g_surf_alive && raw_syscall6(SSDT_GDI_POLL_INPUT, g_surf.handle, 0, (uint64_t)&ev, 0, 0, 0) == STATUS_SUCCESS) {
        if (translate_input_event(&ev, msg)) return TRUE;
    }
    return FALSE;
}

BOOL NtUserPostMessage(HWND hwnd, uint32_t msg, uint64_t wParam, int64_t lParam) {
    if (g_posted_tail == g_posted_head + 32) return FALSE;
    POSTED_MSG *m = &g_posted[g_posted_tail % 32];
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

BOOL NtUserPostThreadMessage(HANDLE thread, uint32_t msg, uint64_t wParam, int64_t lParam) {
    (void)thread;
    return NtUserPostMessage(g_main_hwnd, msg, wParam, lParam);
}

int64_t NtUserDispatchMessage(MSG *msg) {
    if (!msg) return 0;
    WND_ENTRY *w = find_wnd(msg->hwnd);
    uint64_t wp = (w && w->wndproc) ? w->wndproc : g_window_wndproc;
    if (!wp) return 0;
    return call_wndproc(wp, msg->hwnd, msg->message, msg->wParam, msg->lParam, 0);
}

/* Wine signature: NtUserMessageCall(hwnd, msg, wParam, lParam, result_info, type, ansi)
 * with type codes from ntuser.h (DefWindowProc=0x029e, CallWindowProc=0x02ab,
 * SendMessage=0x02b1). result_info carries the target proc for CallWindowProc. */
int64_t NtUserMessageCall(HWND hwnd, uint32_t msg, uint64_t wParam, int64_t lParam,
                          void *result_info, uint32_t type, BOOL ansi) {
    if (msg == 0x0081 || type == 0x029E) w32_log3("MC", hwnd, msg, type);
    if (type == 0x02AB) { /* NtUserCallWindowProc: fill params only, caller dispatches */
        WIN_PROC_PARAMS *p = (WIN_PROC_PARAMS *)result_info;
        if (!p) return 0;
        if (!fill_win_proc_params(p, hwnd, msg, wParam, lParam, ansi, 5 /* CALLWINDOWPROC */))
            return 0;
        return 1;
    }
    if (type == 0x3001) { /* NtUserGetDispatchParams: fill params for DispatchMessage */
        WIN_PROC_PARAMS *p = (WIN_PROC_PARAMS *)result_info;
        if (!p) return 0;
        WND_ENTRY *w = find_wnd(hwnd);
        if (!w) { RtlSetLastWin32Error(ERROR_INVALID_WINDOW_HANDLE); return 0; }
        if (!fill_win_proc_params(p, hwnd, msg, wParam, lParam, ansi, 4 /* DISPATCHMESSAGE */))
            return 0;
        return 1;
    }
    if (type == 0x029E) { /* NtUserDefWindowProc */
        if (msg == 0x0081 /* WM_NCCREATE */) return 1;
        if (msg == WM_CLOSE) {
            NtUserDestroyWindow(hwnd);
            return 0;
        }
        return 0;
    }
    if (type == 0x02B1) { /* NtUserSendMessage: fill params only, caller dispatches via dispatch_send_message */
        WIN_PROC_PARAMS *p = (WIN_PROC_PARAMS *)result_info;
        WND_ENTRY *w = find_wnd(hwnd);
        if (!w || !p) { if (p) p->hwnd = 0; return 0; }
        if (!fill_win_proc_params(p, hwnd, msg, wParam, lParam, ansi, 1 /* SENDMESSAGE */))
            { p->hwnd = 0; return 0; }
        return 0; /* Wine user32 SendMessage checks params.hwnd != 0 then dispatches */
    }
    if (type == 0x02B3) { /* NtUserSendMessageTimeout: direct call, write result */
        WND_ENTRY *w = find_wnd(hwnd);
        uint64_t wp = (w && w->wndproc) ? w->wndproc : g_window_wndproc;
        if (!wp) {
            if (result_info) *(uint64_t *)((uint8_t *)result_info + 8) = 0;
            return 0;
        }
        int64_t r = call_wndproc(wp, hwnd, msg, wParam, lParam, ansi);
        if (result_info) *(uint64_t *)((uint8_t *)result_info + 8) = (uint64_t)r;
        return r;
    }
    if (type == 0x02B7) { /* NtUserSendNotifyMessage: direct call, return BOOL */
        WND_ENTRY *w = find_wnd(hwnd);
        uint64_t wp = (w && w->wndproc) ? w->wndproc : g_window_wndproc;
        if (!wp) return 0;
        call_wndproc(wp, hwnd, msg, wParam, lParam, ansi);
        return 1;
    }
    if (type == 0x02B8) { /* NtUserSendMessageCallback: direct call then callback */
        WND_ENTRY *w = find_wnd(hwnd);
        uint64_t wp = (w && w->wndproc) ? w->wndproc : g_window_wndproc;
        if (!wp) return 0;
        int64_t lret = call_wndproc(wp, hwnd, msg, wParam, lParam, ansi);
        if (result_info) {
            void (*callback)(HWND, uint32_t, uint64_t, int64_t) =
                (void (*)(HWND, uint32_t, uint64_t, int64_t))*(uint64_t *)(uintptr_t)result_info;
            uint64_t data = *(uint64_t *)((uint8_t *)result_info + 8);
            if (callback) callback(hwnd, msg, data, lret);
        }
        return 1;
    }
    return 0; /* Do NOT recurse on SpyEnter/SpyExit/etc. */
}

BOOL NtUserTranslateMessage(MSG *msg) {
    if (!msg || msg->message != WM_KEYDOWN) return FALSE;
    uint32_t vk = (uint32_t)msg->wParam;
    uint32_t ch = 0;
    if (vk >= 'A' && vk <= 'Z') ch = (g_key_state[0x10 /* VK_SHIFT */] ? vk : vk + 32);
    else if (vk >= '0' && vk <= '9') ch = vk;
    else if (vk == ' ' || vk == 0x08 || vk == 0x09 || vk == 0x0D) ch = vk;
    if (ch) {
        NtUserPostMessage(msg->hwnd, WM_CHAR, ch, msg->lParam);
        return TRUE;
    }
    return FALSE;
}

HDC NtUserBeginPaint(HWND hwnd, PAINTSTRUCT *ps) {
    bind_dc_to_hwnd((HDC)0xDC01, hwnd);
    DC_STATE *dc = find_dc((HDC)0xDC01);
    w32_log3("BeginP", hwnd, (uint64_t)dc->win_w, (uint64_t)dc->win_h);
    if (ps) {
        ps->hdc = (HDC)0xDC01;
        ps->fErase = 1;
        ps->fRestore = 0;
        ps->fPaintDC = 0;
        ps->fGraphicsMode = 1;
        ps->rcPaint.left = 0;
        ps->rcPaint.top = 0;
        ps->rcPaint.right = dc->win_w;
        ps->rcPaint.bottom = dc->win_h;
        ps->eraseCount = 0;
        ps->reserved1 = 0;
        ps->reserved2 = 0;
    }
    return (HDC)0xDC01;
}

BOOL NtUserEndPaint(HWND hwnd, PAINTSTRUCT *ps) {
    (void)hwnd; (void)ps;
    if (g_surf_alive) {
        draw_titlebar_chrome();
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

uint32_t NtUserGetSystemMetrics(int32_t idx) {
    if (idx == 0) return 1920; /* SM_CXSCREEN */
    if (idx == 1) return 1080; /* SM_CYSCREEN */
    if (idx == 4) return 32;   /* SM_CYCAPTION */
    if (idx == 2) return 17;   /* SM_CXVSCROLL */
    if (idx == 3) return 17;   /* SM_CYHSCROLL */
    return 0;
}

BOOL NtUserSystemParametersInfo(uint32_t action, uint32_t param, void *pv, uint32_t win_ini) {
    (void)action; (void)param; (void)pv; (void)win_ini;
    return FALSE;
}

HDC NtUserGetDC(HWND hwnd) {
    if (!g_surf_alive) return 0;
    bind_dc_to_hwnd((HDC)0xDC01, hwnd);
    return (HDC)0xDC01;
}
HDC NtUserGetWindowDC(HWND hwnd) {
    if (!g_surf_alive) return 0;
    bind_dc_to_hwnd((HDC)0xDC01, hwnd);
    find_dc((HDC)0xDC01)->org_y = 0;
    return (HDC)0xDC01;
}

NTSTATUS NtUserQueryWindow(HWND hwnd, uint32_t field, void *data) {
    if (!data) return STATUS_INVALID_PARAMETER;
    WND_ENTRY *w = find_wnd(hwnd);
    if (field == 0 && w) *(uint64_t *)data = w->parent;
    else *(uint64_t *)data = 0;
    return STATUS_SUCCESS;
}

HWND NtUserWindowFromDC(HDC hdc) { (void)hdc; return g_surf_alive ? g_main_hwnd : 0; }
int32_t NtUserReleaseDC(HWND hwnd, HDC hdc) { (void)hwnd; (void)hdc; return 1; }

uint16_t NtUserRegisterClassExWOW(
    void *wc, UNICODE_STRING *name, UNICODE_STRING *version,
    void *class_menu, uint32_t fnid, uint32_t flags, uint32_t *wow
) {
    (void)version; (void)class_menu; (void)fnid; (void)flags; (void)wow;
    ensure_builtin_classes();
    uint16_t atom = class_name_is_atom(name)
        ? (uint16_t)(uint64_t)(uintptr_t)name->Buffer : g_next_atom++;
    if (wc && g_class_count < 128) {
        /* Re-registering an existing name/atom replaces the old entry. */
        for (int i = 0; i < g_class_count; i++) {
            int exists = class_name_is_atom(name)
                ? (g_classes[i].atom == atom)
                : (name && name->Buffer && class_name_match(name->Buffer, name->Length,
                                                            g_classes[i].name, g_classes[i].name_len));
            if (exists) {
                g_classes[i].wndproc = *(uint64_t *)((uint8_t *)wc + 8);
                const uint8_t *src = (const uint8_t *)wc;
                for (int j = 0; j < 128; j++) g_classes[i].wc[j] = src[j];
                return atom;
            }
        }
        CLASS_ENTRY *e = &g_classes[g_class_count++];
        e->atom = atom;
        e->wndproc = *(uint64_t *)((uint8_t *)wc + 8);
        if (name && name->Buffer && !class_name_is_atom(name) && name->Length <= sizeof(e->name)) {
            for (int i = 0; i < (int)(name->Length / 2); i++) e->name[i] = name->Buffer[i];
            e->name_len = name->Length;
        } else {
            e->name_len = 0;
        }
        const uint8_t *src = (const uint8_t *)wc;
        for (int i = 0; i < 128; i++) e->wc[i] = src[i];
    }
    w32_log3("RegC", atom, name ? (uint64_t)name->Length : 0, wc ? *(uint64_t *)((uint8_t *)wc + 8) : 0);
    return atom;
}

BOOL NtUserGetClassInfoEx(HANDLE inst, UNICODE_STRING *name, void *wc, void *menu, BOOL ansi) {
    (void)inst; (void)menu; (void)ansi;
    if (!name || !name->Buffer) return FALSE;
    ensure_builtin_classes();
    for (int i = 0; i < g_class_count; i++) {
        int match = class_name_is_atom(name)
            ? (g_classes[i].atom == (uint16_t)(uint64_t)(uintptr_t)name->Buffer)
            : class_name_match(name->Buffer, name->Length, g_classes[i].name, g_classes[i].name_len);
        if (match) {
            if (wc) {
                uint8_t *dst = (uint8_t *)wc;
                for (int j = 0; j < 128; j++) dst[j] = g_classes[i].wc[j];
            }
            return g_classes[i].atom;
        }
    }
    return FALSE;
}

uint32_t NtUserGetSystemDpiForProcess(HANDLE proc) { (void)proc; return 96; }

/* -------------------------------------------------------------------------
 * Core NtGdi* exports (real DCs, bitmaps, brushes, pens, regions, clipping, text)
 * ------------------------------------------------------------------------- */
HDC NtGdiCreateCompatibleDC(HDC hdc) {
    (void)hdc;
    for (int i = 1; i < MAX_DCS; i++) {
        if (!g_dcs[i].used) {
            g_dcs[i].used = 1;
            g_dcs[i].is_mem = 1;
            g_dcs[i].brush = 0xB001;
            g_dcs[i].pen = 0;
            g_dcs[i].bitmap = 0;
            g_dcs[i].font = 0;
            g_dcs[i].has_clip = 0;
            g_dcs[i].pos_x = g_dcs[i].pos_y = 0;
            g_dcs[i].bk_color = 0xFF1E1E24u;
            g_dcs[i].text_color = 0xFFFFFFFFu;
            g_dcs[i].bk_mode = 2;
            return (HDC)(0xDC01u + (uint64_t)i);
        }
    }
    return (HDC)0xDC02;
}

BOOL NtGdiDeleteObjectApp(HANDLE obj) {
    if (obj >= 0xDC02 && obj < 0xDC01 + MAX_DCS) {
        g_dcs[obj - 0xDC01].used = 0;
        return TRUE;
    }
    GDI_OBJ *o = find_obj(obj);
    if (o) {
        if (o->type == GDI_TYPE_BITMAP && o->bm_slot >= 0 && o->bm_slot < MAX_BM_POOL) {
            g_bm_pool_used[o->bm_slot] = 0;
        }
        o->used = 0;
    }
    return TRUE;
}

int32_t NtGdiGetDeviceCaps(HDC hdc, int32_t idx) {
    (void)hdc;
    if (idx == 8) return 1920;  /* HORZRES */
    if (idx == 10) return 1080; /* VERTRES */
    if (idx == 12) return 32;   /* BITSPIXEL */
    if (idx == 88) return 96;   /* LOGPIXELSX */
    if (idx == 90) return 96;   /* LOGPIXELSY */
    return 0;
}

int NtGdiExtGetObjectW(HANDLE h, int c, void *pv) {
    /* Wine's NtGdiExtGetObjectW returns the extent (dimensions) of a GDI
     * object. For our simple implementation, return a minimal non-zero
     * extent so gdi32 doesn't treat the result as a NULL handle and
     * dereference it (cr2=0x70). */
    (void)h; (void)c; (void)pv;
    return 1;
}

int NtUserQueryInputContext(HANDLE h) {
    /* Wine's NtUserQueryInputContext returns an HIMC (input context handle).
     * Return a valid non-NULL handle so gdi32 doesn't dereference NULL. */
    (void)h;
    return 1;
}

int NtUserGetProcessDpiAwarenessContext(HANDLE h) {
    /* Wine's NtUserGetProcessDpiAwarenessContext returns a DPI awareness context
     * handle. Return a valid non-NULL handle. */
    (void)h;
    return 1;
}

/* Wine win32u: returns the underlying GDI object of a DC. gdi32 calls
 * this during init (e.g. GetObjectType) and dereferences the result via
 * GDI_GetObjPtr which type-checks against the requested NTGDI_OBJ_* value.
 * Must return a handle registered with the matching type, or gdi32
 * NULL-derefs (cr2=0x70). */
HANDLE NtGdiGetDCObject(HDC hdc, uint32_t type) {
    DC_STATE *dc = find_dc(hdc);
    if (!dc || !dc->used) return 0;
    switch (type) {
    case 0x00050000u: /* NTGDI_OBJ_SURF: return the DC handle itself, which is
                       * registered at g_gdi_table[LOWORD(0xDC01)] as SURF. */
        return dc->bitmap ? dc->bitmap : (HANDLE)hdc;
    case 0x00090000u: /* NTGDI_OBJ_BITMAP */
        return dc->bitmap;
    case 0x00100000u: /* NTGDI_OBJ_BRUSH */
        return 0xB001u; /* system brush, registered in DllMain */
    case 0x00300000u: /* NTGDI_OBJ_PEN */
        return dc->pen ? dc->pen : 0;
    case 0x000a0000u: /* NTGDI_OBJ_FONT */
        return dc->font ? dc->font : 0;
    default:
        return 0;
    }
}

HBRUSH NtGdiCreateSolidBrush(uint32_t color) {
    HANDLE h = alloc_obj(GDI_TYPE_BRUSH);
    GDI_OBJ *o = find_obj(h);
    if (o) o->color = colorref_to_argb(color);
    return h ? h : (HBRUSH)0xB001;
}

HPEN NtGdiCreatePen(int32_t style, int32_t width, uint32_t color) {
    (void)style;
    HANDLE h = alloc_obj(GDI_TYPE_PEN);
    GDI_OBJ *o = find_obj(h);
    if (o) { o->color = colorref_to_argb(color); o->pen_w = width > 0 ? (uint32_t)width : 1; }
    return h;
}

HBITMAP NtGdiCreateCompatibleBitmap(HDC hdc, int32_t w, int32_t h) {
    (void)hdc;
    if (w <= 0 || h <= 0) return 0;
    HANDLE obj = alloc_obj(GDI_TYPE_BITMAP);
    GDI_OBJ *o = find_obj(obj);
    if (!o) return 0;
    o->bm_w = w; o->bm_h = h;
    if ((int64_t)w * (int64_t)h <= BM_POOL_PIX) {
        for (int i = 0; i < MAX_BM_POOL; i++) {
            if (!g_bm_pool_used[i]) {
                g_bm_pool_used[i] = 1;
                o->bm_slot = i;
                o->bm_bits = g_bm_pool[i];
                break;
            }
        }
    }
    return obj;
}

HBITMAP NtGdiCreateBitmap(int32_t w, int32_t h, uint32_t planes, uint32_t bpp, const void *bits) {
    (void)planes; (void)bpp; (void)bits;
    return NtGdiCreateCompatibleBitmap(0, w, h);
}

HBITMAP NtGdiCreateDIBSection(HDC hdc, const void *bmi, uint32_t usage, void **ppv, HANDLE sec, uint32_t off) {
    (void)hdc; (void)usage; (void)sec; (void)off;
    int32_t w = 64, h = 64;
    if (bmi) {
        w = *(const int32_t *)((const uint8_t *)bmi + 4);
        h = *(const int32_t *)((const uint8_t *)bmi + 8);
        if (h < 0) h = -h;
    }
    HBITMAP bm = NtGdiCreateCompatibleBitmap(hdc, w, h);
    GDI_OBJ *o = find_obj(bm);
    if (ppv) *ppv = (o && o->bm_bits) ? (void *)o->bm_bits : NULL;
    return bm;
}

HANDLE NtGdiSelectObject(HDC hdc, HANDLE obj) {
    DC_STATE *dc = find_dc(hdc);
    GDI_OBJ *o = find_obj(obj);
    if (!o) return obj;
    if (o->type == GDI_TYPE_BRUSH)  { HANDLE old = dc->brush;  dc->brush = obj;  return old; }
    if (o->type == GDI_TYPE_PEN)    { HANDLE old = dc->pen;    dc->pen = obj;    return old; }
    if (o->type == GDI_TYPE_BITMAP) { HANDLE old = dc->bitmap; dc->bitmap = obj; return old; }
    if (o->type == GDI_TYPE_FONT)   { HANDLE old = dc->font;   dc->font = obj;   return old; }
    return obj;
}

HBITMAP NtGdiSelectBitmap(HDC hdc, HBITMAP bm) { return NtGdiSelectObject(hdc, bm); }

HRGN NtGdiCreateRectRgn(int32_t x0, int32_t y0, int32_t x1, int32_t y1) {
    HANDLE h = alloc_obj(GDI_TYPE_RGN);
    GDI_OBJ *o = find_obj(h);
    if (o) { o->x0 = x0; o->y0 = y0; o->x1 = x1; o->y1 = y1; }
    return h;
}

BOOL NtGdiSetRectRgn(HRGN rgn, int32_t x0, int32_t y0, int32_t x1, int32_t y1) {
    GDI_OBJ *o = find_obj(rgn);
    if (!o || o->type != GDI_TYPE_RGN) return FALSE;
    o->x0 = x0; o->y0 = y0; o->x1 = x1; o->y1 = y1;
    return TRUE;
}

int32_t NtGdiCombineRgn(HRGN dst, HRGN a, HRGN b, int32_t mode) {
    (void)mode;
    GDI_OBJ *od = find_obj(dst), *oa = find_obj(a), *ob = find_obj(b);
    if (!od || !oa) return 0;
    od->x0 = oa->x0; od->y0 = oa->y0; od->x1 = oa->x1; od->y1 = oa->y1;
    if (ob) {
        if (ob->x0 < od->x0) od->x0 = ob->x0;
        if (ob->y0 < od->y0) od->y0 = ob->y0;
        if (ob->x1 > od->x1) od->x1 = ob->x1;
        if (ob->y1 > od->y1) od->y1 = ob->y1;
    }
    return 2; /* SIMPLEREGION */
}

BOOL NtGdiEqualRgn(HRGN a, HRGN b) {
    GDI_OBJ *oa = find_obj(a), *ob = find_obj(b);
    if (!oa || !ob) return FALSE;
    return (oa->x0 == ob->x0 && oa->y0 == ob->y0 && oa->x1 == ob->x1 && oa->y1 == ob->y1) ? TRUE : FALSE;
}

int32_t NtGdiIntersectClipRect(HDC hdc, int32_t l, int32_t t, int32_t r, int32_t b) {
    DC_STATE *dc = find_dc(hdc);
    if (!dc->has_clip) {
        dc->clip.left = l; dc->clip.top = t; dc->clip.right = r; dc->clip.bottom = b;
        dc->has_clip = 1;
    } else {
        if (l > dc->clip.left) dc->clip.left = l;
        if (t > dc->clip.top) dc->clip.top = t;
        if (r < dc->clip.right) dc->clip.right = r;
        if (b < dc->clip.bottom) dc->clip.bottom = b;
    }
    return (dc->clip.right > dc->clip.left && dc->clip.bottom > dc->clip.top) ? 2 : 1;
}

int32_t NtGdiGetAppClipBox(HDC hdc, RECT *rect) {
    if (!rect) return 0;
    DC_STATE *dc = find_dc(hdc);
    if (dc->has_clip) {
        *rect = dc->clip;
    } else {
        rect->left = 0;
        rect->top = 0;
        rect->right = dc->win_w > 0 ? dc->win_w : (int32_t)g_surf.width;
        rect->bottom = dc->win_h > 0 ? dc->win_h : (int32_t)g_surf.height;
    }
    return (rect->right > rect->left && rect->bottom > rect->top) ? 2 /* SIMPLEREGION */ : 1 /* NULLREGION */;
}

int32_t NtGdiExcludeClipRect(HDC hdc, int32_t l, int32_t t, int32_t r, int32_t b) {
    (void)hdc; (void)l; (void)t; (void)r; (void)b;
    return 2;
}

int32_t NtGdiExtSelectClipRgn(HDC hdc, HRGN rgn, int32_t mode) {
    (void)mode;
    DC_STATE *dc = find_dc(hdc);
    if (!rgn) { dc->has_clip = 0; return 2; }
    GDI_OBJ *o = find_obj(rgn);
    if (o && o->type == GDI_TYPE_RGN) {
        dc->clip.left = o->x0; dc->clip.top = o->y0; dc->clip.right = o->x1; dc->clip.bottom = o->y1;
        dc->has_clip = 1;
    }
    return 2;
}

BOOL NtGdiMoveTo(HDC hdc, int32_t x, int32_t y, POINT *old) {
    DC_STATE *dc = find_dc(hdc);
    if (old) { old->x = dc->pos_x; old->y = dc->pos_y; }
    dc->pos_x = x; dc->pos_y = y;
    return TRUE;
}

BOOL NtGdiLineTo(HDC hdc, int32_t x1, int32_t y1) {
    DC_STATE *dc = find_dc(hdc);
    GDI_OBJ *pen = find_obj(dc->pen);
    uint32_t col = pen ? pen->color : 0xFFFFFFFFu;
    int32_t x0 = dc->pos_x, y0 = dc->pos_y;
    int32_t dx = x1 - x0; if (dx < 0) dx = -dx;
    int32_t dy = y1 - y0; if (dy < 0) dy = -dy;
    int32_t sx = x0 < x1 ? 1 : -1;
    int32_t sy = y0 < y1 ? 1 : -1;
    int32_t err = dx - dy;
    for (;;) {
        draw_pixel_clipped(hdc, x0, y0, col);
        if (x0 == x1 && y0 == y1) break;
        int32_t e2 = 2 * err;
        if (e2 > -dy) { err -= dy; x0 += sx; }
        if (e2 < dx)  { err += dx; y0 += sy; }
    }
    dc->pos_x = x1; dc->pos_y = y1;
    return TRUE;
}

BOOL NtGdiPatBlt(HDC hdc, int32_t x, int32_t y, int32_t w, int32_t h, uint32_t rop) {
    (void)rop;
    DC_STATE *dc = find_dc(hdc);
    GDI_OBJ *br = find_obj(dc->brush);
    uint32_t col = br ? br->color : 0xFF3A3A4Cu;
    w32_log3("PatB", (uint64_t)(uint32_t)w, (uint64_t)(uint32_t)h, col);
    for (int32_t py = y; py < y + h; py++) {
        for (int32_t px = x; px < x + w; px++) draw_pixel_clipped(hdc, px, py, col);
    }
    if (!dc->is_mem && g_surf_alive) {
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

BOOL NtGdiRectangle(HDC hdc, int32_t x, int32_t y, int32_t w, int32_t h) {
    return NtGdiPatBlt(hdc, x, y, w, h, 0);
}

BOOL NtGdiBitBlt(HDC dst, int32_t x, int32_t y, int32_t w, int32_t h, HDC src, int32_t sx, int32_t sy, uint32_t rop) {
    (void)rop;
    DC_STATE *sdc = find_dc(src);
    DC_STATE *ddc = find_dc(dst);
    if (sdc->is_mem && sdc->bitmap) {
        GDI_OBJ *bm = find_obj(sdc->bitmap);
        if (bm && bm->type == GDI_TYPE_BITMAP && bm->bm_bits) {
            for (int32_t dy = 0; dy < h; dy++) {
                int32_t py = sy + dy;
                if (py < 0 || py >= bm->bm_h) continue;
                for (int32_t dx = 0; dx < w; dx++) {
                    int32_t px = sx + dx;
                    if (px < 0 || px >= bm->bm_w) continue;
                    draw_pixel_clipped(dst, x + dx, y + dy, bm->bm_bits[py * bm->bm_w + px]);
                }
            }
            if (!ddc->is_mem && g_surf_alive) {
                raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
            }
            return TRUE;
        }
    }
    if (g_surf_alive) {
        fill_surface_rect(x, y, x + w, y + h, (dst == src) ? 0xFF1E1E24u : 0xFF000000u);
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return TRUE;
}

BOOL NtGdiStretchBlt(HDC dst, int32_t dx, int32_t dy, int32_t dw, int32_t dh,
                     HDC src, int32_t sx, int32_t sy, int32_t sw, int32_t sh, uint32_t rop, uint32_t bk) {
    (void)sw; (void)sh; (void)bk;
    return NtGdiBitBlt(dst, dx, dy, dw, dh, src, sx, sy, rop);
}

int32_t NtGdiStretchDIBitsInternal(HDC hdc, int32_t dx, int32_t dy, int32_t dw, int32_t dh,
                                   int32_t sx, int32_t sy, int32_t sw, int32_t sh,
                                   const void *bits, const void *bmi, uint32_t usage,
                                   uint32_t rop, uint32_t cj_bmi, uint32_t cj_bits, HANDLE xform) {
    (void)usage; (void)rop; (void)cj_bmi; (void)cj_bits; (void)xform;
    if (!bits || !bmi || dw <= 0 || dh <= 0 || sw <= 0 || sh <= 0) return 0;
    int32_t bw = *(const int32_t *)((const uint8_t *)bmi + 4);
    int32_t bh = *(const int32_t *)((const uint8_t *)bmi + 8);
    int top_down = (bh < 0);
    if (bh < 0) bh = -bh;
    const uint32_t *pix = (const uint32_t *)bits;
    for (int32_t y = 0; y < dh; y++) {
        int32_t src_y = sy + (y * sh) / dh;
        if (!top_down) src_y = bh - 1 - src_y;
        if (src_y < 0 || src_y >= bh) continue;
        for (int32_t x = 0; x < dw; x++) {
            int32_t src_x = sx + (x * sw) / dw;
            if (src_x < 0 || src_x >= bw) continue;
            draw_pixel_clipped(hdc, dx + x, dy + y, pix[src_y * bw + src_x] | 0xFF000000u);
        }
    }
    if (!find_dc(hdc)->is_mem && g_surf_alive) {
        raw_syscall6(SSDT_GDI_PRESENT_SURFACE, g_surf.handle, 0, 0, g_surf.width, g_surf.height, 0);
    }
    return sh;
}

BOOL NtGdiFillRgn(HDC hdc, HRGN rgn, HBRUSH brush) {
    GDI_OBJ *r = find_obj(rgn), *b = find_obj(brush);
    if (!r || r->type != GDI_TYPE_RGN) return FALSE;
    uint32_t col = b ? b->color : 0xFF3A3A4Cu;
    for (int32_t y = r->y0; y < r->y1; y++) {
        for (int32_t x = r->x0; x < r->x1; x++) draw_pixel_clipped(hdc, x, y, col);
    }
    return TRUE;
}

BOOL NtGdiFrameRgn(HDC hdc, HRGN rgn, HBRUSH brush, int32_t w, int32_t h) {
    (void)w; (void)h;
    GDI_OBJ *r = find_obj(rgn), *b = find_obj(brush);
    if (!r || r->type != GDI_TYPE_RGN) return FALSE;
    uint32_t col = b ? b->color : 0xFFFFFFFFu;
    for (int32_t x = r->x0; x < r->x1; x++) {
        draw_pixel_clipped(hdc, x, r->y0, col);
        draw_pixel_clipped(hdc, x, r->y1 - 1, col);
    }
    for (int32_t y = r->y0; y < r->y1; y++) {
        draw_pixel_clipped(hdc, r->x0, y, col);
        draw_pixel_clipped(hdc, r->x1 - 1, y, col);
    }
    return TRUE;
}

BOOL NtGdiInvertRgn(HDC hdc, HRGN rgn) {
    (void)hdc; (void)rgn;
    return TRUE;
}

uint32_t NtGdiGetPixel(HDC hdc, int32_t x, int32_t y) {
    (void)hdc;
    if (!g_surf_alive || !g_surf.user_va || x < 0 || y < 0 ||
        x >= (int32_t)g_surf.width || y >= (int32_t)g_surf.height) return 0xFFFFFFFFu;
    uint32_t *row = (uint32_t *)((uint8_t *)g_surf.user_va + (uint64_t)y * g_surf.stride);
    return argb_to_colorref(row[x]);
}

uint32_t NtGdiSetPixel(HDC hdc, int32_t x, int32_t y, uint32_t color) {
    draw_pixel_clipped(hdc, x, y, colorref_to_argb(color));
    return color;
}

BOOL NtGdiGetTextMetricsW(HDC hdc, void *tm_out, uint32_t size) {
    (void)hdc;
    if (!tm_out || size < 60) return FALSE;
    NTSTATUS st = (NTSTATUS)raw_syscall6(SSDT_GDI_GET_TEXT_METRICS_W,
        0, (uint64_t)(uintptr_t)tm_out, (uint64_t)size, 0, 0, 0);
    return st == STATUS_SUCCESS;
}

BOOL NtGdiGetTextExtentExW(HDC hdc, const WCHAR *str, int32_t count, int32_t max_ext,
                           int32_t *fit, int32_t *dx, SIZE *sz, uint32_t flags) {
    (void)hdc; (void)flags;
    if (!str || count < 0) return FALSE;
    NTSTATUS st = (NTSTATUS)raw_syscall6(SSDT_GDI_GET_TEXT_EXTENT_EX_W,
        (uint64_t)(uintptr_t)str, (uint64_t)count, (uint64_t)max_ext,
        (uint64_t)(uintptr_t)fit, (uint64_t)(uintptr_t)dx, (uint64_t)(uintptr_t)sz);
    return st == STATUS_SUCCESS;
}

BOOL NtGdiExtTextOutW(HDC hdc, int32_t x, int32_t y, uint32_t flags, RECT *clip, WCHAR *str, uint32_t len, int32_t *adv) {
    (void)hdc; (void)clip; (void)adv;
    if (!str || len == 0) return FALSE;
    NTSTATUS st = (NTSTATUS)raw_syscall6(SSDT_GDI_EXT_TEXT_OUT_W,
        (uint64_t)x, (uint64_t)y, (uint64_t)flags,
        0, (uint64_t)(uintptr_t)str, (uint64_t)len);
    return st == STATUS_SUCCESS;
}
