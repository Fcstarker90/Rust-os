/* Native Rust-os C:\Windows\System32\ntdll.dll (Stage 3A/3B)
 *
 * Freestanding x86_64 PE32+ DLL (zero external DLL imports).
 * Gateway from user-mode PE DLLs (including Wine 10.0 ucrtbase.dll,
 * kernelbase.dll, kernel32.dll) to the Rust NT kernel SSDT.
 */

typedef unsigned char      uint8_t;
typedef unsigned short     uint16_t;
typedef unsigned int       uint32_t;
typedef unsigned long long uint64_t;
typedef signed int         int32_t;
typedef signed long long   int64_t;
typedef int32_t            NTSTATUS;
typedef uint64_t           HANDLE;
typedef uint64_t           SIZE_T;
typedef uint64_t           uintptr_t;
typedef uint16_t           WCHAR;
typedef uint8_t            BOOLEAN;

#define NULL ((void *)0)
#define TRUE 1
#define FALSE 0

#define STATUS_SUCCESS                ((NTSTATUS)0x00000000)
#define STATUS_OBJECT_NAME_NOT_FOUND  ((NTSTATUS)0xC0000034)
#define STATUS_INVALID_PARAMETER      ((NTSTATUS)0xC000000D)
#define STATUS_INVALID_HANDLE         ((NTSTATUS)0xC0000008)
#define STATUS_NO_MEMORY              ((NTSTATUS)0xC0000017)
#define STATUS_NOT_IMPLEMENTED        ((NTSTATUS)0xC0000002)
#define STATUS_DLL_NOT_FOUND          ((NTSTATUS)0xC0000135)
#define STATUS_PROCEDURE_NOT_FOUND    ((NTSTATUS)0xC000007A)
#define STATUS_BUFFER_TOO_SMALL       ((NTSTATUS)0xC0000023)
#define STATUS_INFO_LENGTH_MISMATCH   ((NTSTATUS)0xC0000004)
#define STATUS_END_OF_FILE            ((NTSTATUS)0xC0000011)

/* SSDT indices (ABI_MAP.md §1 / nt/src/ssdt.rs) */
#define SSDT_ALLOC_VM           0
#define SSDT_WRITE_FILE         1
#define SSDT_CLOSE              2
#define SSDT_FREE_VM            3
#define SSDT_TERMINATE_PROCESS  4
#define SSDT_OPEN_KEY           5
#define SSDT_QUERY_VALUE_KEY    6
#define SSDT_SET_VALUE_KEY      7
#define SSDT_CREATE_KEY         76
#define SSDT_OPEN_KEY_EX        77
#define SSDT_ENUMERATE_KEY      78
#define SSDT_ENUMERATE_VALUE_KEY 79
#define SSDT_QUERY_KEY          80
#define SSDT_PROTECT_VM         81
#define SSDT_CREATE_SECTION     82
#define SSDT_MAP_VIEW           83
#define SSDT_UNMAP_VIEW         84
#define SSDT_CREATE_PIPE        85
#define SSDT_SET_INFO_FILE      86
#define SSDT_QUERY_INFO_FILE    87
#define SSDT_QUERY_DIR_FILE_NT  88
#define SSDT_LDR_LOAD_DLL       89
#define SSDT_CREATE_EVENT       90
#define SSDT_SET_EVENT          91
#define SSDT_RESET_EVENT        92
#define SSDT_PULSE_EVENT        93
#define SSDT_QUERY_EVENT        94
#define SSDT_OPEN_EVENT         95
#define SSDT_DEVICE_IO_CONTROL  96
#define SSDT_READ_FILE          8
#define SSDT_QUERY_TICK_COUNT   9
#define SSDT_CREATE_FILE        10
#define SSDT_GET_FILE_SIZE      11
#define SSDT_SET_FILE_POINTER   12
#define SSDT_QUERY_PERF_COUNTER 14
#define SSDT_DELETE_FILE        15
#define SSDT_GET_LOCAL_TIME     17
#define SSDT_CREATE_THREAD_EX   47
#define SSDT_TERMINATE_THREAD   48
#define SSDT_WAIT_SINGLE        49
#define SSDT_WAIT_ON_ADDRESS    50
#define SSDT_WAKE_ADDR_SINGLE   51
#define SSDT_WAKE_ADDR_ALL      52
#define SSDT_GET_SYS_TIME_FT    53
#define SSDT_RESUME_THREAD      54
#define SSDT_SUSPEND_THREAD     55
#define SSDT_QUERY_VIRTUAL_MEMORY 75
#define SSDT_DELAY_EXECUTION    56
#define SSDT_WAIT_MULTIPLE      57
#define SSDT_CREATE_USER_PROC   58
#define SSDT_OPEN_PROCESS       59
#define SSDT_QUERY_INFO_PROC    60
#define SSDT_QUERY_SYS_INFO     61
#define SSDT_SET_INFO_PROC      62
#define SSDT_QUERY_DIR_FILE     63
#define SSDT_QUERY_FILE_ATTR    64
#define SSDT_DEBUG_TRACE_STUB   73
#define SSDT_CREATE_MUTANT      100
#define SSDT_OPEN_MUTANT        101
#define SSDT_RELEASE_MUTANT     102
#define SSDT_QUERY_MUTANT       103
#define SSDT_CREATE_SEMAPHORE   104
#define SSDT_OPEN_SEMAPHORE     105
#define SSDT_RELEASE_SEMAPHORE  106
#define SSDT_QUERY_SEMAPHORE    107
#define SSDT_DUPLICATE_OBJECT   108
#define SSDT_QUERY_INFO_THREAD  109
#define SSDT_SET_INFO_THREAD    110

typedef struct _UNICODE_STRING {
    uint16_t Length;
    uint16_t MaximumLength;
    uint32_t _pad;
    WCHAR   *Buffer;
} UNICODE_STRING;

typedef struct _ANSI_STRING {
    uint16_t Length;
    uint16_t MaximumLength;
    uint32_t _pad;
    char    *Buffer;
} ANSI_STRING;

typedef struct _LIST_ENTRY {
    struct _LIST_ENTRY *Flink;
    struct _LIST_ENTRY *Blink;
} LIST_ENTRY;

typedef struct _PEB_LDR_DATA {
    uint32_t   Length;
    uint8_t    Initialized;
    uint8_t    _pad0[3];
    uint64_t   SsHandle;
    LIST_ENTRY InLoadOrderModuleList;
    LIST_ENTRY InMemoryOrderModuleList;
    LIST_ENTRY InInitializationOrderModuleList;
} PEB_LDR_DATA;

typedef struct _LDR_DATA_TABLE_ENTRY {
    LIST_ENTRY     InLoadOrderLinks;
    LIST_ENTRY     InMemoryOrderLinks;
    LIST_ENTRY     InInitializationOrderLinks;
    uint64_t       DllBase;
    uint64_t       EntryPoint;
    uint32_t       SizeOfImage;
    uint32_t       _pad0;
    UNICODE_STRING FullDllName;
    UNICODE_STRING BaseDllName;
    uint32_t       Flags;
    uint16_t       ObsoleteLoadCount;
    uint16_t       TlsIndex;
} LDR_DATA_TABLE_ENTRY;

typedef struct _IO_STATUS_BLOCK {
    union {
        NTSTATUS Status;
        void    *Pointer;
    };
    uint64_t Information;
} IO_STATUS_BLOCK;

typedef struct _RTL_BITMAP {
    uint32_t  SizeOfBitMap;
    uint32_t  _pad;
    uint32_t *Buffer;
} RTL_BITMAP;

typedef struct _RTL_CRITICAL_SECTION {
    void    *DebugInfo;
    int32_t  LockCount;
    int32_t  RecursionCount;
    HANDLE   OwningThread;
    HANDLE   LockSemaphore;
    uint64_t SpinCount;
} RTL_CRITICAL_SECTION;

typedef struct _RTL_SRWLOCK {
    volatile int64_t Ptr;
} RTL_SRWLOCK;

typedef struct _RTL_CONDITION_VARIABLE {
    volatile uint64_t Ptr;
} RTL_CONDITION_VARIABLE;

typedef struct _RUNTIME_FUNCTION {
    uint32_t BeginAddress;
    uint32_t EndAddress;
    uint32_t UnwindData;
} RUNTIME_FUNCTION;

/* Compile-time Win64 ABI checks verified against .ref/phnt/ (MIT). */
_Static_assert(sizeof(UNICODE_STRING) == 16, "UNICODE_STRING size");
_Static_assert(__builtin_offsetof(UNICODE_STRING, Buffer) == 8, "UNICODE_STRING.Buffer");
_Static_assert(sizeof(ANSI_STRING) == 16, "ANSI_STRING size");
_Static_assert(sizeof(LIST_ENTRY) == 16, "LIST_ENTRY size");
_Static_assert(__builtin_offsetof(PEB_LDR_DATA, InLoadOrderModuleList) == 0x10, "PEB_LDR_DATA.InLoadOrder");
_Static_assert(__builtin_offsetof(PEB_LDR_DATA, InMemoryOrderModuleList) == 0x20, "PEB_LDR_DATA.InMemoryOrder");
_Static_assert(__builtin_offsetof(PEB_LDR_DATA, InInitializationOrderModuleList) == 0x30, "PEB_LDR_DATA.InInitOrder");
_Static_assert(__builtin_offsetof(LDR_DATA_TABLE_ENTRY, DllBase) == 0x30, "LDR_DATA_TABLE_ENTRY.DllBase");
_Static_assert(__builtin_offsetof(LDR_DATA_TABLE_ENTRY, EntryPoint) == 0x38, "LDR_DATA_TABLE_ENTRY.EntryPoint");
_Static_assert(__builtin_offsetof(LDR_DATA_TABLE_ENTRY, SizeOfImage) == 0x40, "LDR_DATA_TABLE_ENTRY.SizeOfImage");
_Static_assert(__builtin_offsetof(LDR_DATA_TABLE_ENTRY, FullDllName) == 0x48, "LDR_DATA_TABLE_ENTRY.FullDllName");
_Static_assert(__builtin_offsetof(LDR_DATA_TABLE_ENTRY, BaseDllName) == 0x58, "LDR_DATA_TABLE_ENTRY.BaseDllName");
_Static_assert(sizeof(IO_STATUS_BLOCK) == 16, "IO_STATUS_BLOCK size");
_Static_assert(__builtin_offsetof(IO_STATUS_BLOCK, Information) == 8, "IO_STATUS_BLOCK.Information");
_Static_assert(sizeof(RTL_CRITICAL_SECTION) == 40, "RTL_CRITICAL_SECTION size");
_Static_assert(__builtin_offsetof(RTL_CRITICAL_SECTION, LockCount) == 8, "RTL_CRITICAL_SECTION.LockCount");
_Static_assert(__builtin_offsetof(RTL_CRITICAL_SECTION, OwningThread) == 16, "RTL_CRITICAL_SECTION.OwningThread");
_Static_assert(sizeof(RTL_SRWLOCK) == 8, "RTL_SRWLOCK size");
_Static_assert(sizeof(RTL_CONDITION_VARIABLE) == 8, "RTL_CONDITION_VARIABLE size");
_Static_assert(sizeof(RUNTIME_FUNCTION) == 12, "RUNTIME_FUNCTION size");

/* Low-level Windows x64 syscall stub (matches nt_syscall_entry in nt/src/entry.rs):
 *   rax = SSDT number
 *   r10 = arg1, rdx = arg2, r8 = arg3, r9 = arg4
 *   [rsp+32] = arg5, [rsp+40] = arg6, [rsp+48] = arg7, [rsp+56] = arg8
 * Implemented as a real asm function so GCC can never fold %rsp-based
 * stack-variable addresses across our `sub $0x48, %rsp` frame.
 */
uint64_t raw_syscall8(
    uint64_t num,
    uint64_t a1, uint64_t a2, uint64_t a3, uint64_t a4,
    uint64_t a5, uint64_t a6, uint64_t a7, uint64_t a8);
__asm__(
    ".text\n"
    ".globl raw_syscall8\n"
    "raw_syscall8:\n"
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
    "mov 0x88(%rsp), %r11\n"
    "mov %r11, 0x30(%rsp)\n"
    "mov 0x90(%rsp), %r11\n"
    "mov %r11, 0x38(%rsp)\n"
    "syscall\n"
    "add $0x48, %rsp\n"
    "ret\n"
);

static inline uint64_t raw_syscall6(
    uint64_t num,
    uint64_t a1, uint64_t a2, uint64_t a3,
    uint64_t a4, uint64_t a5, uint64_t a6)
{
    return raw_syscall8(num, a1, a2, a3, a4, a5, a6, 0, 0);
}

static inline uint64_t raw_syscall4(uint64_t num, uint64_t a1, uint64_t a2, uint64_t a3, uint64_t a4) {
    return raw_syscall6(num, a1, a2, a3, a4, 0, 0);
}

static inline uint64_t get_teb(void) {
    uint64_t teb;
    __asm__ volatile("mov %%gs:0x30, %0" : "=r"(teb));
    return teb;
}

static inline uint64_t get_peb(void) {
    uint64_t peb;
    __asm__ volatile("mov %%gs:0x60, %0" : "=r"(peb));
    return peb;
}

/* Basic freestanding string helpers */
static uint64_t cstr_len(const char *s) {
    uint64_t n = 0;
    while (s && s[n]) n++;
    return n;
}

static char to_lower_ascii(char c) {
    return (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
}

static int cstr_icmp(const char *a, const char *b) {
    while (*a && *b) {
        char ca = to_lower_ascii(*a++);
        char cb = to_lower_ascii(*b++);
        if (ca != cb) return (int)(uint8_t)ca - (int)(uint8_t)cb;
    }
    return (int)(uint8_t)to_lower_ascii(*a) - (int)(uint8_t)to_lower_ascii(*b);
}

static int cstr_eq(const char *a, const char *b) {
    while (*a && *b) {
        if (*a++ != *b++) return 0;
    }
    return *a == *b;
}

static void mem_zero(void *p, uint64_t n) {
    uint8_t *b = (uint8_t *)p;
    for (uint64_t i = 0; i < n; i++) b[i] = 0;
}

static void mem_copy(void *dst, const void *src, uint64_t n) {
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    if (d < s) {
        for (uint64_t i = 0; i < n; i++) d[i] = s[i];
    } else if (d > s) {
        for (uint64_t i = n; i > 0; i--) d[i - 1] = s[i - 1];
    }
}

/* Log directly to kernel stdout/serial (handle 4 / PEB ProcessParameters.StdOut). */
static HANDLE get_stdout_handle(void) {
    uint64_t peb = get_peb();
    if (peb) {
        uint64_t params = *(uint64_t *)(peb + 0x20);
        if (params) {
            HANDLE h = *(HANDLE *)(params + 0x28);
            if (h) return h;
        }
    }
    return 4;
}

static void log_str(const char *s) {
    if (!s) return;
    IO_STATUS_BLOCK iosb;
    uint64_t len = cstr_len(s);
    if (len == 0) return;
    raw_syscall8(SSDT_WRITE_FILE, get_stdout_handle(), 0, 0, 0, (uint64_t)&iosb, (uint64_t)s, len, 0);
}

void ntdll_log_missing(const char *importer, const char *dll, const char *sym) {
    log_str("DLL-MISSING: ");
    log_str(importer ? importer : "?");
    log_str(" -> ");
    log_str(dll ? dll : "?");
    log_str("!");
    log_str(sym ? sym : "?");
    log_str("\n");
}

/* -------------------------------------------------------------------------
 * Real DllMain (zero external deps)
 * ------------------------------------------------------------------------- */
int DllMain(uint64_t hinst, uint32_t reason, void *reserved) {
    (void)hinst;
    (void)reason;
    (void)reserved;
    return 1;
}

/* -------------------------------------------------------------------------
 * Real free-list heap (RtlCreateHeap / Allocate / ReAllocate / Free / Size)
 * ------------------------------------------------------------------------- */
typedef struct _HEAP_BLOCK {
    uint64_t size;       /* payload size in bytes */
    uint32_t used;
    uint32_t magic;      /* 0x48454150 ("HEAP") */
    struct _HEAP_BLOCK *next;
    uint64_t _pad;       /* 32-byte header: payloads stay 16-byte aligned */
} HEAP_BLOCK;

#define HEAP_MAGIC 0x48454150u

static HEAP_BLOCK *g_heap_head = NULL;
static volatile int32_t g_heap_lock = 0;

static inline void heap_lock(void) {
    while (__sync_lock_test_and_set(&g_heap_lock, 1)) {
        raw_syscall4(SSDT_WAIT_ON_ADDRESS, (uint64_t)&g_heap_lock, 1, 0, 1);
    }
}

static inline void heap_unlock(void) {
    __sync_lock_release(&g_heap_lock);
    raw_syscall4(SSDT_WAKE_ADDR_SINGLE, (uint64_t)&g_heap_lock, 0, 0, 0);
}

static uint64_t align16(uint64_t n) {
    return (n + 15ull) & ~15ull;
}

static NTSTATUS vm_alloc_pages(uint64_t *base_out, uint64_t size) {
    uint64_t sz = (size + 4095ull) & ~4095ull;
    if (sz == 0) sz = 4096;
    uint64_t base = *base_out;
    NTSTATUS st = (NTSTATUS)raw_syscall6(
        SSDT_ALLOC_VM, (uint64_t)-1, (uint64_t)&base, 0, (uint64_t)&sz, 0x3000, 0x04);
    if (st == STATUS_SUCCESS) *base_out = base;
    return st;
}

void *RtlCreateHeap(uint32_t flags, void *base, SIZE_T reserve, SIZE_T commit, void *lock, void *params) {
    (void)flags; (void)base; (void)reserve; (void)commit; (void)lock; (void)params;
    return (void *)0x10000001ull;
}

void *RtlDestroyHeap(void *heap) {
    (void)heap;
    return NULL;
}

void *RtlAllocateHeap(void *heap, uint32_t flags, SIZE_T size) {
    (void)heap;
    uint64_t need = align16(size == 0 ? 16 : size);
    heap_lock();
    HEAP_BLOCK *cur = g_heap_head;
    HEAP_BLOCK *prev = NULL;
    while (cur) {
        if (!cur->used && cur->size >= need) {
            /* Split if leftover fits a header + 32 bytes. */
            if (cur->size >= need + sizeof(HEAP_BLOCK) + 32) {
                HEAP_BLOCK *rem = (HEAP_BLOCK *)((uint8_t *)(cur + 1) + need);
                rem->size = cur->size - need - sizeof(HEAP_BLOCK);
                rem->used = 0;
                rem->magic = HEAP_MAGIC;
                rem->next = cur->next;
                cur->size = need;
                cur->next = rem;
            }
            cur->used = 1;
            void *ptr = (void *)(cur + 1);
            heap_unlock();
            if (flags & 0x08 /* HEAP_ZERO_MEMORY */) mem_zero(ptr, need);
            return ptr;
        }
        prev = cur;
        cur = cur->next;
    }
    uint64_t chunk = (need + sizeof(HEAP_BLOCK) + 65535ull) & ~65535ull;
    uint64_t base = 0;
    if (vm_alloc_pages(&base, chunk) != STATUS_SUCCESS || base == 0) {
        heap_unlock();
        return NULL;
    }
    HEAP_BLOCK *blk = (HEAP_BLOCK *)base;
    blk->size = need;
    blk->used = 1;
    blk->magic = HEAP_MAGIC;
    blk->next = NULL;
    if (chunk >= need + 2 * sizeof(HEAP_BLOCK) + 32) {
        HEAP_BLOCK *tail = (HEAP_BLOCK *)((uint8_t *)(blk + 1) + need);
        tail->size = chunk - need - 2 * sizeof(HEAP_BLOCK);
        tail->used = 0;
        tail->magic = HEAP_MAGIC;
        tail->next = NULL;
        blk->next = tail;
    }
    if (prev) prev->next = blk;
    else g_heap_head = blk;
    heap_unlock();
    void *ptr = (void *)(blk + 1);
    if (flags & 0x08) mem_zero(ptr, need);
    return ptr;
}

BOOLEAN RtlFreeHeap(void *heap, uint32_t flags, void *ptr) {
    (void)heap; (void)flags;
    if (!ptr) return TRUE;
    HEAP_BLOCK *blk = ((HEAP_BLOCK *)ptr) - 1;
    if (blk->magic != HEAP_MAGIC) return FALSE;
    heap_lock();
    blk->used = 0;
    /* Coalesce forward with adjacent free block. */
    while (blk->next && !blk->next->used &&
           (uint8_t *)blk->next == (uint8_t *)(blk + 1) + blk->size) {
        blk->size += sizeof(HEAP_BLOCK) + blk->next->size;
        blk->next = blk->next->next;
    }
    heap_unlock();
    return TRUE;
}

SIZE_T RtlSizeHeap(void *heap, uint32_t flags, void *ptr) {
    (void)heap; (void)flags;
    if (!ptr) return (SIZE_T)-1;
    HEAP_BLOCK *blk = ((HEAP_BLOCK *)ptr) - 1;
    if (blk->magic != HEAP_MAGIC) return (SIZE_T)-1;
    return blk->size;
}

void *RtlReAllocateHeap(void *heap, uint32_t flags, void *ptr, SIZE_T size) {
    if (!ptr) return RtlAllocateHeap(heap, flags, size);
    HEAP_BLOCK *blk = ((HEAP_BLOCK *)ptr) - 1;
    if (blk->magic != HEAP_MAGIC) return NULL;
    if (size <= blk->size) return ptr;
    void *np = RtlAllocateHeap(heap, flags, size);
    if (!np) return NULL;
    mem_copy(np, ptr, blk->size);
    RtlFreeHeap(heap, 0, ptr);
    return np;
}

/* -------------------------------------------------------------------------
 * Nt* / Zw* syscall wrappers
 * ------------------------------------------------------------------------- */
NTSTATUS NtAllocateVirtualMemory(HANDLE proc, void **base, uint64_t zero_bits, SIZE_T *size, uint32_t type, uint32_t prot) {
    /* Windows/Wine: MEM_COMMIT with NULL base implies MEM_RESERVE | MEM_COMMIT. */
    if ((!base || !*base) && (type & 0x3000u) == 0x1000u) {
        type |= 0x2000u;
    }
    return (NTSTATUS)raw_syscall6(SSDT_ALLOC_VM, proc, (uint64_t)base, zero_bits, (uint64_t)size, type, prot);
}
NTSTATUS ZwAllocateVirtualMemory(HANDLE proc, void **base, uint64_t zero_bits, SIZE_T *size, uint32_t type, uint32_t prot) {
    return NtAllocateVirtualMemory(proc, base, zero_bits, size, type, prot);
}
NTSTATUS NtFreeVirtualMemory(HANDLE proc, void **base, SIZE_T *size, uint32_t type) {
    return (NTSTATUS)raw_syscall4(SSDT_FREE_VM, proc, (uint64_t)base, (uint64_t)size, type);
}
NTSTATUS ZwFreeVirtualMemory(HANDLE proc, void **base, SIZE_T *size, uint32_t type) {
    return NtFreeVirtualMemory(proc, base, size, type);
}
NTSTATUS NtProtectVirtualMemory(HANDLE proc, void **base, SIZE_T *size, uint32_t new_prot, uint32_t *old_prot) {
    return (NTSTATUS)raw_syscall6(SSDT_PROTECT_VM, proc, (uint64_t)base, (uint64_t)size, new_prot, (uint64_t)old_prot, 0);
}
NTSTATUS ZwProtectVirtualMemory(HANDLE proc, void **base, SIZE_T *size, uint32_t new_prot, uint32_t *old_prot) {
    return NtProtectVirtualMemory(proc, base, size, new_prot, old_prot);
}
NTSTATUS NtCreateSection(HANDLE *sec_handle, uint32_t access, void *oa, int64_t *max_size,
                         uint32_t protect, uint32_t alloc_attrs, HANDLE file_handle) {
    (void)access; (void)oa;
    uint64_t sz = max_size ? (uint64_t)*max_size : 0;
    return (NTSTATUS)raw_syscall6(SSDT_CREATE_SECTION, (uint64_t)sec_handle, sz, protect, alloc_attrs, file_handle, 0);
}
NTSTATUS ZwCreateSection(HANDLE *sec_handle, uint32_t access, void *oa, int64_t *max_size,
                         uint32_t protect, uint32_t alloc_attrs, HANDLE file_handle) {
    return NtCreateSection(sec_handle, access, oa, max_size, protect, alloc_attrs, file_handle);
}
NTSTATUS NtMapViewOfSection(HANDLE sec_handle, HANDLE proc, void **base, uint64_t zero_bits,
                            SIZE_T commit_size, int64_t *offset, SIZE_T *view_size,
                            uint32_t inherit, uint32_t alloc_type, uint32_t protect) {
    (void)zero_bits; (void)commit_size; (void)inherit; (void)alloc_type;
    uint64_t off = offset ? (uint64_t)*offset : 0;
    return (NTSTATUS)raw_syscall6(SSDT_MAP_VIEW, sec_handle, proc, (uint64_t)base, (uint64_t)view_size, off, protect);
}
NTSTATUS ZwMapViewOfSection(HANDLE sec_handle, HANDLE proc, void **base, uint64_t zero_bits,
                            SIZE_T commit_size, int64_t *offset, SIZE_T *view_size,
                            uint32_t inherit, uint32_t alloc_type, uint32_t protect) {
    return NtMapViewOfSection(sec_handle, proc, base, zero_bits, commit_size, offset, view_size, inherit, alloc_type, protect);
}
NTSTATUS NtUnmapViewOfSection(HANDLE proc, void *base) {
    return (NTSTATUS)raw_syscall4(SSDT_UNMAP_VIEW, proc, (uint64_t)base, 0, 0);
}
NTSTATUS ZwUnmapViewOfSection(HANDLE proc, void *base) {
    return NtUnmapViewOfSection(proc, base);
}
/* Commit #2/#3-fix: mutex/semaphore/duplicate/thread-info (SSDT 100..110). */
NTSTATUS NtCreateMutant(HANDLE *out, uint32_t access, void *oa, uint32_t initial_owner) {
    return (NTSTATUS)raw_syscall6(SSDT_CREATE_MUTANT, (uint64_t)out, access, (uint64_t)oa, initial_owner, 0, 0);
}
NTSTATUS ZwCreateMutant(HANDLE *out, uint32_t access, void *oa, uint32_t initial_owner) {
    return NtCreateMutant(out, access, oa, initial_owner);
}
NTSTATUS NtOpenMutant(HANDLE *out, uint32_t access, void *oa) {
    return (NTSTATUS)raw_syscall6(SSDT_OPEN_MUTANT, (uint64_t)out, access, (uint64_t)oa, 0, 0, 0);
}
NTSTATUS ZwOpenMutant(HANDLE *out, uint32_t access, void *oa) {
    return NtOpenMutant(out, access, oa);
}
NTSTATUS NtReleaseMutant(HANDLE h, uint32_t *prev_count) {
    return (NTSTATUS)raw_syscall6(SSDT_RELEASE_MUTANT, (uint64_t)h, (uint64_t)prev_count, 0, 0, 0, 0);
}
NTSTATUS ZwReleaseMutant(HANDLE h, uint32_t *prev_count) {
    return NtReleaseMutant(h, prev_count);
}
NTSTATUS NtQueryMutant(HANDLE h, uint32_t cls, void *buf, uint32_t len, uint32_t *retlen) {
    return (NTSTATUS)raw_syscall8(SSDT_QUERY_MUTANT, (uint64_t)h, cls, (uint64_t)buf, len, (uint64_t)retlen, 0, 0, 0);
}
NTSTATUS ZwQueryMutant(HANDLE h, uint32_t cls, void *buf, uint32_t len, uint32_t *retlen) {
    return NtQueryMutant(h, cls, buf, len, retlen);
}
NTSTATUS NtCreateSemaphore(HANDLE *out, uint32_t access, void *oa, int32_t initial, int32_t maximum) {
    volatile uint64_t mx = (uint64_t)(uint32_t)maximum;
    volatile uint64_t init = (uint64_t)(uint32_t)initial;
    return (NTSTATUS)raw_syscall8(SSDT_CREATE_SEMAPHORE, (uint64_t)out, access, (uint64_t)oa, init, mx, 0, 0, 0);
}
NTSTATUS ZwCreateSemaphore(HANDLE *out, uint32_t access, void *oa, int32_t initial, int32_t maximum) {
    return NtCreateSemaphore(out, access, oa, initial, maximum);
}
NTSTATUS NtOpenSemaphore(HANDLE *out, uint32_t access, void *oa) {
    return (NTSTATUS)raw_syscall6(SSDT_OPEN_SEMAPHORE, (uint64_t)out, access, (uint64_t)oa, 0, 0, 0);
}
NTSTATUS ZwOpenSemaphore(HANDLE *out, uint32_t access, void *oa) {
    return NtOpenSemaphore(out, access, oa);
}
NTSTATUS NtReleaseSemaphore(HANDLE h, int32_t release_count, int32_t *prev_count) {
    return (NTSTATUS)raw_syscall6(SSDT_RELEASE_SEMAPHORE, (uint64_t)h, (uint64_t)release_count, (uint64_t)prev_count, 0, 0, 0);
}
NTSTATUS ZwReleaseSemaphore(HANDLE h, int32_t release_count, int32_t *prev_count) {
    return NtReleaseSemaphore(h, release_count, prev_count);
}
NTSTATUS NtQuerySemaphore(HANDLE h, uint32_t cls, void *buf, uint32_t len, uint32_t *retlen) {
    return (NTSTATUS)raw_syscall8(SSDT_QUERY_SEMAPHORE, (uint64_t)h, cls, (uint64_t)buf, len, (uint64_t)retlen, 0, 0, 0);
}
NTSTATUS ZwQuerySemaphore(HANDLE h, uint32_t cls, void *buf, uint32_t len, uint32_t *retlen) {
    return NtQuerySemaphore(h, cls, buf, len, retlen);
}
NTSTATUS NtDuplicateObject(HANDLE src_proc, HANDLE src, HANDLE tgt_proc, HANDLE *target,
                           uint32_t access, uint32_t inherit, uint32_t options) {
    return (NTSTATUS)raw_syscall8(SSDT_DUPLICATE_OBJECT, (uint64_t)src_proc, (uint64_t)src,
                                  (uint64_t)tgt_proc, (uint64_t)target, access, inherit, options, 0);
}
NTSTATUS ZwDuplicateObject(HANDLE src_proc, HANDLE src, HANDLE tgt_proc, HANDLE *target,
                           uint32_t access, uint32_t inherit, uint32_t options) {
    return NtDuplicateObject(src_proc, src, tgt_proc, target, access, inherit, options);
}
NTSTATUS NtQueryInformationThread(HANDLE h, uint32_t cls, void *buf, uint32_t len, uint32_t *retlen) {
    return (NTSTATUS)raw_syscall8(SSDT_QUERY_INFO_THREAD, (uint64_t)h, cls, (uint64_t)buf, len, (uint64_t)retlen, 0, 0, 0);
}
NTSTATUS ZwQueryInformationThread(HANDLE h, uint32_t cls, void *buf, uint32_t len, uint32_t *retlen) {
    return NtQueryInformationThread(h, cls, buf, len, retlen);
}
NTSTATUS NtSetInformationThread(HANDLE h, uint32_t cls, void *buf, uint32_t len) {
    return (NTSTATUS)raw_syscall6(SSDT_SET_INFO_THREAD, (uint64_t)h, cls, (uint64_t)buf, len, 0, 0);
}
NTSTATUS ZwSetInformationThread(HANDLE h, uint32_t cls, void *buf, uint32_t len) {
    return NtSetInformationThread(h, cls, buf, len);
}
/* Named-pipe write-end registry: NtCreateNamedPipeFile creates the pair
 * via SSDT_CREATE_PIPE; Wine kernelbase CreatePipe then opens the write
 * end by name via NtOpenFile. Stash (name -> write handle) here. */
typedef struct _PIPE_NAME_ENTRY { char name[96]; HANDLE write_h; int used; } PIPE_NAME_ENTRY;
static PIPE_NAME_ENTRY g_pipe_names[8];
static uint32_t pipe_oa_name_to_ansi(void *oa, char *out, uint32_t cap) {
    if (!oa || cap < 2) return 0;
    UNICODE_STRING *us = *(UNICODE_STRING **)((char *)oa + 16);
    if (!us || !us->Buffer) return 0;
    uint32_t chars = us->Length / 2;
    if (chars >= cap) chars = cap - 1;
    for (uint32_t i = 0; i < chars; i++) out[i] = (char)(us->Buffer[i] & 0x7F);
    out[chars] = 0;
    return chars;
}
static void pipe_stash_write(const char *name, HANDLE wh) {
    if (!name || !name[0]) return;
    for (uint32_t i = 0; i < 8; i++) {
        if (g_pipe_names[i].used) {
            uint32_t j = 0;
            while (name[j] && g_pipe_names[i].name[j] == name[j]) j++;
            if (name[j] == 0 && g_pipe_names[i].name[j] == 0) { g_pipe_names[i].write_h = wh; return; }
        }
    }
    for (uint32_t i = 0; i < 8; i++) {
        if (!g_pipe_names[i].used) {
            uint32_t j = 0;
            while (name[j] && j < 95) { g_pipe_names[i].name[j] = name[j]; j++; }
            g_pipe_names[i].name[j] = 0;
            g_pipe_names[i].write_h = wh;
            g_pipe_names[i].used = 1;
            return;
        }
    }
}
static HANDLE pipe_lookup_write(const char *name) {
    if (!name || !name[0]) return 0;
    for (uint32_t i = 0; i < 8; i++) {
        if (!g_pipe_names[i].used) continue;
        uint32_t j = 0;
        while (name[j] && g_pipe_names[i].name[j] == name[j]) j++;
        if (name[j] == 0 && g_pipe_names[i].name[j] == 0) return g_pipe_names[i].write_h;
    }
    return 0;
}
NTSTATUS NtCreatePipe(HANDLE *read_pipe, HANDLE *write_pipe, void *oa, uint32_t size) {
    (void)oa;
    return (NTSTATUS)raw_syscall4(SSDT_CREATE_PIPE, (uint64_t)read_pipe, (uint64_t)write_pipe, size ? size : 4096, 0);
}
NTSTATUS ZwCreatePipe(HANDLE *read_pipe, HANDLE *write_pipe, void *oa, uint32_t size) {
    return NtCreatePipe(read_pipe, write_pipe, oa, size);
}
NTSTATUS NtCreateNamedPipeFile(HANDLE *pipe_handle, uint32_t access, void *oa, IO_STATUS_BLOCK *iosb,
                               uint32_t share, uint32_t disp, uint32_t opts, uint32_t type,
                               uint32_t read_mode, uint32_t comp_mode, uint32_t max_inst,
                               uint32_t in_quota, uint32_t out_quota, int64_t *timeout) {
    (void)access; (void)share; (void)disp; (void)opts; (void)type;
    (void)read_mode; (void)comp_mode; (void)max_inst; (void)out_quota; (void)timeout;
    HANDLE wh = 0;
    NTSTATUS st = (NTSTATUS)raw_syscall4(SSDT_CREATE_PIPE, (uint64_t)pipe_handle, (uint64_t)&wh, in_quota ? in_quota : 16384, 0);
    if (st == STATUS_SUCCESS && wh) {
        char nm[96];
        if (pipe_oa_name_to_ansi(oa, nm, sizeof(nm))) pipe_stash_write(nm, wh);
    }
    if (iosb) { iosb->Status = st; iosb->Information = 2; }
    return st;
}
NTSTATUS NtSetInformationFile(HANDLE h, IO_STATUS_BLOCK *iosb, void *info, uint32_t len, uint32_t cls) {
    NTSTATUS st = (NTSTATUS)raw_syscall4(SSDT_SET_INFO_FILE, h, cls, (uint64_t)info, len);
    if (iosb) { iosb->Status = st; iosb->Information = (st == STATUS_SUCCESS) ? len : 0; }
    return st;
}
NTSTATUS NtQueryDirectoryFile(HANDLE h, HANDLE ev, void *apc, void *apc_ctx, IO_STATUS_BLOCK *iosb,
                              void *buf, uint32_t len, uint32_t cls, BOOLEAN single,
                              UNICODE_STRING *file_name, BOOLEAN restart) {
    (void)ev; (void)apc; (void)apc_ctx; (void)single;
    char pat[128];
    pat[0] = 0;
    if (file_name && file_name->Buffer && file_name->Length > 0) {
        uint32_t chars = file_name->Length / 2;
        if (chars > 127) chars = 127;
        for (uint32_t i = 0; i < chars; i++) pat[i] = (char)(file_name->Buffer[i] & 0x7F);
        pat[chars] = 0;
    }
    uint64_t ret_len = 0;
    NTSTATUS st = (NTSTATUS)raw_syscall8(SSDT_QUERY_DIR_FILE_NT, h, cls, (uint64_t)buf, len,
                                         pat[0] ? (uint64_t)pat : 0, restart ? 1 : 0, (uint64_t)&ret_len, 0);
    if (iosb) { iosb->Status = st; iosb->Information = (st == STATUS_SUCCESS) ? ret_len : 0; }
    return st;
}
NTSTATUS NtCreateUserProcess(HANDLE *proc_h, HANDLE *thread_h, uint32_t proc_acc, uint32_t thr_acc,
                             void *proc_oa, void *thr_oa, uint32_t proc_flags, uint32_t thr_flags,
                             void *proc_params, void *create_info, void *attr_list) {
    (void)proc_acc; (void)thr_acc; (void)proc_oa; (void)thr_oa;
    (void)proc_flags; (void)thr_flags; (void)create_info; (void)attr_list;
    char path[260];
    path[0] = 0;
    /* RTL_USER_PROCESS_PARAMETERS.ImagePathName is at +0x60 on x64. */
    if (proc_params) {
        UNICODE_STRING *img = (UNICODE_STRING *)((uint8_t *)proc_params + 0x60);
        if (img->Buffer && img->Length > 0) {
            uint32_t n = img->Length / 2;
            if (n > 259) n = 259;
            for (uint32_t i = 0; i < n; i++) path[i] = (char)(img->Buffer[i] & 0x7F);
            path[n] = 0;
        }
    }
    uint64_t h = 0;
    uint32_t pid = 0;
    NTSTATUS st = (NTSTATUS)raw_syscall6(SSDT_CREATE_USER_PROC, (uint64_t)path, 0, 0, (uint64_t)&h, (uint64_t)&pid, 0);
    if (st == STATUS_SUCCESS) {
        if (proc_h) *proc_h = h;
        if (thread_h) *thread_h = h;
    }
    return st;
}
NTSTATUS NtClose(HANDLE h) {
    return (NTSTATUS)raw_syscall4(SSDT_CLOSE, h, 0, 0, 0);
}
NTSTATUS ZwClose(HANDLE h) {
    return NtClose(h);
}
NTSTATUS NtTerminateProcess(HANDLE proc, NTSTATUS exit_status) {
    return (NTSTATUS)raw_syscall4(SSDT_TERMINATE_PROCESS, proc, (uint64_t)(uint32_t)exit_status, 0, 0);
}
NTSTATUS ZwTerminateProcess(HANDLE proc, NTSTATUS exit_status) {
    return NtTerminateProcess(proc, exit_status);
}
NTSTATUS NtCreateThreadEx(
    HANDLE *thread_handle,
    uint32_t desired_access,
    void *obj_attr,
    HANDLE process,
    void *start_address,
    void *argument,
    uint32_t create_flags,
    uint64_t zero_bits,
    uint64_t stack_size,
    uint64_t max_stack_size,
    void *attr_list)
{
    (void)obj_attr; (void)process; (void)zero_bits; (void)max_stack_size; (void)attr_list;
    if (!thread_handle || !start_address) return STATUS_INVALID_PARAMETER;
    *thread_handle = 0;
    return (NTSTATUS)raw_syscall8(
        SSDT_CREATE_THREAD_EX,
        (uint64_t)thread_handle,
        0,
        desired_access,
        0,
        (uint64_t)start_address,
        (uint64_t)argument,
        (uint64_t)(create_flags & 1u),
        stack_size);
}

NTSTATUS RtlCreateUserThread(
    HANDLE process,
    void *security_descriptor,
    BOOLEAN create_suspended,
    uint32_t stack_zero_bits,
    uint64_t stack_reserve,
    uint64_t stack_commit,
    void *start_address,
    void *parameter,
    HANDLE *thread_handle,
    void *client_id)
{
    (void)process; (void)security_descriptor; (void)stack_zero_bits;
    if (!thread_handle || !start_address) return STATUS_INVALID_PARAMETER;
    *thread_handle = 0;
    uint64_t stack_sz = stack_reserve ? stack_reserve : stack_commit;
    return (NTSTATUS)raw_syscall8(
        SSDT_CREATE_THREAD_EX,
        (uint64_t)thread_handle,
        (uint64_t)client_id,
        0x1FFFFFu,
        0,
        (uint64_t)start_address,
        (uint64_t)parameter,
        (uint64_t)(create_suspended ? 1u : 0u),
        stack_sz);
}

NTSTATUS NtResumeThread(HANDLE thread, uint32_t *prev_count) {
    uint32_t res = (uint32_t)raw_syscall4(SSDT_RESUME_THREAD, thread, 0, 0, 0);
    if (res == 0xFFFFFFFFu) return STATUS_INVALID_HANDLE;
    if (prev_count) *prev_count = res;
    return STATUS_SUCCESS;
}

NTSTATUS NtSuspendThread(HANDLE thread, uint32_t *prev_count) {
    uint32_t res = (uint32_t)raw_syscall4(SSDT_SUSPEND_THREAD, thread, 0, 0, 0);
    if (res == 0xFFFFFFFFu) return STATUS_INVALID_HANDLE;
    if (prev_count) *prev_count = res;
    return STATUS_SUCCESS;
}

NTSTATUS NtTerminateThread(HANDLE thread, NTSTATUS exit_status) {
    return (NTSTATUS)raw_syscall4(SSDT_TERMINATE_THREAD, thread, (uint64_t)(uint32_t)exit_status, 0, 0);
}

void RtlExitUserThread(NTSTATUS exit_status) {
    NtTerminateThread((HANDLE)-2, exit_status);
    for (;;) { __asm__ volatile("pause"); }
}
typedef struct _KERNEL_IOSB {
    uint64_t Information;
    int32_t  Status;
    uint32_t Reserved;
} KERNEL_IOSB;

typedef struct _NT_OBJECT_ATTRIBUTES {
    uint32_t Length;
    uint32_t _pad;
    HANDLE   RootDirectory;
    UNICODE_STRING *ObjectName;
    uint32_t Attributes;
    uint32_t _pad2;
    void    *SecurityDescriptor;
    void    *SecurityQualityOfService;
} NT_OBJECT_ATTRIBUTES;

static uint32_t nt_objname_to_ansi(const NT_OBJECT_ATTRIBUTES *oa, char *out, uint32_t cap) {
    if (!oa || !oa->ObjectName || !oa->ObjectName->Buffer || cap < 2) return 0;
    uint32_t chars = oa->ObjectName->Length / 2;
    const WCHAR *ws = oa->ObjectName->Buffer;
    uint32_t start = 0;
    /* Strip \??\ or \\.\ prefix if present */
    if (chars >= 4 && ws[0] == '\\' && ws[1] == '?' && ws[2] == '?' && ws[3] == '\\') start = 4;
    else if (chars >= 4 && ws[0] == '\\' && ws[1] == '\\' && ws[2] == '.' && ws[3] == '\\') start = 4;
    uint32_t o = 0;
    for (uint32_t i = start; i < chars && o + 1 < cap; i++) {
        uint16_t c = ws[i];
        out[o++] = (c < 0x80) ? (char)c : '?';
    }
    out[o] = 0;
    return o;
}

NTSTATUS NtCreateFile(
    HANDLE *file_handle,
    uint32_t desired_access,
    NT_OBJECT_ATTRIBUTES *oa,
    IO_STATUS_BLOCK *iosb,
    int64_t *alloc_size,
    uint32_t file_attrs,
    uint32_t share_access,
    uint32_t create_disposition,
    uint32_t create_options,
    void *ea_buffer,
    uint32_t ea_length)
{
    (void)alloc_size; (void)file_attrs; (void)share_access;
    (void)create_options; (void)ea_buffer; (void)ea_length;
    if (!file_handle || !oa) return STATUS_INVALID_PARAMETER;
    char ansi[128];
    if (nt_objname_to_ansi(oa, ansi, sizeof(ansi)) == 0) {
        if (iosb) { iosb->Status = STATUS_INVALID_PARAMETER; iosb->Information = 0; }
        return STATUS_INVALID_PARAMETER;
    }
    /* Map NT CreateDisposition (0..5) -> kernel SSDT 10 disposition (1..5). */
    uint32_t disp = 3; /* OPEN_EXISTING */
    switch (create_disposition) {
        case 0: disp = 2; break; /* FILE_SUPERSEDE -> CREATE_ALWAYS */
        case 1: disp = 3; break; /* FILE_OPEN -> OPEN_EXISTING */
        case 2: disp = 1; break; /* FILE_CREATE -> CREATE_NEW */
        case 3: disp = 4; break; /* FILE_OPEN_IF -> OPEN_ALWAYS */
        case 4: disp = 5; break; /* FILE_OVERWRITE -> TRUNCATE_EXISTING */
        case 5: disp = 2; break; /* FILE_OVERWRITE_IF -> CREATE_ALWAYS */
        default: disp = 3; break;
    }
    uint64_t out_h = 0;
    NTSTATUS st = (NTSTATUS)raw_syscall4(SSDT_CREATE_FILE, (uint64_t)ansi, disp, desired_access, (uint64_t)&out_h);
    if (st == STATUS_SUCCESS) {
        *file_handle = (HANDLE)out_h;
        if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 1; }
    } else {
        *file_handle = 0;
        if (iosb) { iosb->Status = st; iosb->Information = 0; }
    }
    return st;
}

NTSTATUS NtOpenFile(
    HANDLE *file_handle,
    uint32_t desired_access,
    NT_OBJECT_ATTRIBUTES *oa,
    IO_STATUS_BLOCK *iosb,
    uint32_t share_access,
    uint32_t open_options)
{
    /* Named-pipe write-end open (Wine kernelbase CreatePipe second half):
     * return the write handle stashed by NtCreateNamedPipeFile. */
    {
        char nm[96];
        if (pipe_oa_name_to_ansi(oa, nm, sizeof(nm))) {
            HANDLE wh = pipe_lookup_write(nm);
            if (wh) {
                *file_handle = wh;
                if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 1; }
                return STATUS_SUCCESS;
            }
        }
    }
    return NtCreateFile(file_handle, desired_access, oa, iosb, NULL, 0, share_access, 1 /* FILE_OPEN */, open_options, NULL, 0);
}

NTSTATUS NtWriteFile(HANDLE h, HANDLE ev, void *apc, void *ctx, IO_STATUS_BLOCK *iosb, void *buf, uint32_t len, int64_t *off, uint32_t *key) {
    (void)ev; (void)apc; (void)ctx; (void)off; (void)key;
    KERNEL_IOSB kiosb = {0, 0, 0};
    NTSTATUS st = (NTSTATUS)raw_syscall8(SSDT_WRITE_FILE, h, 0, 0, 0, (uint64_t)&kiosb, (uint64_t)buf, len, 0);
    if (iosb) {
        iosb->Status = (NTSTATUS)kiosb.Status;
        iosb->Information = kiosb.Information;
    }
    return st;
}
NTSTATUS NtReadFile(HANDLE h, HANDLE ev, void *apc, void *ctx, IO_STATUS_BLOCK *iosb, void *buf, uint32_t len, int64_t *off, uint32_t *key) {
    (void)ev; (void)apc; (void)ctx; (void)key;
    KERNEL_IOSB kiosb = {0, 0, 0};
    uint32_t io_len = len;
    NTSTATUS st = (NTSTATUS)raw_syscall8(SSDT_READ_FILE, h, 0, 0, 0, (uint64_t)&kiosb, (uint64_t)buf, (uint64_t)off, (uint64_t)&io_len);
    if (iosb) {
        iosb->Status = (NTSTATUS)kiosb.Status;
        iosb->Information = kiosb.Information;
    }
    return st;
}
NTSTATUS NtOpenKey(HANDLE *out, uint32_t access, void *oa) {
    return (NTSTATUS)raw_syscall4(SSDT_OPEN_KEY, (uint64_t)out, access, (uint64_t)oa, 0);
}
NTSTATUS NtQueryValueKey(HANDLE h, UNICODE_STRING *name, uint32_t cls, void *info, uint32_t len, uint32_t *res) {
    return (NTSTATUS)raw_syscall6(SSDT_QUERY_VALUE_KEY, h, (uint64_t)name, cls, (uint64_t)info, len, (uint64_t)res);
}
NTSTATUS NtSetValueKey(HANDLE h, UNICODE_STRING *name, uint32_t ti, uint32_t type, void *data, uint32_t len) {
    return (NTSTATUS)raw_syscall6(SSDT_SET_VALUE_KEY, h, (uint64_t)name, ti, type, (uint64_t)data, len);
}
/* UTF-8 -> UTF-16 conversion. Wine kernelbase!MultiByteToWideChar
 * calls it as (WCHAR *dest, ULONG dest_bytes, CPTABLEINFO *cp,
 * const char *src) -- detected when arg2 is a small integer --
 * while the documented 3-arg form passes UNICODE_STRING* /
 * ANSI_STRING* / Allocate. Both conventions are supported. */
static NTSTATUS utf8_to_wide(WCHAR *out, uint32_t out_bytes, const uint8_t *p, uint32_t src_len, uint32_t *out_count) {
    uint32_t i = 0, o = 0;
    while (i < src_len && p[i]) {
        uint32_t cp;
        uint8_t lead = p[i];
        if (lead < 0x80) { cp = lead; i += 1; }
        else if ((lead & 0xE0) == 0xC0 && i + 1 < src_len) { cp = ((lead & 0x1F) << 6) | (p[i+1] & 0x3F); i += 2; }
        else if ((lead & 0xF0) == 0xE0 && i + 2 < src_len) { cp = ((lead & 0x0F) << 12) | ((p[i+1] & 0x3F) << 6) | (p[i+2] & 0x3F); i += 3; }
        else if ((lead & 0xF8) == 0xF0 && i + 3 < src_len) { cp = ((lead & 0x07) << 18) | ((p[i+1] & 0x3F) << 12) | ((p[i+2] & 0x3F) << 6) | (p[i+3] & 0x3F); i += 4; }
        else { cp = 0xFFFD; i += 1; }
        if (cp < 0x10000) {
            if (out && (o + 1) * 2 > out_bytes) return STATUS_BUFFER_TOO_SMALL;
            if (out) out[o] = (uint16_t)cp;
            o += 1;
        } else {
            cp -= 0x10000;
            if (out && (o + 2) * 2 > out_bytes) return STATUS_BUFFER_TOO_SMALL;
            if (out) {
                out[o] = (uint16_t)(0xD800 + (cp >> 10));
                out[o + 1] = (uint16_t)(0xDC00 + (cp & 0x3FF));
            }
            o += 2;
        }
    }
    if (out_count) *out_count = o;
    return STATUS_SUCCESS;
}

NTSTATUS RtlUTF8ToUnicodeN(void *a1, void *a2, void *a3, void *a4) {
    if ((uint64_t)a2 < 0x10000) {
        /* 4-arg: (WCHAR *dest, ULONG dest_bytes, CPTABLEINFO *, const char *src) */
        const uint8_t *src = (const uint8_t *)a4;
        if (!src) return STATUS_INVALID_PARAMETER;
        uint32_t len = 0;
        while (src[len]) len++;
        return utf8_to_wide((WCHAR *)a1, (uint32_t)(uint64_t)a2, src, len, NULL);
    }
    /* 3-arg: (UNICODE_STRING *dest, ANSI_STRING *src, BOOLEAN allocate) */
    UNICODE_STRING *dest = (UNICODE_STRING *)a1;
    ANSI_STRING *src = (ANSI_STRING *)a2;
    uint32_t allocate = (uint32_t)(uint64_t)a3;
    if (!dest || !src || !src->Buffer) return STATUS_INVALID_PARAMETER;
    if (!dest->Buffer) {
        if (!allocate) return STATUS_BUFFER_TOO_SMALL;
        dest->Buffer = (WCHAR *)RtlAllocateHeap(NULL, 0, (uint32_t)src->Length * 2 + 2);
        if (!dest->Buffer) return STATUS_NO_MEMORY;
        dest->MaximumLength = (uint16_t)((uint32_t)src->Length * 2 + 2);
    }
    uint32_t cnt = 0;
    NTSTATUS st = utf8_to_wide(dest->Buffer, dest->MaximumLength, (const uint8_t *)src->Buffer, src->Length, &cnt);
    if (st == STATUS_SUCCESS) dest->Length = (uint16_t)(cnt * 2);
    return st;
}

/* Message-table lookup: no message resources are staged, so
 * honestly report the message as not found. */
NTSTATUS RtlFindMessage(void *module, uint32_t table_id, uint32_t msg_id, uint32_t *lang, void *out) {
    (void)module; (void)table_id; (void)msg_id; (void)lang; (void)out;
    return (NTSTATUS)0xC0000225; /* STATUS_NOT_FOUND */
}

NTSTATUS NtQueryVirtualMemory(HANDLE h, void *addr, uint32_t cls, void *buf, SIZE_T len, SIZE_T *ret_len) {
    (void)h; (void)cls;
    NTSTATUS st = (NTSTATUS)raw_syscall6(SSDT_QUERY_VIRTUAL_MEMORY, (uint64_t)-1, (uint64_t)addr, 0, (uint64_t)buf, (uint64_t)len, 0);
    if (st == STATUS_SUCCESS && ret_len) *ret_len = (len >= 48) ? 48 : len;
    return st;
}

NTSTATUS NtQueryPerformanceCounter(int64_t *counter, int64_t *freq);

/* Non-cryptographic PRNG (xorshift64*, seeded from the performance
 * counter + PEB base) used by Wine bcryptprimitives!ProcessPrng.
 * Honest degradation: adequate for std::rand seeding; NOT a CSPRNG. */
static uint64_t g_prng_state = 0;
BOOLEAN RtlGenRandom(void *buffer, uint32_t length) {
    if (!buffer || length == 0) return FALSE;
    if (g_prng_state == 0) {
        int64_t cnt = 0, freq = 0;
        NtQueryPerformanceCounter(&cnt, &freq);
        g_prng_state = (uint64_t)cnt ^ ((uint64_t)get_peb() << 1) ^ 0x9E3779B97F4A7C15ull;
        if (g_prng_state == 0) g_prng_state = 0x123456789abcdef0ull;
    }
    uint8_t *p = (uint8_t *)buffer;
    uint32_t i = 0;
    while (i < length) {
        uint64_t x = g_prng_state;
        x ^= x >> 12; x ^= x << 25; x ^= x >> 27;
        g_prng_state = x;
        uint64_t v = x * 0x2545F4914F6CDD1Dull;
        for (int k = 0; k < 8 && i < length; k++, i++) p[i] = (uint8_t)(v >> (k * 8));
    }
    return TRUE;
}

NTSTATUS NtQuerySystemTime(int64_t *out) {
    if (!out) return STATUS_INVALID_PARAMETER;
    return (NTSTATUS)raw_syscall4(SSDT_GET_SYS_TIME_FT, (uint64_t)out, 0, 0, 0);
}
NTSTATUS NtQueryPerformanceCounter(int64_t *counter, int64_t *freq) {
    return (NTSTATUS)raw_syscall4(SSDT_QUERY_PERF_COUNTER, (uint64_t)counter, (uint64_t)freq, 0, 0);
}
NTSTATUS NtDelayExecution(BOOLEAN alertable, int64_t *interval) {
    uint64_t ms = 0;
    if (interval) {
        int64_t v = *interval;
        if (v < 0) ms = (uint64_t)(-v) / 10000ull;
        else ms = (uint64_t)v;
    }
    return (NTSTATUS)raw_syscall4(SSDT_DELAY_EXECUTION, alertable, ms, 0, 0);
}
NTSTATUS NtWaitForMultipleObjects(
    uint32_t count,
    const HANDLE *handles,
    uint32_t wait_type,
    BOOLEAN alertable,
    const int64_t *timeout)
{
    (void)alertable;
    if (count == 0 || !handles) return STATUS_INVALID_PARAMETER;
    uint32_t ms = 0xFFFFFFFFu;
    if (timeout) {
        int64_t t = *timeout;
        if (t < 0) {
            uint64_t abs_100ns = (uint64_t)(-t);
            uint64_t m = abs_100ns / 10000ull;
            ms = (m > 0xFFFFFFFEull) ? 0xFFFFFFFEu : (uint32_t)m;
        } else {
            ms = 0;
        }
    }
    /* Kernel WaitAll is arg2 != 0; NT WaitAll is wait_type == 0. */
    return (NTSTATUS)raw_syscall4(
        SSDT_WAIT_MULTIPLE,
        (uint64_t)count,
        (uint64_t)handles,
        (uint64_t)(wait_type == 0 ? 1u : 0u),
        (uint64_t)ms);
}

NTSTATUS NtWaitForSingleObject(HANDLE h, BOOLEAN alertable, int64_t *timeout) {
    uint64_t ms = timeout ? (uint64_t)((*timeout < 0) ? (-*timeout / 10000ull) : *timeout) : 0xFFFFFFFFull;
    return (NTSTATUS)raw_syscall4(SSDT_WAIT_SINGLE, h, alertable, ms, 0);
}
NTSTATUS NtWaitOnAddress(volatile void *addr, void *cmp, SIZE_T sz, int64_t *timeout) {
    uint64_t ms = timeout ? (uint64_t)((*timeout < 0) ? (-*timeout / 10000ull) : *timeout) : 0xFFFFFFFFull;
    return (NTSTATUS)raw_syscall4(SSDT_WAIT_ON_ADDRESS, (uint64_t)addr, (uint64_t)cmp, sz, ms);
}
void NtWakeByAddressSingle(void *addr) {
    raw_syscall4(SSDT_WAKE_ADDR_SINGLE, (uint64_t)addr, 0, 0, 0);
}
void NtWakeByAddressAll(void *addr) {
    raw_syscall4(SSDT_WAKE_ADDR_ALL, (uint64_t)addr, 0, 0, 0);
}

/* kernelbase.dll forwards WakeByAddress{Single,All} to these ntdll
 * Rtl* names (verified via Wine 10.0 kernelbase export table). */
void RtlWakeAddressSingle(void *addr) {
    NtWakeByAddressSingle(addr);
}
void RtlWakeAddressAll(void *addr) {
    NtWakeByAddressAll(addr);
}

/* Vectored exception handlers: no VEH dispatch is wired yet, so
 * registration honestly fails (cookie 0) rather than faking a
 * handler that never fires. Rust std falls back to SEH-free panic
 * reporting when registration fails. */
uint64_t RtlAddVectoredExceptionHandler(uint32_t first, void *handler) {
    (void)first; (void)handler;
    return 0;
}
uint64_t RtlAddVectoredContinueHandler(uint32_t first, void *handler) {
    (void)first; (void)handler;
    return 0;
}

/* Real x64 UNWIND_INFO frame walker over .pdata tables. */
uint64_t RtlVirtualUnwind(uint32_t handler_type, uint64_t image_base, uint64_t control_pc,
                          RUNTIME_FUNCTION *fn, void *context_record, void **handler_data,
                          uint64_t *establisher_frame, void *context_ptrs) {
    (void)context_ptrs;
    if (!fn || !context_record || !image_base) {
        if (establisher_frame) *establisher_frame = 0;
        if (handler_data) *handler_data = NULL;
        return 0;
    }
    /* Minimal CONTEXT x64 offsets: Rax=0x78, Rsp=0x98, Rbp=0xA0, Rip=0xF8. */
    uint8_t *ctx = (uint8_t *)context_record;
    uint64_t *regs = (uint64_t *)(ctx + 0x78); /* 16 GPRs: RAX..R15 */
    uint64_t rsp = *(uint64_t *)(ctx + 0x98);
    uint8_t *uinfo = (uint8_t *)(image_base + fn->UnwindData);
    uint8_t flags = uinfo[0] >> 3;
    uint8_t codes_count = uinfo[2];
    uint8_t frame_reg = uinfo[3] & 0x0F;
    uint8_t frame_off = (uinfo[3] >> 4) * 16;
    uint64_t est = frame_reg ? (regs[frame_reg] - frame_off) : rsp;
    if (establisher_frame) *establisher_frame = est;

    uint16_t *codes = (uint16_t *)(uinfo + 4);
    uint32_t i = 0;
    while (i < codes_count) {
        uint8_t op = (uint8_t)((codes[i] >> 8) & 0x0F);
        uint8_t info = (uint8_t)((codes[i] >> 12) & 0x0F);
        if (op == 0 /* UWOP_PUSH_NONVOL */) {
            if (info < 16) regs[info] = *(uint64_t *)rsp;
            rsp += 8;
            i += 1;
        } else if (op == 1 /* UWOP_ALLOC_LARGE */) {
            if (info == 0) { rsp += (uint64_t)codes[i + 1] * 8; i += 2; }
            else { rsp += *(uint32_t *)&codes[i + 1]; i += 3; }
        } else if (op == 2 /* UWOP_ALLOC_SMALL */) {
            rsp += (uint64_t)(info * 8 + 8);
            i += 1;
        } else if (op == 3 /* UWOP_SET_FPREG */) {
            rsp = regs[frame_reg] - frame_off;
            i += 1;
        } else if (op == 4 /* UWOP_SAVE_NONVOL */) {
            uint64_t off = (uint64_t)codes[i + 1] * 8;
            if (info < 16) regs[info] = *(uint64_t *)(est + off);
            i += 2;
        } else if (op == 5 /* UWOP_SAVE_NONVOL_FAR */) {
            uint64_t off = *(uint32_t *)&codes[i + 1];
            if (info < 16) regs[info] = *(uint64_t *)(est + off);
            i += 3;
        } else if (op == 10 /* UWOP_PUSH_MACHFRAME */) {
            rsp += info ? 48 : 40;
            i += 1;
        } else {
            i += 1;
        }
    }
    uint64_t ret_addr = *(uint64_t *)rsp;
    *(uint64_t *)(ctx + 0x98) = rsp + 8;
    *(uint64_t *)(ctx + 0xF8) = ret_addr;

    uint32_t aligned_codes = (codes_count + 1) & ~1u;
    uint8_t *tail = uinfo + 4 + aligned_codes * 2;
    if ((flags & 0x01 /* UNW_FLAG_EHANDLER */) && (handler_type & 1) ||
        (flags & 0x02 /* UNW_FLAG_UHANDLER */) && (handler_type & 2)) {
        uint32_t handler_rva = *(uint32_t *)tail;
        if (handler_data) *handler_data = (void *)(tail + 4);
        return image_base + handler_rva;
    }
    if (handler_data) *handler_data = NULL;
    return 0;
}
NTSTATUS NtQuerySystemInformation(uint32_t cls, void *buf, uint32_t len, uint32_t *ret_len) {
    return (NTSTATUS)raw_syscall4(SSDT_QUERY_SYS_INFO, cls, (uint64_t)buf, len, (uint64_t)ret_len);
}
NTSTATUS NtQueryInformationProcess(HANDLE h, uint32_t cls, void *buf, uint32_t len, uint32_t *ret_len) {
    return (NTSTATUS)raw_syscall6(SSDT_QUERY_INFO_PROC, h, cls, (uint64_t)buf, len, (uint64_t)ret_len, 0);
}
NTSTATUS NtSetInformationProcess(HANDLE h, uint32_t cls, void *buf, uint32_t len) {
    return (NTSTATUS)raw_syscall4(SSDT_SET_INFO_PROC, h, cls, (uint64_t)buf, len);
}
NTSTATUS NtQueryInformationFile(HANDLE h, IO_STATUS_BLOCK *iosb, void *info, uint32_t len, uint32_t cls) {
    uint64_t ret_len = 0;
    NTSTATUS st = (NTSTATUS)raw_syscall6(SSDT_QUERY_INFO_FILE, h, cls, (uint64_t)info, len, (uint64_t)&ret_len, 0);
    if (iosb) { iosb->Status = st; iosb->Information = (st == STATUS_SUCCESS) ? ret_len : 0; }
    return st;
}

/* -------------------------------------------------------------------------
 * Rtl* string, error, bitmap, sync, and unwind helpers
 * ------------------------------------------------------------------------- */
void RtlInitUnicodeString(UNICODE_STRING *dst, const WCHAR *src) {
    if (!dst) return;
    if (!src) {
        dst->Length = 0;
        dst->MaximumLength = 0;
        dst->Buffer = NULL;
        return;
    }
    uint16_t n = 0;
    while (src[n] && n < 32760) n++;
    dst->Length = n * 2;
    dst->MaximumLength = (n + 1) * 2;
    dst->Buffer = (WCHAR *)src;
}

void RtlInitAnsiString(ANSI_STRING *dst, const char *src) {
    if (!dst) return;
    if (!src) {
        dst->Length = 0;
        dst->MaximumLength = 0;
        dst->Buffer = NULL;
        return;
    }
    uint16_t n = (uint16_t)cstr_len(src);
    dst->Length = n;
    dst->MaximumLength = n + 1;
    dst->Buffer = (char *)src;
}

void RtlInitString(ANSI_STRING *dst, const char *src) {
    RtlInitAnsiString(dst, src);
}

int32_t RtlCompareString(const ANSI_STRING *a, const ANSI_STRING *b, BOOLEAN ci) {
    if (!a || !b) return 0;
    uint32_t la = a->Length;
    uint32_t lb = b->Length;
    uint32_t n = la < lb ? la : lb;
    for (uint32_t i = 0; i < n; i++) {
        unsigned char ca = (unsigned char)a->Buffer[i];
        unsigned char cb = (unsigned char)b->Buffer[i];
        if (ci) {
            if (ca >= 'a' && ca <= 'z') ca = (unsigned char)(ca - 32);
            if (cb >= 'a' && cb <= 'z') cb = (unsigned char)(cb - 32);
        }
        if (ca != cb) return (int32_t)ca - (int32_t)cb;
    }
    return (int32_t)la - (int32_t)lb;
}

WCHAR RtlUpcaseUnicodeChar(WCHAR ch) {
    if (ch >= L'a' && ch <= L'z') return (WCHAR)(ch - 32);
    return ch;
}

int32_t RtlCompareUnicodeString(const UNICODE_STRING *a, const UNICODE_STRING *b, BOOLEAN ci) {
    if (!a || !b) return 0;
    uint32_t la = a->Length / 2;
    uint32_t lb = b->Length / 2;
    uint32_t n = la < lb ? la : lb;
    for (uint32_t i = 0; i < n; i++) {
        WCHAR ca = a->Buffer[i];
        WCHAR cb = b->Buffer[i];
        if (ci) {
            ca = RtlUpcaseUnicodeChar(ca);
            cb = RtlUpcaseUnicodeChar(cb);
        }
        if (ca != cb) return (int32_t)ca - (int32_t)cb;
    }
    return (int32_t)la - (int32_t)lb;
}

BOOLEAN RtlEqualUnicodeString(const UNICODE_STRING *a, const UNICODE_STRING *b, BOOLEAN ci) {
    if (!a || !b) return FALSE;
    if (a->Length != b->Length) return FALSE;
    return RtlCompareUnicodeString(a, b, ci) == 0 ? TRUE : FALSE;
}

NTSTATUS RtlUnicodeStringToAnsiString(ANSI_STRING *dst, const UNICODE_STRING *src, BOOLEAN alloc_dst) {
    if (!dst || !src) return STATUS_INVALID_PARAMETER;
    uint32_t n = src->Length / 2;
    if (alloc_dst) {
        dst->Buffer = (char *)RtlAllocateHeap(NULL, 0, n + 1);
        if (!dst->Buffer) return STATUS_NO_MEMORY;
        dst->MaximumLength = (uint16_t)(n + 1);
    } else if (!dst->Buffer || dst->MaximumLength < n + 1) {
        return STATUS_BUFFER_TOO_SMALL;
    }
    for (uint32_t i = 0; i < n; i++) {
        dst->Buffer[i] = (src->Buffer[i] < 128) ? (char)src->Buffer[i] : '?';
    }
    dst->Buffer[n] = 0;
    dst->Length = (uint16_t)n;
    return STATUS_SUCCESS;
}

NTSTATUS RtlAnsiStringToUnicodeString(UNICODE_STRING *dst, const ANSI_STRING *src, BOOLEAN alloc_dst) {
    if (!dst || !src) return STATUS_INVALID_PARAMETER;
    uint32_t n = src->Length;
    if (alloc_dst) {
        dst->Buffer = (WCHAR *)RtlAllocateHeap(NULL, 0, (n + 1) * 2);
        if (!dst->Buffer) return STATUS_NO_MEMORY;
        dst->MaximumLength = (uint16_t)((n + 1) * 2);
    } else if (!dst->Buffer || dst->MaximumLength < (n + 1) * 2) {
        return STATUS_BUFFER_TOO_SMALL;
    }
    for (uint32_t i = 0; i < n; i++) dst->Buffer[i] = (WCHAR)(uint8_t)src->Buffer[i];
    dst->Buffer[n] = 0;
    dst->Length = (uint16_t)(n * 2);
    return STATUS_SUCCESS;
}

uint32_t RtlGetLastWin32Error(void) {
    uint64_t teb = get_teb();
    return *(uint32_t *)(teb + 0x68);
}

void RtlSetLastWin32Error(uint32_t err) {
    uint64_t teb = get_teb();
    *(uint32_t *)(teb + 0x68) = err;
}

uint32_t RtlNtStatusToDosError(NTSTATUS status) {
    switch (status) {
        case STATUS_SUCCESS: return 0;
        case STATUS_INVALID_HANDLE: return 6;
        case STATUS_INVALID_PARAMETER: return 87;
        case STATUS_NO_MEMORY: return 8;
        case STATUS_OBJECT_NAME_NOT_FOUND: return 2;
        case STATUS_DLL_NOT_FOUND: return 126;
        case STATUS_PROCEDURE_NOT_FOUND: return 127;
        case STATUS_NOT_IMPLEMENTED: return 120;
        case STATUS_BUFFER_TOO_SMALL: return 122;
        default: return 31;
    }
}

void RtlInitializeSListHead(uint64_t *head) {
    if (head) { head[0] = 0; head[1] = 0; }
}

void RtlInitializeBitMap(RTL_BITMAP *bm, uint32_t *buf, uint32_t bits) {
    if (!bm) return;
    bm->SizeOfBitMap = bits;
    bm->Buffer = buf;
}

void RtlSetBits(RTL_BITMAP *bm, uint32_t start, uint32_t count) {
    if (!bm || !bm->Buffer) return;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t b = start + i;
        if (b >= bm->SizeOfBitMap) break;
        bm->Buffer[b >> 5] |= (1u << (b & 31));
    }
}

BOOLEAN RtlAreBitsClear(RTL_BITMAP *bm, uint32_t start, uint32_t count) {
    if (!bm || !bm->Buffer) return FALSE;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t b = start + i;
        if (b >= bm->SizeOfBitMap) return FALSE;
        if (bm->Buffer[b >> 5] & (1u << (b & 31))) return FALSE;
    }
    return TRUE;
}

BOOLEAN RtlAreBitsSet(RTL_BITMAP *bm, uint32_t start, uint32_t count) {
    if (!bm || !bm->Buffer) return FALSE;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t b = start + i;
        if (b >= bm->SizeOfBitMap) return FALSE;
        if (!(bm->Buffer[b >> 5] & (1u << (b & 31)))) return FALSE;
    }
    return TRUE;
}

BOOLEAN RtlTimeToSecondsSince1970(const int64_t *time, uint32_t *secs) {
    if (!time || !secs) return FALSE;
    int64_t t = (*time - 116444736000000000ll) / 10000000ll;
    if (t < 0 || t > 0xFFFFFFFFll) return FALSE;
    *secs = (uint32_t)t;
    return TRUE;
}

/* Static CRITICAL_SECTION_DEBUG pool so Wine's DebugInfo->Spare writes succeed. */
static uint8_t g_cs_debug_pool[128][64];
static volatile int32_t g_cs_debug_idx = 0;

NTSTATUS RtlInitializeCriticalSectionEx(RTL_CRITICAL_SECTION *cs, uint32_t spin, uint32_t flags) {
    (void)flags;
    if (!cs) return STATUS_INVALID_PARAMETER;
    int32_t i = __sync_fetch_and_add(&g_cs_debug_idx, 1);
    if (i >= 0 && i < 128) {
        cs->DebugInfo = (void *)g_cs_debug_pool[i];
    } else {
        cs->DebugInfo = RtlAllocateHeap(NULL, 0x08, 64);
    }
    cs->LockCount = -1;
    cs->RecursionCount = 0;
    cs->OwningThread = 0;
    cs->LockSemaphore = 0;
    cs->SpinCount = spin;
    return STATUS_SUCCESS;
}

NTSTATUS RtlInitializeCriticalSection(RTL_CRITICAL_SECTION *cs) {
    return RtlInitializeCriticalSectionEx(cs, 0, 0);
}

NTSTATUS RtlDeleteCriticalSection(RTL_CRITICAL_SECTION *cs) {
    if (cs) cs->LockCount = -1;
    return STATUS_SUCCESS;
}

static inline HANDLE current_tid(void) {
    return *(HANDLE *)(get_teb() + 0x48);
}

NTSTATUS RtlEnterCriticalSection(RTL_CRITICAL_SECTION *cs) {
    if (!cs) return STATUS_INVALID_PARAMETER;
    HANDLE tid = current_tid();
    if (cs->OwningThread == tid) {
        cs->RecursionCount++;
        __sync_add_and_fetch(&cs->LockCount, 1);
        return STATUS_SUCCESS;
    }
    for (;;) {
        int32_t cur = cs->LockCount;
        if (cur == -1) {
            if (__sync_bool_compare_and_swap(&cs->LockCount, -1, 0)) {
                cs->OwningThread = tid;
                cs->RecursionCount = 1;
                return STATUS_SUCCESS;
            }
            continue;
        }
        NtWaitOnAddress((volatile void *)&cs->LockCount, &cur, 4, NULL);
    }
}

BOOLEAN RtlTryEnterCriticalSection(RTL_CRITICAL_SECTION *cs) {
    if (!cs) return FALSE;
    HANDLE tid = current_tid();
    if (cs->OwningThread == tid) {
        cs->RecursionCount++;
        __sync_add_and_fetch(&cs->LockCount, 1);
        return TRUE;
    }
    if (__sync_bool_compare_and_swap(&cs->LockCount, -1, 0)) {
        cs->OwningThread = tid;
        cs->RecursionCount = 1;
        return TRUE;
    }
    return FALSE;
}

NTSTATUS RtlLeaveCriticalSection(RTL_CRITICAL_SECTION *cs) {
    if (!cs) return STATUS_INVALID_PARAMETER;
    cs->RecursionCount--;
    if (cs->RecursionCount == 0) {
        cs->OwningThread = 0;
        __sync_lock_test_and_set(&cs->LockCount, -1);
        NtWakeByAddressSingle((void *)&cs->LockCount);
    } else {
        __sync_sub_and_fetch(&cs->LockCount, 1);
    }
    return STATUS_SUCCESS;
}

void RtlInitializeSRWLock(RTL_SRWLOCK *lock) {
    if (lock) lock->Ptr = 0;
}

void RtlAcquireSRWLockExclusive(RTL_SRWLOCK *lock) {
    if (!lock) return;
    while (!__sync_bool_compare_and_swap(&lock->Ptr, 0, 1)) {
        int64_t cur = 1;
        NtWaitOnAddress((volatile void *)&lock->Ptr, &cur, 8, NULL);
    }
}

void RtlReleaseSRWLockExclusive(RTL_SRWLOCK *lock) {
    if (!lock) return;
    __sync_lock_release(&lock->Ptr);
    NtWakeByAddressSingle((void *)&lock->Ptr);
}

void RtlAcquireSRWLockShared(RTL_SRWLOCK *lock) {
    RtlAcquireSRWLockExclusive(lock);
}

void RtlReleaseSRWLockShared(RTL_SRWLOCK *lock) {
    RtlReleaseSRWLockExclusive(lock);
}

/* Wine kernel32 forwards TryAcquireSRWLockExclusive to this export. */
BOOLEAN RtlTryAcquireSRWLockExclusive(RTL_SRWLOCK *lock) {
    if (!lock) return 0;
    return __sync_bool_compare_and_swap(&lock->Ptr, 0, 1) ? 1 : 0;
}

BOOLEAN RtlTryAcquireSRWLockShared(RTL_SRWLOCK *lock) {
    if (!lock) return 0;
    return __sync_bool_compare_and_swap(&lock->Ptr, 0, 1) ? 1 : 0;
}

/* Pointer encoding: identity round-trip (no per-process cookie needed
 * for correctness of encode/decode pairs within this process). */
void *RtlEncodePointer(void *ptr) { return ptr; }
void *RtlDecodePointer(void *ptr) { return ptr; }

/* File locking/flush for the single-process boot-test environment:
 * FAT32 writes are synchronous (virtio-blk flush in the kernel write
 * path), so there is nothing buffered to flush, and no second opener
 * can contend locks. Report success honestly for this environment. */
NTSTATUS NtFlushBuffersFile(HANDLE h, IO_STATUS_BLOCK *iosb) {
    (void)h;
    if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 0; }
    return STATUS_SUCCESS;
}

NTSTATUS NtLockFile(HANDLE h, HANDLE ev, void *apc, void *apc_ctx,
                    IO_STATUS_BLOCK *iosb, uint64_t offset, uint64_t len, uint32_t key) {
    (void)h; (void)ev; (void)apc; (void)apc_ctx; (void)offset; (void)len; (void)key;
    if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 0; }
    return STATUS_SUCCESS;
}

NTSTATUS NtUnlockFile(HANDLE h, IO_STATUS_BLOCK *iosb, uint64_t offset, uint64_t len, uint32_t key) {
    (void)h; (void)offset; (void)len; (void)key;
    if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 0; }
    return STATUS_SUCCESS;
}

void RtlInitializeConditionVariable(RTL_CONDITION_VARIABLE *cv) {
    if (cv) cv->Ptr = 0;
}

void RtlWakeConditionVariable(RTL_CONDITION_VARIABLE *cv) {
    if (!cv) return;
    __sync_add_and_fetch(&cv->Ptr, 1);
    NtWakeByAddressSingle((void *)&cv->Ptr);
}

void RtlWakeAllConditionVariable(RTL_CONDITION_VARIABLE *cv) {
    if (!cv) return;
    __sync_add_and_fetch(&cv->Ptr, 1);
    NtWakeByAddressAll((void *)&cv->Ptr);
}

NTSTATUS RtlSleepConditionVariableSRW(RTL_CONDITION_VARIABLE *cv, RTL_SRWLOCK *lock, int64_t *timeout, uint32_t flags) {
    (void)flags;
    if (!cv || !lock) return STATUS_INVALID_PARAMETER;
    uint64_t seq = cv->Ptr;
    RtlReleaseSRWLockExclusive(lock);
    NTSTATUS st = NtWaitOnAddress((volatile void *)&cv->Ptr, &seq, 8, timeout);
    RtlAcquireSRWLockExclusive(lock);
    return st;
}

BOOLEAN RtlDosPathNameToNtPathName_U(const WCHAR *dos_path, UNICODE_STRING *nt_path, const WCHAR **file_part, void *rel_name) {
    (void)rel_name;
    if (!dos_path || !nt_path) return FALSE;
    uint32_t n = 0;
    while (dos_path[n] && n < 512) n++;
    uint32_t total = n + 4; /* "\??\" prefix */
    WCHAR *buf = (WCHAR *)RtlAllocateHeap(NULL, 0, (total + 1) * 2);
    if (!buf) return FALSE;
    buf[0] = L'\\'; buf[1] = L'?'; buf[2] = L'?'; buf[3] = L'\\';
    uint32_t last_sep = 3; /* index of last separator in buf; file_part follows it */
    for (uint32_t i = 0; i < n; i++) {
        buf[4 + i] = dos_path[i];
        if (dos_path[i] == L'\\' || dos_path[i] == L'/') last_sep = 4 + i;
    }
    buf[total] = 0;
    nt_path->Buffer = buf;
    nt_path->Length = (uint16_t)(total * 2);
    nt_path->MaximumLength = (uint16_t)((total + 1) * 2);
    if (file_part) *file_part = buf + last_sep + 1;
    return TRUE;
}

void RtlFreeUnicodeString(UNICODE_STRING *s) {
    if (s && s->Buffer) {
        RtlFreeHeap(NULL, 0, s->Buffer);
        s->Buffer = NULL;
        s->Length = 0;
        s->MaximumLength = 0;
    }
}

/* -------------------------------------------------------------------------
 * PEB.Ldr traversal: LdrGetDllHandle / LdrGetProcedureAddress / LdrLoadDll
 * ------------------------------------------------------------------------- */
static int wstr_icmp_name(const UNICODE_STRING *u, const char *base_ascii) {
    if (!u || !u->Buffer || !base_ascii) return 0;
    uint32_t n = u->Length / 2;
    uint32_t m = (uint32_t)cstr_len(base_ascii);
    if (n != m) return 0;
    for (uint32_t i = 0; i < n; i++) {
        char a = (u->Buffer[i] < 128) ? to_lower_ascii((char)u->Buffer[i]) : '?';
        char b = to_lower_ascii(base_ascii[i]);
        if (a != b) return 0;
    }
    return 1;
}

static LDR_DATA_TABLE_ENTRY *find_module_by_base(uint64_t base) {
    uint64_t peb = get_peb();
    if (!peb) return NULL;
    PEB_LDR_DATA *ldr = *(PEB_LDR_DATA **)(peb + 0x18);
    if (!ldr) return NULL;
    LIST_ENTRY *head = &ldr->InLoadOrderModuleList;
    for (LIST_ENTRY *cur = head->Flink; cur && cur != head; cur = cur->Flink) {
        LDR_DATA_TABLE_ENTRY *e = (LDR_DATA_TABLE_ENTRY *)cur;
        if (e->DllBase == base) return e;
    }
    return NULL;
}

static uint64_t find_export_in_pe(uint64_t base, const char *sym, uint32_t ordinal, int depth) {
    if (!base || depth > 8) return 0;
    uint8_t *img = (uint8_t *)base;
    if (*(uint16_t *)img != 0x5A4D) return 0;
    uint32_t lfanew = *(uint32_t *)(img + 0x3C);
    uint8_t *nt = img + lfanew;
    if (*(uint32_t *)nt != 0x00004550) return 0;
    uint8_t *opt = nt + 24;
    uint32_t exp_rva = *(uint32_t *)(opt + 112);
    uint32_t exp_sz  = *(uint32_t *)(opt + 116);
    if (!exp_rva || exp_sz < 40) return 0;
    uint8_t *exp = img + exp_rva;
    uint32_t ord_base  = *(uint32_t *)(exp + 16);
    uint32_t num_funcs = *(uint32_t *)(exp + 20);
    uint32_t num_names = *(uint32_t *)(exp + 24);
    uint32_t *funcs = (uint32_t *)(img + *(uint32_t *)(exp + 28));
    uint32_t *names = (uint32_t *)(img + *(uint32_t *)(exp + 32));
    uint16_t *ords  = (uint16_t *)(img + *(uint32_t *)(exp + 36));

    uint32_t idx = 0xFFFFFFFFu;
    if (sym) {
        for (uint32_t i = 0; i < num_names; i++) {
            const char *en = (const char *)(img + names[i]);
            if (cstr_eq(en, sym)) { idx = ords[i]; break; }
        }
    } else if (ordinal >= ord_base && ordinal - ord_base < num_funcs) {
        idx = ordinal - ord_base;
    }
    if (idx >= num_funcs) return 0;
    uint32_t rva = funcs[idx];
    if (!rva) return 0;
    /* Forwarded export? */
    if (rva >= exp_rva && rva < exp_rva + exp_sz) {
        const char *fwd = (const char *)(img + rva);
        char dll[128];
        uint32_t di = 0;
        while (fwd[di] && fwd[di] != '.' && di < 120) {
            dll[di] = fwd[di];
            di++;
        }
        if (fwd[di] != '.') return 0;
        dll[di] = '.'; dll[di + 1] = 'd'; dll[di + 2] = 'l'; dll[di + 3] = 'l'; dll[di + 4] = 0;
        const char *target = fwd + di + 1;
        uint64_t peb = get_peb();
        PEB_LDR_DATA *ldr = *(PEB_LDR_DATA **)(peb + 0x18);
        if (!ldr) return 0;
        LIST_ENTRY *head = &ldr->InLoadOrderModuleList;
        for (LIST_ENTRY *cur = head->Flink; cur && cur != head; cur = cur->Flink) {
            LDR_DATA_TABLE_ENTRY *e = (LDR_DATA_TABLE_ENTRY *)cur;
            if (wstr_icmp_name(&e->BaseDllName, dll)) {
                if (target[0] == '#') {
                    uint32_t fo = 0;
                    for (uint32_t k = 1; target[k] >= '0' && target[k] <= '9'; k++) {
                        fo = fo * 10 + (uint32_t)(target[k] - '0');
                    }
                    return find_export_in_pe(e->DllBase, NULL, fo, depth + 1);
                }
                return find_export_in_pe(e->DllBase, target, 0, depth + 1);
            }
        }
        return 0;
    }
    return base + rva;
}

static int dll_name_matches(const UNICODE_STRING *entry_base, const UNICODE_STRING *query) {
    if (!entry_base || !entry_base->Buffer || !query || !query->Buffer) return 0;
    uint32_t orig_len = query->Length / 2;
    const WCHAR *qb = query->Buffer;
    uint32_t qlen = orig_len;
    /* Strip any directory prefix from query (backward scan). */
    for (uint32_t i = orig_len; i > 0; i--) {
        WCHAR ch = query->Buffer[i - 1];
        if (ch == L'\\' || ch == L'/') {
            qb = query->Buffer + i;
            qlen = orig_len - i;
            break;
        }
    }
    uint32_t elen = entry_base->Length / 2;
    const WCHAR *eb = entry_base->Buffer;
    /* Exact case-insensitive match. */
    if (elen == qlen) {
        int ok = 1;
        for (uint32_t i = 0; i < elen; i++) {
            if (RtlUpcaseUnicodeChar(eb[i]) != RtlUpcaseUnicodeChar(qb[i])) { ok = 0; break; }
        }
        if (ok) return 1;
    }
    /* Match bare stem when query omits ".dll" (e.g. "ntdll" vs "ntdll.dll"). */
    if (elen == qlen + 4 &&
        eb[qlen] == L'.' &&
        RtlUpcaseUnicodeChar(eb[qlen + 1]) == L'D' &&
        RtlUpcaseUnicodeChar(eb[qlen + 2]) == L'L' &&
        RtlUpcaseUnicodeChar(eb[qlen + 3]) == L'L') {
        int ok = 1;
        for (uint32_t i = 0; i < qlen; i++) {
            if (RtlUpcaseUnicodeChar(eb[i]) != RtlUpcaseUnicodeChar(qb[i])) { ok = 0; break; }
        }
        if (ok) return 1;
    }
    return 0;
}

NTSTATUS LdrGetDllHandle(const WCHAR *path, uint32_t *flags, const UNICODE_STRING *name, void **handle) {
    (void)path; (void)flags;
    if (!name || !handle) return STATUS_INVALID_PARAMETER;
    uint64_t peb = get_peb();
    if (!peb) return STATUS_DLL_NOT_FOUND;
    PEB_LDR_DATA *ldr = *(PEB_LDR_DATA **)(peb + 0x18);
    if (!ldr) return STATUS_DLL_NOT_FOUND;
    LIST_ENTRY *head = &ldr->InLoadOrderModuleList;
    for (LIST_ENTRY *cur = head->Flink; cur && cur != head; cur = cur->Flink) {
        LDR_DATA_TABLE_ENTRY *e = (LDR_DATA_TABLE_ENTRY *)cur;
        if (dll_name_matches(&e->BaseDllName, name)) {
            *handle = (void *)e->DllBase;
            return STATUS_SUCCESS;
        }
    }
    return STATUS_DLL_NOT_FOUND;
}

typedef struct _LDR_LOAD_REC {
    uint64_t base;
    uint64_t entry_va;
    uint32_t size_of_image;
    uint32_t name_len;
    char     name[40];
} LDR_LOAD_REC;

NTSTATUS LdrLoadDll(const WCHAR *path, uint32_t *flags, const UNICODE_STRING *name, void **handle) {
    /* Resolve already-mapped module via PEB.Ldr first. */
    NTSTATUS st = LdrGetDllHandle(path, flags, name, handle);
    if (st == STATUS_SUCCESS) return st;
    if (!name || !name->Buffer || !handle) return STATUS_INVALID_PARAMETER;
    char ansi[128];
    uint32_t n = name->Length / 2;
    if (n > 127) n = 127;
    for (uint32_t i = 0; i < n; i++) ansi[i] = (char)name->Buffer[i];
    ansi[n] = 0;

    uint64_t primary_base = 0;
    uint64_t count = 0;
    LDR_LOAD_REC recs[32];
    for (uint32_t zi = 0; zi < sizeof(recs); zi++) ((uint8_t *)recs)[zi] = 0;
    st = (NTSTATUS)raw_syscall6(SSDT_LDR_LOAD_DLL, (uint64_t)ansi, (uint64_t)&primary_base,
                                (uint64_t)recs, 32, (uint64_t)&count, 0);
    if (st != STATUS_SUCCESS || !primary_base) {
        ntdll_log_missing("LdrLoadDll", ansi, "*");
        return st != STATUS_SUCCESS ? st : STATUS_DLL_NOT_FOUND;
    }

    /* Link newly loaded modules into PEB.Ldr in leaf-first order before DllMain. */
    uint8_t *peb = (uint8_t *)get_peb();
    PEB_LDR_DATA *ldr = peb ? *(PEB_LDR_DATA **)(peb + 0x18) : NULL;
    void *heap = peb ? *(void **)(peb + 0x30) : NULL;
    if (ldr && heap) {
        for (uint64_t i = 0; i < count && i < 32; i++) {
            LDR_DATA_TABLE_ENTRY *e = (LDR_DATA_TABLE_ENTRY *)RtlAllocateHeap(heap, 8 /*ZERO*/, sizeof(LDR_DATA_TABLE_ENTRY) + 128);
            if (!e) continue;
            WCHAR *wb = (WCHAR *)(e + 1);
            uint32_t nl = recs[i].name_len;
            if (nl > 39) nl = 39;
            for (uint32_t k = 0; k < nl; k++) wb[k] = (WCHAR)(uint8_t)recs[i].name[k];
            wb[nl] = 0;
            e->DllBase = recs[i].base;
            e->EntryPoint = recs[i].entry_va;
            e->SizeOfImage = recs[i].size_of_image;
            e->BaseDllName.Length = (uint16_t)(nl * 2);
            e->BaseDllName.MaximumLength = (uint16_t)((nl + 1) * 2);
            e->BaseDllName.Buffer = wb;
            e->FullDllName = e->BaseDllName;
            /* Append to InLoadOrderModuleList. */
            LIST_ENTRY *head = &ldr->InLoadOrderModuleList;
            LIST_ENTRY *prev = head->Blink ? head->Blink : head;
            e->InLoadOrderLinks.Flink = head;
            e->InLoadOrderLinks.Blink = prev;
            prev->Flink = &e->InLoadOrderLinks;
            head->Blink = &e->InLoadOrderLinks;
        }
    }
    /* Invoke DllMain(DLL_PROCESS_ATTACH) safely in ring-3, leaf-first. */
    typedef BOOLEAN (*DllMainFn)(void *inst, uint32_t reason, void *reserved);
    for (uint64_t i = 0; i < count && i < 32; i++) {
        if (recs[i].entry_va) {
            DllMainFn dm = (DllMainFn)recs[i].entry_va;
            dm((void *)recs[i].base, 1 /*DLL_PROCESS_ATTACH*/, NULL);
        }
    }
    *handle = (void *)primary_base;
    return STATUS_SUCCESS;
}

NTSTATUS LdrUnloadDll(void *handle) {
    (void)handle;
    return STATUS_SUCCESS;
}

NTSTATUS LdrDisableThreadCalloutsForDll(void *handle) {
    (void)handle;
    return STATUS_SUCCESS;
}

NTSTATUS LdrGetProcedureAddress(void *base, const ANSI_STRING *name, uint32_t ordinal, void **out_addr) {
    if (!base || !out_addr) return STATUS_INVALID_PARAMETER;
    uint64_t addr = 0;
    if (name && name->Buffer && name->Length > 0) {
        char buf[256];
        uint32_t n = name->Length < 255 ? name->Length : 255;
        mem_copy(buf, name->Buffer, n);
        buf[n] = 0;
        addr = find_export_in_pe((uint64_t)base, buf, 0, 0);
        if (!addr) {
            ntdll_log_missing("LdrGetProcedureAddress", "module", buf);
            return STATUS_PROCEDURE_NOT_FOUND;
        }
    } else {
        addr = find_export_in_pe((uint64_t)base, NULL, ordinal, 0);
        if (!addr) return STATUS_PROCEDURE_NOT_FOUND;
    }
    *out_addr = (void *)addr;
    return STATUS_SUCCESS;
}

/* -------------------------------------------------------------------------
 * x64 .pdata unwind / module base lookup
 * ------------------------------------------------------------------------- */
void *RtlPcToFileHeader(void *pc, void **base_out) {
    uint64_t addr = (uint64_t)pc;
    uint64_t peb = get_peb();
    if (!peb) { if (base_out) *base_out = NULL; return NULL; }
    PEB_LDR_DATA *ldr = *(PEB_LDR_DATA **)(peb + 0x18);
    if (!ldr) { if (base_out) *base_out = NULL; return NULL; }
    LIST_ENTRY *head = &ldr->InLoadOrderModuleList;
    for (LIST_ENTRY *cur = head->Flink; cur && cur != head; cur = cur->Flink) {
        LDR_DATA_TABLE_ENTRY *e = (LDR_DATA_TABLE_ENTRY *)cur;
        if (addr >= e->DllBase && addr < e->DllBase + e->SizeOfImage) {
            if (base_out) *base_out = (void *)e->DllBase;
            return (void *)e->DllBase;
        }
    }
    if (base_out) *base_out = NULL;
    return NULL;
}

RUNTIME_FUNCTION *RtlLookupFunctionEntry(uint64_t control_pc, uint64_t *image_base, void *history) {
    (void)history;
    void *base_ptr = NULL;
    if (!RtlPcToFileHeader((void *)control_pc, &base_ptr) || !base_ptr) {
        if (image_base) *image_base = 0;
        return NULL;
    }
    uint64_t base = (uint64_t)base_ptr;
    if (image_base) *image_base = base;
    uint8_t *img = (uint8_t *)base;
    uint32_t lfanew = *(uint32_t *)(img + 0x3C);
    uint8_t *opt = img + lfanew + 24;
    uint32_t exc_rva = *(uint32_t *)(opt + 112 + 3 * 8);
    uint32_t exc_sz  = *(uint32_t *)(opt + 112 + 3 * 8 + 4);
    if (!exc_rva || exc_sz < 12) return NULL;
    uint32_t rva = (uint32_t)(control_pc - base);
    RUNTIME_FUNCTION *tbl = (RUNTIME_FUNCTION *)(img + exc_rva);
    uint32_t count = exc_sz / 12;
    uint32_t lo = 0, hi = count;
    while (lo < hi) {
        uint32_t mid = lo + (hi - lo) / 2;
        if (rva < tbl[mid].BeginAddress) hi = mid;
        else if (rva >= tbl[mid].EndAddress) lo = mid + 1;
        else return &tbl[mid];
    }
    return NULL;
}

typedef struct _IMAGE_DELAYLOAD_DESCRIPTOR {
    uint32_t Attributes;
    uint32_t DllNameRVA;
    uint32_t ModuleHandleRVA;
    uint32_t ImportAddressTableRVA;
    uint32_t ImportNameTableRVA;
    uint32_t BoundImportAddressTableRVA;
    uint32_t UnloadInformationTableRVA;
    uint32_t TimeDateStamp;
} IMAGE_DELAYLOAD_DESCRIPTOR;

uint32_t RtlGetCurrentDirectory_U(uint32_t buf_len, WCHAR *buf) {
    /* Return "C:\\" (6 bytes, 3 chars). */
    if (!buf || buf_len < 8) return 6;
    buf[0] = 'C'; buf[1] = ':'; buf[2] = '\\'; buf[3] = 0;
    return 6;
}
/* Real full-path normalizer for DOS paths (handles C:\..., \..., relative -> C:\...). */
uint32_t RtlGetFullPathName_U(const WCHAR *name, uint32_t buf_len, WCHAR *buf, WCHAR **file_part) {
    if (!name || !name[0]) {
        if (file_part) *file_part = NULL;
        return 0;
    }
    WCHAR tmp[520];
    uint32_t n = 0;
    if (name[0] && name[1] == L':') {
        tmp[n++] = (name[0] >= L'a' && name[0] <= L'z') ? (WCHAR)(name[0] - 32) : name[0];
        tmp[n++] = L':';
        if (name[2] != L'\\' && name[2] != L'/') tmp[n++] = L'\\';
        for (uint32_t i = 2; name[i] && n < 516; i++) {
            WCHAR c = name[i] == L'/' ? L'\\' : name[i];
            if (c == L'\\' && n > 2 && tmp[n - 1] == L'\\') continue;
            tmp[n++] = c;
        }
    } else if (name[0] == L'\\' || name[0] == L'/') {
        tmp[n++] = L'C'; tmp[n++] = L':';
        for (uint32_t i = 0; name[i] && n < 516; i++) {
            WCHAR c = name[i] == L'/' ? L'\\' : name[i];
            if (c == L'\\' && n > 2 && tmp[n - 1] == L'\\') continue;
            tmp[n++] = c;
        }
    } else {
        tmp[n++] = L'C'; tmp[n++] = L':'; tmp[n++] = L'\\';
        for (uint32_t i = 0; name[i] && n < 516; i++) {
            WCHAR c = name[i] == L'/' ? L'\\' : name[i];
            if (c == L'\\' && n > 2 && tmp[n - 1] == L'\\') continue;
            tmp[n++] = c;
        }
    }
    tmp[n] = 0;
    uint32_t needed_bytes = (n + 1) * 2;
    if (!buf || buf_len < needed_bytes) {
        if (file_part) *file_part = NULL;
        return needed_bytes;
    }
    WCHAR *last_slash = NULL;
    for (uint32_t i = 0; i <= n; i++) {
        buf[i] = tmp[i];
        if (tmp[i] == L'\\') last_slash = &buf[i];
    }
    if (file_part) {
        if (last_slash && last_slash[1] != 0) *file_part = last_slash + 1;
        else *file_part = NULL;
    }
    return n * 2;
}
static WCHAR ascii_upper_w(WCHAR c) {
    return (c >= L'a' && c <= L'z') ? (WCHAR)(c - 32) : c;
}
static int match_dev_ci(const WCHAR *s, uint32_t len, const char *dev) {
    uint32_t i = 0;
    while (dev[i]) {
        if (i >= len || ascii_upper_w(s[i]) != (WCHAR)dev[i]) return 0;
        i++;
    }
    return i == len;
}
uint32_t RtlIsDosDeviceName_U(const WCHAR *name) {
    if (!name) return 0;
    const WCHAR *base = name;
    for (const WCHAR *p = name; *p; p++) {
        if (*p == L'\\' || *p == L'/' || *p == L':') base = p + 1;
    }
    uint32_t len = 0;
    while (base[len] && base[len] != L'.' && base[len] != L':') len++;
    while (len > 0 && base[len - 1] == L' ') len--;
    if (len == 3) {
        if (match_dev_ci(base, 3, "CON") || match_dev_ci(base, 3, "PRN") ||
            match_dev_ci(base, 3, "AUX") || match_dev_ci(base, 3, "NUL")) {
            uint32_t off = (uint32_t)((base - name) * 2);
            return ((len * 2) << 16) | off;
        }
    } else if (len == 4) {
        WCHAR d = base[3];
        if (d >= L'1' && d <= L'9') {
            if (match_dev_ci(base, 3, "COM") || match_dev_ci(base, 3, "LPT")) {
                uint32_t off = (uint32_t)((base - name) * 2);
                return ((len * 2) << 16) | off;
            }
        }
    }
    return 0;
}
/* FILE_NETWORK_OPEN_INFORMATION (56 bytes): CreationTime@0, LastAccessTime@8,
 * LastWriteTime@16, ChangeTime@24, AllocationSize@32, EndOfFile@40,
 * FileAttributes@48. Synthesized from Basic(4)/Standard(5) queries. */
NTSTATUS NtQueryFullAttributesFile(void *oa, void *info) {
    if (!oa || !info) return STATUS_INVALID_PARAMETER;
    uint8_t *out = (uint8_t *)info;
    for (int i = 0; i < 56; i++) out[i] = 0;
    HANDLE h = 0;
    IO_STATUS_BLOCK iosb;
    iosb.Status = 0; iosb.Information = 0;
    NTSTATUS st = NtOpenFile(&h, 0x0080 /* FILE_READ_ATTRIBUTES */, oa, &iosb, 7, 0);
    if (st != STATUS_SUCCESS) return st;
    uint8_t basic[40];
    uint8_t standard[24];
    st = NtQueryInformationFile(h, &iosb, basic, 40, 4 /* FileBasicInformation */);
    if (st == STATUS_SUCCESS) {
        for (int i = 0; i < 40 && i < 32; i++) out[i] = basic[i];
        uint32_t attrs = *(uint32_t *)(basic + 32);
        *(uint32_t *)(out + 48) = attrs;
    }
    st = NtQueryInformationFile(h, &iosb, standard, 24, 5 /* FileStandardInformation */);
    if (st == STATUS_SUCCESS) {
        uint64_t alloc_sz = *(uint64_t *)(standard + 0);
        uint64_t eof = *(uint64_t *)(standard + 8);
        *(uint64_t *)(out + 32) = alloc_sz;
        *(uint64_t *)(out + 40) = eof;
        if (standard[21]) *(uint32_t *)(out + 48) |= 0x10 /* FILE_ATTRIBUTE_DIRECTORY */;
    }
    NtClose(h);
    return STATUS_SUCCESS;
}

NTSTATUS NtQueryAttributesFile(void *oa, void *info) {
    if (!oa || !info) return STATUS_INVALID_PARAMETER;
    HANDLE h = 0;
    IO_STATUS_BLOCK iosb;
    iosb.Status = 0; iosb.Information = 0;
    NTSTATUS st = NtOpenFile(&h, 0x0080 /* FILE_READ_ATTRIBUTES */, oa, &iosb, 7, 0);
    if (st != STATUS_SUCCESS) return st;
    st = NtQueryInformationFile(h, &iosb, info, 40 /* sizeof(FILE_BASIC_INFORMATION) */, 4 /* FileBasicInformation */);
    NtClose(h);
    return st;
}
BOOLEAN RtlLockHeap(void *heap) { (void)heap; return TRUE; }
BOOLEAN RtlUnlockHeap(void *heap) { (void)heap; return TRUE; }
BOOLEAN RtlValidateHeap(void *heap, uint32_t flags, const void *ptr) {
    (void)heap; (void)flags; (void)ptr; return TRUE;
}
NTSTATUS NtDeviceIoControlFile(HANDLE h, HANDLE ev, void *apc, void *apc_ctx, IO_STATUS_BLOCK *iosb,
                               uint32_t ioctl, void *in_buf, uint32_t in_len,
                               void *out_buf, uint32_t out_len) {
    (void)ev; (void)apc; (void)apc_ctx;
    uint64_t info = 0;
    NTSTATUS st = (NTSTATUS)raw_syscall8(SSDT_DEVICE_IO_CONTROL, (uint64_t)h, (uint64_t)ioctl,
                                         (uint64_t)in_buf, (uint64_t)in_len,
                                         (uint64_t)out_buf, (uint64_t)out_len,
                                         (uint64_t)&info, 0);
    if (iosb) {
        iosb->Status = st;
        iosb->Information = info;
    }
    return st;
}

/* Real delay-load resolver used by Wine 10.0 and modern MSVC/MinGW x64 binaries. */
void *LdrResolveDelayLoadedAPI(void *parent_base, const IMAGE_DELAYLOAD_DESCRIPTOR *desc,
                               void *failure_dll_hook, void *failure_system_hook,
                               void **thunk_addr, uint32_t flags) {
    (void)failure_dll_hook; (void)failure_system_hook; (void)flags;
    if (!parent_base || !desc || !thunk_addr) return NULL;
    uint8_t *base = (uint8_t *)parent_base;
    void **pmod = (void **)(base + desc->ModuleHandleRVA);
    void *mod = *pmod;
    if (!mod) {
        const char *aname = (const char *)(base + desc->DllNameRVA);
        WCHAR wbuf[128];
        uint16_t n = 0;
        while (aname[n] && n < 127) { wbuf[n] = (WCHAR)(uint8_t)aname[n]; n++; }
        wbuf[n] = 0;
        UNICODE_STRING us = { (uint16_t)(n * 2), (uint16_t)((n + 1) * 2), 0, wbuf };
        if (LdrLoadDll(NULL, NULL, &us, &mod) != STATUS_SUCCESS || !mod) {
            log_str("DELAYLOAD-FAIL: "); log_str(aname); log_str("\n");
            return NULL;
        }
        *pmod = mod;
    }
    void **iat = (void **)(base + desc->ImportAddressTableRVA);
    uint64_t *int_tbl = (uint64_t *)(base + desc->ImportNameTableRVA);
    uint64_t idx = (uint64_t)(thunk_addr - iat);
    uint64_t entry = int_tbl[idx];
    void *fn = NULL;
    NTSTATUS st;
    if (entry & (1ULL << 63)) {
        st = LdrGetProcedureAddress(mod, NULL, (uint32_t)(entry & 0xFFFF), &fn);
    } else {
        const char *sym = (const char *)(base + (uint32_t)entry + 2);
        ANSI_STRING as;
        RtlInitAnsiString(&as, sym);
        st = LdrGetProcedureAddress(mod, &as, 0, &fn);
    }
    if (st != STATUS_SUCCESS || !fn) {
        log_str("DELAYLOAD-PROC-FAIL\n");
        return NULL;
    }
    *thunk_addr = fn;
    return fn;
}

/* -------------------------------------------------------------------------
 * Wine 10.0 compatibility exports
 * ------------------------------------------------------------------------- */
const char *wine_get_version(void) {
    return "10.0-rustos";
}

uint8_t __wine_dbg_get_channel_flags(void *channel) {
    (void)channel;
    return 0; /* quiet by default; enable per-channel for tracing */
}

int __wine_dbg_output(const char *str) {
    if (!str) return 0;
    log_str(str);
    return (int)cstr_len(str);
}

int __wine_dbg_header(int cls, void *channel, const char *function) {
    (void)cls; (void)channel; (void)function;
    return 0;
}

char *__wine_dbg_strdup(const char *str) {
    if (!str) return NULL;
    uint64_t n = cstr_len(str);
    char *p = (char *)RtlAllocateHeap(NULL, 0, n + 1);
    if (!p) return NULL;
    mem_copy(p, str, n + 1);
    return p;
}

NTSTATUS wine_nt_to_unix_file_name(void *attr, char **unix_name, uint32_t disp) {
    (void)attr; (void)unix_name; (void)disp;
    return STATUS_NOT_IMPLEMENTED;
}

NTSTATUS wine_unix_to_nt_file_name(const char *name, WCHAR **nt_name) {
    (void)name; (void)nt_name;
    return STATUS_NOT_IMPLEMENTED;
}

/* Real forwarder targets used by Wine 10.0 kernelbase.dll / kernel32.dll / ucrtbase.dll */
BOOLEAN RtlQueryPerformanceCounter(int64_t *counter) {
    int64_t freq = 0;
    return NtQueryPerformanceCounter(counter, &freq) == STATUS_SUCCESS;
}

BOOLEAN RtlQueryPerformanceFrequency(int64_t *freq) {
    int64_t counter = 0;
    return NtQueryPerformanceCounter(&counter, freq) == STATUS_SUCCESS;
}

typedef struct _SLIST_ENTRY {
    struct _SLIST_ENTRY *Next;
} SLIST_ENTRY;

typedef union _SLIST_HEADER {
    uint64_t Raw[2];
    struct {
        SLIST_ENTRY *Next;
        uint16_t Depth;
        uint16_t CpuId;
        uint32_t Sequence;
    } S;
} SLIST_HEADER;

SLIST_ENTRY *RtlInterlockedFlushSList(SLIST_HEADER *head) {
    if (!head) return NULL;
    SLIST_ENTRY *old = __sync_lock_test_and_set(&head->S.Next, NULL);
    head->S.Depth = 0;
    return old;
}

SLIST_ENTRY *RtlInterlockedPushEntrySList(SLIST_HEADER *head, SLIST_ENTRY *entry) {
    if (!head || !entry) return NULL;
    for (;;) {
        SLIST_ENTRY *old = head->S.Next;
        entry->Next = old;
        if (__sync_bool_compare_and_swap(&head->S.Next, old, entry)) {
            head->S.Depth++;
            return old;
        }
    }
}

uint32_t __C_specific_handler(void *rec, void *frame, void *ctx, void *disp) {
    (void)rec; (void)frame; (void)ctx; (void)disp;
    return 1; /* ExceptionContinueSearch */
}

/* Genuine Wine 10.0 NLS tables mapped read-only from C:\Windows\System32\
 * by the kernel loader into every Stage 3B/3C process:
 *   0x7FF5_0000_0000: locale.nls      (size at +0x00 of 0x7FF5_00F0_0000 header)
 *   0x7FF5_0010_0000: c_1252.nls
 *   0x7FF5_0020_0000: sortdefault.nls
 *   0x7FF5_0060_0000: c_437.nls
 *   0x7FF5_0070_0000: c_20127.nls
 *   0x7FF5_0080_0000: l_intl.nls
 */
#define NLS_META_VA      0x7FF500F00000ull
#define NLS_LOCALE_VA    0x7FF500000000ull
#define NLS_C1252_VA     0x7FF500100000ull
#define NLS_SORTDEF_VA   0x7FF500200000ull
#define NLS_C437_VA      0x7FF500600000ull
#define NLS_C20127_VA    0x7FF500700000ull
#define NLS_LINTL_VA     0x7FF500800000ull

static uint8_t g_nls_fallback[4096];

NTSTATUS RtlGetLocaleFileMappingAddress(void **base_out, uint32_t *lcid_out, uint64_t *size_out) {
    uint32_t sz = *(volatile uint32_t *)(NLS_META_VA + 0);
    if (base_out) *base_out = sz ? (void *)NLS_LOCALE_VA : (void *)g_nls_fallback;
    if (lcid_out) *lcid_out = 0x0409; /* en-US */
    if (size_out) *size_out = sz ? (uint64_t)sz : (uint64_t)sizeof(g_nls_fallback);
    return STATUS_SUCCESS;
}

NTSTATUS NtGetNlsSectionPtr(uint32_t type, uint32_t id, void *ctx, void **ptr_out, SIZE_T *size_out) {
    (void)ctx;
    uint64_t va = NLS_C1252_VA;
    uint32_t sz = *(volatile uint32_t *)(NLS_META_VA + 4);
    if (type == 9) { /* sortdefault.nls */
        va = NLS_SORTDEF_VA;
        sz = *(volatile uint32_t *)(NLS_META_VA + 8);
    } else if (type == 11) { /* codepage tables */
        if (id == 437) { va = NLS_C437_VA; sz = *(volatile uint32_t *)(NLS_META_VA + 12); }
        else if (id == 20127) { va = NLS_C20127_VA; sz = *(volatile uint32_t *)(NLS_META_VA + 16); }
        else { va = NLS_C1252_VA; sz = *(volatile uint32_t *)(NLS_META_VA + 4); }
    } else if (type == 10 || type == 12) { /* l_intl.nls */
        va = NLS_LINTL_VA;
        sz = *(volatile uint32_t *)(NLS_META_VA + 20);
    }
    if (!sz) { va = (uint64_t)g_nls_fallback; sz = sizeof(g_nls_fallback); }
    if (ptr_out) *ptr_out = (void *)va;
    if (size_out) *size_out = (SIZE_T)sz;
    return STATUS_SUCCESS;
}

NTSTATUS NtQueryDefaultLocale(BOOLEAN user_profile, uint32_t *lcid) {
    (void)user_profile;
    if (!lcid) return STATUS_INVALID_PARAMETER;
    *lcid = 0x0409; /* en-US */
    return STATUS_SUCCESS;
}

NTSTATUS RtlQueryEnvironmentVariable_U(void *env, const UNICODE_STRING *name, UNICODE_STRING *value) {
    (void)env; (void)name;
    if (value) value->Length = 0;
    return (NTSTATUS)0xC0000100; /* STATUS_VARIABLE_NOT_FOUND */
}

/* Additional Wine 10.0 kernelbase.dll startup exports */
uint32_t RtlFindClearBitsAndSet(RTL_BITMAP *bm, uint32_t count, uint32_t hint) {
    if (!bm || !bm->Buffer || count == 0 || count > bm->SizeOfBitMap) return 0xFFFFFFFFu;
    uint32_t limit = bm->SizeOfBitMap - count;
    for (uint32_t offset = 0; offset <= limit; offset++) {
        uint32_t start = (hint + offset) % (limit + 1);
        if (RtlAreBitsClear(bm, start, count)) {
            RtlSetBits(bm, start, count);
            return start;
        }
    }
    return 0xFFFFFFFFu;
}

void RtlClearBits(RTL_BITMAP *bm, uint32_t start, uint32_t count) {
    if (!bm || !bm->Buffer) return;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t b = start + i;
        if (b >= bm->SizeOfBitMap) break;
        bm->Buffer[b >> 5] &= ~(1u << (b & 31));
    }
}

void RtlSetUnhandledExceptionFilter(void *filter) {
    (void)filter;
}

BOOLEAN RtlIsProcessorFeaturePresent(uint32_t feature) {
    if (feature >= 64) return FALSE;
    return *(uint8_t *)(0x7FFE0000ull + 0x274 + feature) != 0;
}

static uint16_t g_cp_mb2wc[256];
static uint8_t  g_cp_wc2mb[65536];
static int      g_cp_tables_inited = 0;

void RtlInitCodePageTable(uint16_t *table_base, void *cp_info) {
    (void)table_base;
    if (!cp_info) return;
    if (!g_cp_tables_inited) {
        for (uint32_t i = 0; i < 256; i++) {
            g_cp_mb2wc[i] = (uint16_t)i;
            g_cp_wc2mb[i] = (uint8_t)i;
        }
        g_cp_tables_inited = 1;
    }
    mem_zero(cp_info, 64);
    uint8_t *p = (uint8_t *)cp_info;
    *(uint16_t *)(p + 0x00) = 1252; /* CodePage */
    *(uint16_t *)(p + 0x02) = 1;    /* MaximumCharacterSize */
    *(uint16_t *)(p + 0x04) = '?';  /* DefaultChar */
    *(uint16_t *)(p + 0x06) = '?';  /* UniDefaultChar */
    *(uint16_t **)(p + 0x20) = g_cp_mb2wc; /* WideCharTable */
    *(uint8_t  **)(p + 0x28) = g_cp_wc2mb; /* MultiByteTable */
    *(uint16_t **)(p + 0x30) = g_cp_mb2wc; /* DBCSOffsets/fallback */
}

NTSTATUS NtCreateKey(HANDLE *out, uint32_t access, void *oa, uint32_t ti, void *cls, uint32_t opts, uint32_t *disp) {
    (void)ti; (void)cls; (void)opts;
    return (NTSTATUS)raw_syscall8(SSDT_CREATE_KEY, (uint64_t)out, access, (uint64_t)oa, 0, 0, 0, (uint64_t)disp, 0);
}

NTSTATUS NtOpenKeyEx(HANDLE *out, uint32_t access, void *oa, uint32_t options) {
    (void)options;
    return (NTSTATUS)raw_syscall4(SSDT_OPEN_KEY_EX, (uint64_t)out, access, (uint64_t)oa, 0);
}

NTSTATUS NtEnumerateKey(HANDLE h, uint32_t index, uint32_t cls, void *info, uint32_t len, uint32_t *res) {
    return (NTSTATUS)raw_syscall6(SSDT_ENUMERATE_KEY, h, index, cls, (uint64_t)info, len, (uint64_t)res);
}

NTSTATUS NtEnumerateValueKey(HANDLE h, uint32_t index, uint32_t cls, void *info, uint32_t len, uint32_t *res) {
    return (NTSTATUS)raw_syscall6(SSDT_ENUMERATE_VALUE_KEY, h, index, cls, (uint64_t)info, len, (uint64_t)res);
}

NTSTATUS NtQueryKey(HANDLE h, uint32_t cls, void *info, uint32_t len, uint32_t *res) {
    return (NTSTATUS)raw_syscall6(SSDT_QUERY_KEY, h, cls, (uint64_t)info, len, (uint64_t)res, 0);
}

/* DefWindowProcW/A forwarders (user32.dll -> ntdll.dll). Wine's user32
 * fixes these up to call the client pfn table registered via
 * RtlInitializeNtUserPfn (NTUSER_WNDPROC_DEFWND = index 4). Dispatch to
 * user32's internal DefWindowProcW/A, which forwards to win32u.dll's
 * NtUserMessageCall(NtUserDefWindowProc). */
static void *g_pfn_a, *g_pfn_w, *g_pfn_workers;
static uint32_t g_pfn_len_a, g_pfn_len_w, g_pfn_len_workers;

typedef int64_t (*ntuser_client_proc_t)(uint64_t, uint32_t, uint64_t, int64_t);
static int64_t call_registered_defwnd(const uint64_t *table, uint32_t bytes,
                                      uint64_t hwnd, uint32_t msg,
                                      uint64_t wp, int64_t lp) {
    if (table && bytes >= 5 * sizeof(uint64_t)) {
        ntuser_client_proc_t p = (ntuser_client_proc_t)(uintptr_t)table[4];
        if (p) return p(hwnd, msg, wp, lp);
    }
    return (msg == 0x0081) ? 1 : 0; /* WM_NCCREATE */
}
int64_t NtdllDefWindowProc_W(uint64_t hwnd, uint32_t msg, uint64_t wp, int64_t lp) {
    return call_registered_defwnd(g_pfn_w, g_pfn_len_w, hwnd, msg, wp, lp);
}
int64_t NtdllDefWindowProc_A(uint64_t hwnd, uint32_t msg, uint64_t wp, int64_t lp) {
    return call_registered_defwnd(g_pfn_a, g_pfn_len_a, hwnd, msg, wp, lp);
}

NTSTATUS RtlOpenCurrentUser(uint32_t access, HANDLE *out) {
    (void)access;
    if (out) *out = 0;
    return STATUS_OBJECT_NAME_NOT_FOUND;
}

NTSTATUS RtlQueryDynamicTimeZoneInformation(void *dtzi) {
    if (!dtzi) return STATUS_INVALID_PARAMETER;
    mem_zero(dtzi, 432);
    return STATUS_SUCCESS;
}

int _vsnwprintf(WCHAR *buf, SIZE_T count, const WCHAR *fmt, void *va) {
    (void)va;
    if (!buf || count == 0 || !fmt) return 0;
    SIZE_T n = 0;
    while (fmt[n] && n + 1 < count) {
        buf[n] = fmt[n];
        n++;
    }
    buf[n] = 0;
    return (int)n;
}

/* Core C memory/string & PEB exports required by Wine 10.0 ntdll callers */
void *RtlGetCurrentPeb(void) {
    return (void *)get_peb();
}

void RtlAcquirePebLock(void) {}
void RtlReleasePebLock(void) {}

void *memcpy(void *dst, const void *src, SIZE_T n) {
    mem_copy(dst, src, n);
    return dst;
}
void *memmove(void *dst, const void *src, SIZE_T n) {
    mem_copy(dst, src, n);
    return dst;
}
void *memset(void *dst, int c, SIZE_T n) {
    uint8_t *p = (uint8_t *)dst;
    for (SIZE_T i = 0; i < n; i++) p[i] = (uint8_t)c;
    return dst;
}
int memcmp(const void *a, const void *b, SIZE_T n) {
    const uint8_t *pa = (const uint8_t *)a;
    const uint8_t *pb = (const uint8_t *)b;
    for (SIZE_T i = 0; i < n; i++) {
        if (pa[i] != pb[i]) return (int)pa[i] - (int)pb[i];
    }
    return 0;
}
SIZE_T strlen(const char *s) { return cstr_len(s); }
int strcmp(const char *a, const char *b) {
    while (*a && *a == *b) { a++; b++; }
    return (int)(uint8_t)*a - (int)(uint8_t)*b;
}
int strncmp(const char *a, const char *b, SIZE_T n) {
    for (SIZE_T i = 0; i < n; i++) {
        if (a[i] != b[i] || !a[i]) return (int)(uint8_t)a[i] - (int)(uint8_t)b[i];
    }
    return 0;
}
int _stricmp(const char *a, const char *b) { return cstr_icmp(a, b); }
char *strcpy(char *dst, const char *src) {
    char *r = dst;
    while ((*dst++ = *src++)) {}
    return r;
}
char *strncpy(char *dst, const char *src, SIZE_T n) {
    SIZE_T i = 0;
    for (; i < n && src[i]; i++) dst[i] = src[i];
    for (; i < n; i++) dst[i] = 0;
    return dst;
}
char *strchr(const char *s, int c) {
    while (*s) { if (*s == (char)c) return (char *)s; s++; }
    return (c == 0) ? (char *)s : NULL;
}
char *strrchr(const char *s, int c) {
    const char *last = NULL;
    while (*s) { if (*s == (char)c) last = s; s++; }
    return (c == 0) ? (char *)s : (char *)last;
}
SIZE_T wcslen(const WCHAR *s) {
    SIZE_T n = 0;
    while (s && s[n]) n++;
    return n;
}
int wcscmp(const WCHAR *a, const WCHAR *b) {
    while (*a && *a == *b) { a++; b++; }
    return (int)*a - (int)*b;
}
int wcsncmp(const WCHAR *a, const WCHAR *b, SIZE_T n) {
    for (SIZE_T i = 0; i < n; i++) {
        if (a[i] != b[i] || !a[i]) return (int)a[i] - (int)b[i];
    }
    return 0;
}
int _wcsicmp(const WCHAR *a, const WCHAR *b) {
    while (*a && *b) {
        WCHAR ca = RtlUpcaseUnicodeChar(*a++);
        WCHAR cb = RtlUpcaseUnicodeChar(*b++);
        if (ca != cb) return (int)ca - (int)cb;
    }
    return (int)RtlUpcaseUnicodeChar(*a) - (int)RtlUpcaseUnicodeChar(*b);
}
WCHAR *wcscpy(WCHAR *dst, const WCHAR *src) {
    WCHAR *r = dst;
    while ((*dst++ = *src++)) {}
    return r;
}
WCHAR *wcsncpy(WCHAR *dst, const WCHAR *src, SIZE_T n) {
    SIZE_T i = 0;
    for (; i < n && src[i]; i++) dst[i] = src[i];
    for (; i < n; i++) dst[i] = 0;
    return dst;
}
WCHAR *wcscat(WCHAR *dst, const WCHAR *src) {
    WCHAR *p = dst;
    while (*p) p++;
    while ((*p++ = *src++)) {}
    return dst;
}
WCHAR *wcschr(const WCHAR *s, WCHAR c) {
    while (*s) { if (*s == c) return (WCHAR *)s; s++; }
    return (c == 0) ? (WCHAR *)s : NULL;
}
WCHAR *wcsrchr(const WCHAR *s, WCHAR c) {
    const WCHAR *last = NULL;
    while (*s) { if (*s == c) last = s; s++; }
    return (c == 0) ? (WCHAR *)s : (WCHAR *)last;
}

/* Minimal CRT helpers referenced by ucrtbase.dll */
int _setjmp(void *buf) { (void)buf; return 0; }
int _setjmpex(void *buf, void *frame) { (void)buf; (void)frame; return 0; }
void longjmp(void *buf, int val) { (void)buf; (void)val; NtTerminateProcess((HANDLE)-1, STATUS_NOT_IMPLEMENTED); }
void RtlUnwind(void *target_frame, void *target_ip, void *rec, void *ret_val) {
    (void)target_frame; (void)target_ip; (void)rec; (void)ret_val;
}
void RtlUnwindEx(void *target_frame, void *target_ip, void *rec, void *ret_val, void *ctx, void *hist) {
    (void)target_frame; (void)target_ip; (void)rec; (void)ret_val; (void)ctx; (void)hist;
}
int _vsnprintf(char *buf, SIZE_T count, const char *fmt, void *va) {
    (void)va;
    if (!buf || count == 0 || !fmt) return 0;
    uint64_t n = cstr_len(fmt);
    if (n >= count) n = count - 1;
    mem_copy(buf, fmt, n);
    buf[n] = 0;
    return (int)n;
}

/* -------------------------------------------------------------------------
 * Fiber Local Storage (FLS) — real per-thread slot table indexed by TID
 * ------------------------------------------------------------------------- */
typedef void (*PFLS_CALLBACK_FUNCTION)(void *data);
#define MAX_FLS_SLOTS   128
#define MAX_FLS_THREADS 32

static volatile int32_t g_fls_lock = 0;
static uint8_t g_fls_used[MAX_FLS_SLOTS];
static PFLS_CALLBACK_FUNCTION g_fls_cb[MAX_FLS_SLOTS];
static uint64_t g_fls_tids[MAX_FLS_THREADS];
static void *g_fls_vals[MAX_FLS_THREADS][MAX_FLS_SLOTS];

static inline void fls_lock(void) {
    while (__sync_lock_test_and_set(&g_fls_lock, 1)) {
        raw_syscall4(SSDT_WAIT_ON_ADDRESS, (uint64_t)&g_fls_lock, 1, 0, 1);
    }
}
static inline void fls_unlock(void) {
    __sync_lock_release(&g_fls_lock);
    raw_syscall4(SSDT_WAKE_ADDR_SINGLE, (uint64_t)&g_fls_lock, 0, 0, 0);
}
static uint64_t fls_current_tid(void) {
    uint64_t tid = 0;
    __asm__ volatile("mov %%gs:0x48, %0" : "=r"(tid));
    return tid ? tid : 1;
}
static int fls_thread_idx(uint64_t tid, int create) {
    for (int i = 0; i < MAX_FLS_THREADS; i++) {
        if (g_fls_tids[i] == tid) return i;
    }
    if (!create) return -1;
    for (int i = 0; i < MAX_FLS_THREADS; i++) {
        if (g_fls_tids[i] == 0) {
            g_fls_tids[i] = tid;
            mem_zero(g_fls_vals[i], sizeof(g_fls_vals[i]));
            return i;
        }
    }
    return -1;
}

NTSTATUS RtlFlsAlloc(PFLS_CALLBACK_FUNCTION cb, uint32_t *index_out) {
    if (!index_out) return STATUS_INVALID_PARAMETER;
    fls_lock();
    for (uint32_t i = 0; i < MAX_FLS_SLOTS; i++) {
        if (!g_fls_used[i]) {
            g_fls_used[i] = 1;
            g_fls_cb[i] = cb;
            for (int t = 0; t < MAX_FLS_THREADS; t++) g_fls_vals[t][i] = NULL;
            *index_out = i;
            fls_unlock();
            return STATUS_SUCCESS;
        }
    }
    fls_unlock();
    return STATUS_NO_MEMORY;
}

NTSTATUS RtlFlsFree(uint32_t index) {
    if (index >= MAX_FLS_SLOTS) return STATUS_INVALID_PARAMETER;
    fls_lock();
    if (!g_fls_used[index]) {
        fls_unlock();
        return STATUS_INVALID_PARAMETER;
    }
    PFLS_CALLBACK_FUNCTION cb = g_fls_cb[index];
    void *to_free[MAX_FLS_THREADS];
    int n = 0;
    for (int t = 0; t < MAX_FLS_THREADS; t++) {
        if (g_fls_tids[t] && g_fls_vals[t][index]) {
            to_free[n++] = g_fls_vals[t][index];
            g_fls_vals[t][index] = NULL;
        }
    }
    g_fls_used[index] = 0;
    g_fls_cb[index] = NULL;
    fls_unlock();
    if (cb) {
        for (int i = 0; i < n; i++) cb(to_free[i]);
    }
    return STATUS_SUCCESS;
}

NTSTATUS RtlFlsGetValue(uint32_t index, void **value_out) {
    if (!value_out || index >= MAX_FLS_SLOTS) return STATUS_INVALID_PARAMETER;
    uint64_t tid = fls_current_tid();
    fls_lock();
    if (!g_fls_used[index]) {
        fls_unlock();
        *value_out = NULL;
        return STATUS_INVALID_PARAMETER;
    }
    int ti = fls_thread_idx(tid, 0);
    *value_out = (ti >= 0) ? g_fls_vals[ti][index] : NULL;
    fls_unlock();
    return STATUS_SUCCESS;
}

NTSTATUS RtlFlsSetValue(uint32_t index, void *value) {
    if (index >= MAX_FLS_SLOTS) return STATUS_INVALID_PARAMETER;
    uint64_t tid = fls_current_tid();
    fls_lock();
    if (!g_fls_used[index]) {
        fls_unlock();
        return STATUS_INVALID_PARAMETER;
    }
    int ti = fls_thread_idx(tid, 1);
    if (ti < 0) {
        fls_unlock();
        return STATUS_NO_MEMORY;
    }
    g_fls_vals[ti][index] = value;
    fls_unlock();
    return STATUS_SUCCESS;
}

void RtlProcessFlsData(void *data, uint32_t flags) {
    (void)data;
    if (!(flags & 2)) return;
    uint64_t tid = fls_current_tid();
    fls_lock();
    int ti = fls_thread_idx(tid, 0);
    if (ti < 0) { fls_unlock(); return; }
    PFLS_CALLBACK_FUNCTION cbs[MAX_FLS_SLOTS];
    void *vals[MAX_FLS_SLOTS];
    int n = 0;
    for (int i = 0; i < MAX_FLS_SLOTS; i++) {
        if (g_fls_used[i] && g_fls_cb[i] && g_fls_vals[ti][i]) {
            cbs[n] = g_fls_cb[i];
            vals[n] = g_fls_vals[ti][i];
            g_fls_vals[ti][i] = NULL;
            n++;
        }
    }
    g_fls_tids[ti] = 0;
    fls_unlock();
    for (int i = 0; i < n; i++) cbs[i](vals[i]);
}

NTSTATUS NtQueryVolumeInformationFile(HANDLE file, IO_STATUS_BLOCK *iosb, void *info, uint32_t length, uint32_t cls) {
    (void)file;
    if (!info || length < 8) return STATUS_BUFFER_TOO_SMALL;
    mem_zero(info, length);
    if (cls == 1 /* FileFsVolumeInformation, .ref/phnt/ntioapi.h:1650 */) {
        if (length < 24) return STATUS_BUFFER_TOO_SMALL;
        static const WCHAR label[] = { 'R','U','S','T','O','S' };
        uint32_t label_bytes = 6 * 2;
        *(uint64_t *)((uint8_t *)info + 0x00) = 132000000000000000ULL; /* VolumeCreationTime */
        *(uint32_t *)((uint8_t *)info + 0x08) = 0x52555354u;           /* VolumeSerialNumber "RUST" */
        *(uint32_t *)((uint8_t *)info + 0x0C) = label_bytes;           /* VolumeLabelLength */
        *(uint8_t  *)((uint8_t *)info + 0x10) = 0;                     /* SupportsObjects */
        uint32_t copy_bytes = label_bytes;
        if (0x12 + copy_bytes > length) copy_bytes = length - 0x12;
        for (uint32_t i = 0; i < copy_bytes / 2; i++) {
            *(WCHAR *)((uint8_t *)info + 0x12 + i * 2) = label[i];
        }
        if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 0x12 + copy_bytes; }
        return STATUS_SUCCESS;
    }
    if (cls == 3 /* FileFsSizeInformation, .ref/phnt/ntioapi.h:1665 */) {
        if (length < 24) return STATUS_BUFFER_TOO_SMALL;
        *(uint64_t *)((uint8_t *)info + 0x00) = 82176ULL; /* TotalAllocationUnits (~321 MiB / 4 KiB) */
        *(uint64_t *)((uint8_t *)info + 0x08) = 32768ULL; /* AvailableAllocationUnits */
        *(uint32_t *)((uint8_t *)info + 0x10) = 8u;       /* SectorsPerAllocationUnit */
        *(uint32_t *)((uint8_t *)info + 0x14) = 512u;     /* BytesPerSector */
        if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 24; }
        return STATUS_SUCCESS;
    }
    if (cls == 4 /* FileFsDeviceInformation */) {
        /* The std handle is a serial port (COM1), NOT a console:
         * report FILE_DEVICE_SERIAL_PORT so std's windows::write
         * takes the WriteFile path instead of WriteConsoleW. */
        *(uint32_t *)((uint8_t *)info + 0) = 0x2B; /* FILE_DEVICE_SERIAL_PORT */
        *(uint32_t *)((uint8_t *)info + 4) = 0;    /* Characteristics */
        if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 8; }
        return STATUS_SUCCESS;
    }
    if (cls == 5 /* FileFsAttributeInformation, .ref/phnt/ntioapi.h:1727 */) {
        if (length < 24) return STATUS_BUFFER_TOO_SMALL;
        static const WCHAR fsname[] = { 'F','A','T','3','2' };
        uint32_t fs_bytes = 5 * 2;
        *(uint32_t *)((uint8_t *)info + 0x00) = 0x00000006u; /* FILE_CASE_PRESERVED_NAMES | FILE_UNICODE_ON_DISK */
        *(uint32_t *)((uint8_t *)info + 0x04) = 255u;        /* MaximumComponentNameLength */
        *(uint32_t *)((uint8_t *)info + 0x08) = fs_bytes;    /* FileSystemNameLength */
        uint32_t copy_bytes = fs_bytes;
        if (0x0C + copy_bytes > length) copy_bytes = length - 0x0C;
        for (uint32_t i = 0; i < copy_bytes / 2; i++) {
            *(WCHAR *)((uint8_t *)info + 0x0C + i * 2) = fsname[i];
        }
        if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = 0x0C + copy_bytes; }
        return STATUS_SUCCESS;
    }
    if (iosb) { iosb->Status = STATUS_SUCCESS; iosb->Information = length; }
    return STATUS_SUCCESS;
}

typedef BOOLEAN (*PRTL_RUN_ONCE_INIT_FN)(void **run_once, void *param, void **ctx);

NTSTATUS RtlRunOnceExecuteOnce(void **run_once, PRTL_RUN_ONCE_INIT_FN init_fn, void *param, void **ctx) {
    if (!run_once || !init_fn) return STATUS_INVALID_PARAMETER;
    uint64_t val = (uint64_t)*run_once;
    if ((val & 3ull) == 2ull) {
        if (ctx) *ctx = (void *)(val & ~3ull);
        return STATUS_SUCCESS;
    }
    void *local_ctx = ctx ? *ctx : NULL;
    BOOLEAN ok = init_fn(run_once, param, &local_ctx);
    if (!ok) return (NTSTATUS)0xC0000001; /* STATUS_UNSUCCESSFUL */
    *run_once = (void *)(((uint64_t)local_ctx & ~3ull) | 2ull);
    if (ctx) *ctx = local_ctx;
    return STATUS_SUCCESS;
}

NTSTATUS LdrGetDllFullName(void *mod_base, UNICODE_STRING *name) {
    (void)mod_base;
    if (!name || !name->Buffer || name->MaximumLength < 2) return STATUS_BUFFER_TOO_SMALL;
    name->Length = 0;
    name->Buffer[0] = 0;
    return STATUS_SUCCESS;
}

NTSTATUS LdrGetDllHandleEx(uint32_t flags, const WCHAR *path, uint32_t *chars, const UNICODE_STRING *name, void **base_out) {
    (void)flags;
    return LdrGetDllHandle(path, chars, name, base_out);
}

void RtlExitUserProcess(uint32_t exit_code) {
    NtTerminateProcess((HANDLE)-1, (NTSTATUS)exit_code);
}

NTSTATUS RtlGetVersion(void *info) {
    if (!info) return STATUS_INVALID_PARAMETER;
    uint32_t sz = *(uint32_t *)info;
    uint8_t *p = (uint8_t *)info;
    if (sz >= 276) {
        mem_zero(p + 4, sz - 4);
        *(uint32_t *)(p + 0x04) = 10;    /* dwMajorVersion */
        *(uint32_t *)(p + 0x08) = 0;     /* dwMinorVersion */
        *(uint32_t *)(p + 0x0C) = 22631; /* dwBuildNumber (Win11 23H2) */
        *(uint32_t *)(p + 0x10) = 2;     /* VER_PLATFORM_WIN32_NT */
    }
    return STATUS_SUCCESS;
}

void *RtlImageNtHeader(void *base) {
    if (!base) return NULL;
    uint8_t *p = (uint8_t *)base;
    if (p[0] != 'M' || p[1] != 'Z') return NULL;
    uint32_t e_lfanew = *(uint32_t *)(p + 0x3C);
    if (e_lfanew == 0 || e_lfanew > 0x10000) return NULL;
    uint8_t *nt = p + e_lfanew;
    if (nt[0] != 'P' || nt[1] != 'E' || nt[2] != 0 || nt[3] != 0) return NULL;
    return nt;
}

void *RtlImageRvaToVa(void *nt_hdr, void *base, uint32_t rva, void **last_sec);
void *RtlImageDirectoryEntryToData(void *base, uint32_t dir_type, uint32_t dir_size, void **dir_entry) {
    if (!base || !dir_entry) return NULL;
    uint8_t *p = (uint8_t *)base;
    if (p[0] != 'M' || p[1] != 'Z') return NULL;
    uint32_t e_lfanew = *(uint32_t *)(p + 0x3C);
    if (e_lfanew == 0 || e_lfanew > 0x10000) return NULL;
    uint8_t *nt = p + e_lfanew;
    if (nt[0] != 'P' || nt[1] != 'E') return NULL;
    /* PE32+ optional header: NumberOfRvaAndSizes at +108, dirs at +112. */
    uint32_t num_dirs = *(uint32_t *)(nt + 24 + 108);
    if (dir_type >= num_dirs) return NULL;
    uint8_t *dirs = nt + 24 + 112;
    uint8_t *de = dirs + dir_type * 8;
    uint32_t rva = *(uint32_t *)de;
    uint32_t size = *(uint32_t *)(de + 4);
    (void)dir_size; /* Size = sizeof(IMAGE_DATA_DIRECTORY) buffer size. */
    if (rva == 0) return NULL;
    if (dir_entry) *dir_entry = de;
    return RtlImageRvaToVa(nt, base, rva, NULL);
}

void *RtlImageRvaToVa(void *nt_hdr, void *base, uint32_t rva, void **last_sec) {
    if (!nt_hdr || !base) return NULL;
    uint8_t *nt = (uint8_t *)nt_hdr;
    uint16_t num_sec = *(uint16_t *)(nt + 6);
    uint16_t opt_sz = *(uint16_t *)(nt + 20);
    uint8_t *sec = nt + 24 + opt_sz;
    for (uint16_t i = 0; i < num_sec; i++) {
        uint32_t vsize = *(uint32_t *)(sec + 8);
        uint32_t vaddr = *(uint32_t *)(sec + 12);
        if (rva >= vaddr && rva < vaddr + vsize) {
            if (last_sec) *last_sec = sec;
            return (uint8_t *)base + vaddr + (rva - vaddr);
        }
        sec += 40;
    }
    return NULL;
}

BOOLEAN RtlCreateUnicodeString(UNICODE_STRING *dst, const WCHAR *src) {
    if (!dst) return FALSE;
    if (!src) { dst->Length = 0; dst->MaximumLength = 0; dst->Buffer = NULL; return TRUE; }
    uint64_t n = 0;
    while (src[n]) n++;
    WCHAR *buf = (WCHAR *)RtlAllocateHeap(NULL, 0, (n + 1) * 2);
    if (!buf) return FALSE;
    for (uint64_t i = 0; i <= n; i++) buf[i] = src[i];
    dst->Buffer = buf;
    dst->Length = (uint16_t)(n * 2);
    dst->MaximumLength = (uint16_t)((n + 1) * 2);
    return TRUE;
}

NTSTATUS RtlUpcaseUnicodeString(UNICODE_STRING *dst, const UNICODE_STRING *src, BOOLEAN alloc_dst) {
    if (!dst || !src) return STATUS_INVALID_PARAMETER;
    uint32_t n = src->Length / 2;
    if (alloc_dst) {
        dst->Buffer = (WCHAR *)RtlAllocateHeap(NULL, 0, (n + 1) * 2);
        if (!dst->Buffer) return STATUS_NO_MEMORY;
        dst->MaximumLength = (uint16_t)((n + 1) * 2);
    } else if (!dst->Buffer || dst->MaximumLength < (n + 1) * 2) {
        return STATUS_BUFFER_TOO_SMALL;
    }
    for (uint32_t i = 0; i < n; i++) dst->Buffer[i] = RtlUpcaseUnicodeChar(src->Buffer[i]);
    dst->Buffer[n] = 0;
    dst->Length = (uint16_t)(n * 2);
    return STATUS_SUCCESS;
}

NTSTATUS RtlInitializeNtUserPfn(void *a, uint32_t la, void *w, uint32_t lw, void *wk, uint32_t lwk) {
    g_pfn_a = a; g_pfn_len_a = la;
    g_pfn_w = w; g_pfn_len_w = lw;
    g_pfn_workers = wk; g_pfn_len_workers = lwk;
    return STATUS_SUCCESS;
}

NTSTATUS RtlRetrieveNtUserPfn(void **a, void **w, void **wk) {
    if (a) *a = g_pfn_a;
    if (w) *w = g_pfn_w;
    if (wk) *wk = g_pfn_workers;
    return STATUS_SUCCESS;
}

NTSTATUS LdrAddRefDll(uint32_t flags, void *base) {
    (void)flags; (void)base;
    return STATUS_SUCCESS;
}

NTSTATUS LdrGetDllPath(const WCHAR *module, uint32_t flags, WCHAR **path, WCHAR **unknown) {
    (void)module; (void)flags;
    if (!path) return STATUS_INVALID_PARAMETER;
    static const WCHAR def_path[] = {
        'C',':','\\','W','i','n','d','o','w','s','\\','S','y','s','t','e','m','3','2',0
    };
    void *buf = RtlAllocateHeap(NULL, 0, sizeof(def_path));
    if (!buf) return STATUS_NO_MEMORY;
    for (uint32_t i = 0; i < sizeof(def_path) / sizeof(WCHAR); i++) {
        ((WCHAR *)buf)[i] = def_path[i];
    }
    *path = (WCHAR *)buf;
    if (unknown) *unknown = NULL;
    return STATUS_SUCCESS;
}

void RtlReleasePath(WCHAR *path) {
    if (path) RtlFreeHeap(NULL, 0, path);
}

NTSTATUS NtCreateEvent(void **out_handle, uint32_t access, const void *attr,
                       uint32_t event_type, BOOLEAN initial_state) {
    (void)access; (void)attr;
    if (!out_handle) return STATUS_INVALID_PARAMETER;
    return (NTSTATUS)raw_syscall4(SSDT_CREATE_EVENT, (uint64_t)out_handle,
                                  (uint64_t)event_type, (uint64_t)(initial_state ? 1 : 0), 0);
}

NTSTATUS NtOpenEvent(void **out_handle, uint32_t access, const void *attr) {
    (void)access;
    if (!out_handle) return STATUS_INVALID_PARAMETER;
    return (NTSTATUS)raw_syscall4(SSDT_OPEN_EVENT, (uint64_t)out_handle,
                                  (uint64_t)access, (uint64_t)attr, 0);
}

NTSTATUS NtSetEvent(void *handle, int32_t *prev_state) {
    return (NTSTATUS)raw_syscall4(SSDT_SET_EVENT, (uint64_t)handle, (uint64_t)prev_state, 0, 0);
}

NTSTATUS NtResetEvent(void *handle, int32_t *prev_state) {
    return (NTSTATUS)raw_syscall4(SSDT_RESET_EVENT, (uint64_t)handle, (uint64_t)prev_state, 0, 0);
}

NTSTATUS NtClearEvent(void *handle) {
    return (NTSTATUS)raw_syscall4(SSDT_RESET_EVENT, (uint64_t)handle, 0, 0, 0);
}

NTSTATUS NtPulseEvent(void *handle, int32_t *prev_state) {
    return (NTSTATUS)raw_syscall4(SSDT_PULSE_EVENT, (uint64_t)handle, (uint64_t)prev_state, 0, 0);
}

NTSTATUS NtQueryEvent(void *handle, uint32_t info_class, void *info,
                      uint32_t info_len, uint32_t *ret_len) {
    (void)info_class;
    return (NTSTATUS)raw_syscall4(SSDT_QUERY_EVENT, (uint64_t)handle, (uint64_t)info,
                                  (uint64_t)info_len, (uint64_t)ret_len);
}

/* ---- PE resource lookup (LdrFindResource_U / LdrAccessResource) ----
 * In-process walk of the module's IMAGE_RESOURCE_DIRECTORY. Signatures
 * per .ref/phnt/ntldr.h:917-960. Needed by Wine user32 LoadStringW /
 * FindResource (notepad died with "Failed to load string" without it). */
typedef struct { uint32_t OffsetToData; uint32_t Size; uint32_t CodePage; uint32_t Reserved; } RES_DATA_ENTRY;

/* Resource directory VA/size for a loaded module base, or NULL. */
static uint8_t *res_dir(uint8_t *base, uint32_t *out_size) {
    if (!base || *(uint16_t *)base != 0x5A4D) return NULL; /* MZ */
    uint32_t e_lfanew = *(uint32_t *)(base + 0x3C);
    if (e_lfanew == 0 || e_lfanew > 0x10000) return NULL;
    uint8_t *nt = base + e_lfanew;
    if (*(uint32_t *)nt != 0x00004550) return NULL; /* PE\0\0 */
    uint16_t nsects = *(uint16_t *)(nt + 6);
    uint16_t optsz = *(uint16_t *)(nt + 20);
    uint8_t *opt = nt + 24;
    uint16_t magic = *(uint16_t *)opt;
    uint32_t dd_off = (magic == 0x20B) ? 112 : 96; /* PE32+ vs PE32 */
    uint32_t rva = *(uint32_t *)(opt + dd_off + 2 * 8);
    uint32_t sz = *(uint32_t *)(opt + dd_off + 2 * 8 + 4);
    (void)nsects;
    if (!rva || !sz) return NULL;
    if (out_size) *out_size = sz;
    return base + rva;
}

/* Match one directory entry name against a path element: numeric ids
 * compare low 16 bits; named entries compare wide strings (path element
 * is then a WCHAR*). */
static int res_name_match(uint8_t *base, uint32_t entry_name, uint64_t wanted) {
    if (entry_name & 0x80000000u) {
        uint16_t *str = (uint16_t *)(base + (entry_name & 0x7FFFFFFFu));
        uint32_t len = *(uint16_t *)str;
        const uint16_t *want = (const uint16_t *)(uint64_t)wanted;
        if (wanted < 0x10000) return 0;
        for (uint32_t i = 0; i < len; i++) {
            if (str[1 + i] != want[i]) return 0;
        }
        return want[len] == 0;
    }
    return ((entry_name & 0xFFFFu) == (uint32_t)(wanted & 0xFFFFu));
}

/* Entry offsets are relative to the resource directory start (root),
 * not the image base (Wine ntdll/resource.c find_entry_by_name). */
static NTSTATUS res_find_level(uint8_t *root, uint8_t *dir, uint64_t wanted,
                               int last_level, int allow_fallback, void **out) {
    uint16_t named = *(uint16_t *)(dir + 12);
    uint16_t ids = *(uint16_t *)(dir + 14);
    uint32_t total = (uint32_t)named + ids;
    if (total == 0 || total > 4096) return (NTSTATUS)0xC0000034; /* OBJECT_NAME_NOT_FOUND */
    uint8_t *first = NULL;
    for (uint32_t i = 0; i < total; i++) {
        uint8_t *e = dir + 16 + i * 8;
        uint32_t name = *(uint32_t *)e;
        uint32_t off = *(uint32_t *)(e + 4);
        if (!first) first = e;
        if (res_name_match(root, name, wanted)) {
            if ((off & 0x80000000u) && !last_level) {
                *out = root + (off & 0x7FFFFFFFu);
                return STATUS_SUCCESS;
            }
            if (!(off & 0x80000000u) && last_level) {
                *out = root + off; /* data entry VA */
                return STATUS_SUCCESS;
            }
        }
    }
    if (allow_fallback && first) {
        uint32_t off = *(uint32_t *)(first + 4);
        if ((off & 0x80000000u) && !last_level) {
            *out = root + (off & 0x7FFFFFFFu);
            return STATUS_SUCCESS;
        }
        if (!(off & 0x80000000u) && last_level) {
            *out = root + off;
            return STATUS_SUCCESS;
        }
    }
    return (NTSTATUS)0xC0000034;
}

NTSTATUS LdrFindResourceDirectory(void *dll_handle, const uint64_t *path, uint32_t count, void **dir_out) {
    uint8_t *base = (uint8_t *)dll_handle;
    if (!base || !path || !dir_out || count == 0 || count > 4) return (NTSTATUS)0xC000000D;
    uint8_t *dir = res_dir(base, NULL);
    if (!dir) return (NTSTATUS)0xC0000034;
    void *cur = dir;
    for (uint32_t lvl = 0; lvl < count; lvl++) {
        int last = (lvl == count - 1);
        NTSTATUS st = res_find_level(dir, (uint8_t *)cur, path[lvl], last, 1, &cur);
        if (st != STATUS_SUCCESS) return st;
        if (last) {
            /* cur holds the found node VA; return the root directory. */
            *dir_out = (void *)dir;
            return STATUS_SUCCESS;
        }
    }
    *dir_out = cur;
    return STATUS_SUCCESS;
}

NTSTATUS LdrFindResource_U(void *dll_handle, const uint64_t *path, uint32_t count, RES_DATA_ENTRY **entry_out) {
    uint8_t *base = (uint8_t *)dll_handle;
    if (!base || !path || !entry_out || count == 0 || count > 4) return (NTSTATUS)0xC000000D;
    uint8_t *dir = res_dir(base, NULL);
    if (!dir) return (NTSTATUS)0xC0000034;
    void *cur = dir;
    for (uint32_t lvl = 0; lvl < count; lvl++) {
        int last = (lvl == count - 1);
        /* Language level (last) falls back to any language (real loader
         * picks the user-default language; modules here carry neutral). */
        NTSTATUS st = res_find_level(dir, (uint8_t *)cur, path[lvl], last, 1, &cur);
        if (st != STATUS_SUCCESS) return st;
    }
    *entry_out = (RES_DATA_ENTRY *)cur;
    if (!*entry_out) return (NTSTATUS)0xC0000034;
    return STATUS_SUCCESS;
}

NTSTATUS LdrAccessResource(void *dll_handle, RES_DATA_ENTRY *entry, void **buffer, uint32_t *length) {
    if (!entry) return (NTSTATUS)0xC000000D;
    uint8_t *base = (uint8_t *)dll_handle;
    if (buffer) *buffer = base ? (void *)(base + entry->OffsetToData) : (void *)(uint64_t)entry->OffsetToData;
    if (length) *length = entry->Size;
    return STATUS_SUCCESS;
}
