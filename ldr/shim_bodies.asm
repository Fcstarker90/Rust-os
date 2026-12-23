; M2 shim DLL stub bodies (user mode, Win64). Assembled with nasm
; -f bin by ldr/gen_shim_bodies.py into ldr/src/shim_bodies.rs.
; Every function is self-contained (direct `syscall`, no calls), so
; the flat binary can be sliced at symbol offsets and placed at any
; address. SSDT numbers are the kernel's frozen internal table
; (nt/src/ssdt.rs); where a Win32 signature differs from the SSDT
; convention the body translates (see each function).
;
; Win64 syscall ABI: r10 = arg0 (rcx is clobbered by `syscall` with
; return RIP), rdx = arg1, r8 = arg2, r9 = arg3, [rsp+0x20..] = args 4..7.
; Win64 callee-saved registers: rbx, rbp, rdi, rsi, r12-r15.
; TEB is at GS:[0] (real Windows x64 ABI).
; PEB (GS:[0x60]) real x64 offsets:
;   +0x10 ImageBaseAddress, +0x18 Ldr, +0x20 ProcessParameters, +0x30 ProcessHeap
; RTL_USER_PROCESS_PARAMETERS real x64 offsets:
;   +0x20 StdIn, +0x28 StdOut, +0x30 StdErr, +0x60 ImagePathName (Buf +0x68),
;   +0x70 CommandLine (Buf +0x78), +0x80 Environment.
BITS 64
DEFAULT REL

; --- helpers -------------------------------------------------------
; Syscall whose NTSTATUS result becomes a Win32 BOOL.
%macro SYSCALL_BOOL 1
    mov r10, rcx
    mov eax, %1
    syscall
    test eax, eax
    sete al
    movzx eax, al
    ret
%endmacro

; Wide (UTF-16LE) -> ANSI (ASCII) conversion into [rsp+0x80]
; (caller must `sub rsp, 0x100` first; rcx = wide ptr).
; Clobbers only volatile regs (rax, r8, r9, r10).
; Returns length in rax, or -1 on non-ASCII / >0x7F chars / >127.
%macro WIDE_TO_ANSI 0
    lea r9, [rsp + 0x80]
    mov r8, rcx
    xor eax, eax
.conv_loop:
    movzx r10d, word [r8]
    test r10d, r10d
    jz .conv_done
    cmp r10d, 0x80
    jae .conv_bad
    mov [r9], r10b
    inc r9
    inc rax
    cmp rax, 127
    jae .conv_bad
    add r8, 2
    jmp .conv_loop
.conv_bad:
    mov rax, -1
.conv_done:
    mov byte [r9], 0
%endmacro

; --- ntdll ---------------------------------------------------------
; NtCreateFile(Handle*, Access, ObjectAttributes*, IoStatusBlock*,
; AllocationSize, Attributes, ShareAccess, CreateDisposition, Options,
; EaBuffer, EaLength) -> SSDT 10 (ansi*, win32_disp, access, *handle).
nt_create_file:
    sub rsp, 0x100
    mov [rsp + 0x08], rcx             ; Handle*
    mov [rsp + 0x10], rdx             ; Access
    mov rax, [r8 + 16]                ; OA.ObjectName (UNICODE_STRING*)
    mov rcx, [rax + 8]                ; Buffer
    WIDE_TO_ANSI
    test rax, rax
    js .fail
    ; Map NT CreateDisposition -> Win32 disposition for SSDT 10.
    mov eax, [rsp + 0x140]            ; 8th arg: CreateDisposition
    cmp eax, 1                        ; FILE_OPEN -> OPEN_EXISTING(3)
    je .d_open
    cmp eax, 2                        ; FILE_CREATE -> CREATE_NEW(1)
    je .d_new
    cmp eax, 3                        ; FILE_OPEN_IF -> OPEN_ALWAYS(4)
    je .d_open_if
    cmp eax, 4                        ; FILE_OVERWRITE -> TRUNCATE_EXISTING(5)
    je .d_trunc
    mov edx, 2                        ; FILE_SUPERSEDE/OVERWRITE_IF -> CREATE_ALWAYS(2)
    jmp .do_sys
.d_open:
    mov edx, 3
    jmp .do_sys
.d_new:
    mov edx, 1
    jmp .do_sys
.d_open_if:
    mov edx, 4
    jmp .do_sys
.d_trunc:
    mov edx, 5
.do_sys:
    lea r10, [rsp + 0x80]             ; ansi path
    mov r8, [rsp + 0x10]              ; Access
    mov r9, [rsp + 0x08]              ; Handle*
    mov eax, 10
    syscall
    add rsp, 0x100
    ret
.fail:
    mov eax, 0xC000000D
    add rsp, 0x100
    ret

; NtOpenFile(Handle*, Access, ObjectAttributes*, IoStatusBlock*,
; ShareAccess, OpenOptions) -> SSDT 10 (ansi*, OPEN_EXISTING=3, access, *handle).
nt_open_file:
    sub rsp, 0x100
    mov [rsp + 0x08], rcx             ; Handle*
    mov [rsp + 0x10], rdx             ; Access
    mov rax, [r8 + 16]                ; OA.ObjectName (UNICODE_STRING*)
    mov rcx, [rax + 8]                ; Buffer
    WIDE_TO_ANSI
    test rax, rax
    js .fail
    lea r10, [rsp + 0x80]
    mov edx, 3                        ; OPEN_EXISTING
    mov r8, [rsp + 0x10]              ; Access
    mov r9, [rsp + 0x08]              ; Handle*
    mov eax, 10
    syscall
    add rsp, 0x100
    ret
.fail:
    mov eax, 0xC000000D
    add rsp, 0x100
    ret

; NtWriteFile(FileHandle, Event, ApcRoutine, ApcContext,
;   IoStatusBlock*, Buffer, Length, ByteOffset*, Key*)
; Translates Win64 stack args [orig_rsp+0x28..0x40] into SSDT 1 slots
; and converts kernel IoStatusBlock (info@0, status@8) -> Windows
; IO_STATUS_BLOCK (status@0, info@8).
nt_write_file:
    sub rsp, 0x58
    mov qword [rsp + 0x00], 0         ; local kernel IOSB (info@0, status@8)
    mov qword [rsp + 0x08], 0
    mov rax, [rsp + 0x80]             ; orig [rsp+0x28] = caller IoStatusBlock*
    mov [rsp + 0x18], rax             ; save caller IOSB*
    lea rax, [rsp + 0x00]
    mov [rsp + 0x20], rax             ; arg4 = local kernel IOSB*
    mov rax, [rsp + 0x88]             ; orig [rsp+0x30] = Buffer
    mov [rsp + 0x28], rax             ; arg5
    mov eax, [rsp + 0x90]             ; orig [rsp+0x38] = Length (u32)
    mov [rsp + 0x30], rax             ; arg6
    mov rax, [rsp + 0x98]             ; orig [rsp+0x40] = ByteOffset*
    mov [rsp + 0x38], rax             ; arg7
    mov r10, rcx                      ; arg0 = FileHandle
    mov eax, 1
    syscall
    mov rdx, [rsp + 0x18]             ; caller IoStatusBlock*
    test rdx, rdx
    jz .done
    mov ecx, [rsp + 0x08]             ; kernel status
    mov [rdx + 0x00], rcx             ; Windows IOSB.Status (zero-ext)
    mov rcx, [rsp + 0x00]             ; kernel information
    mov [rdx + 0x08], rcx             ; Windows IOSB.Information
.done:
    add rsp, 0x58
    ret

; NtReadFile(FileHandle, Event, ApcRoutine, ApcContext,
;   IoStatusBlock*, Buffer, Length, ByteOffset*, Key*)
; SSDT 8 expects arg4=IOSB*, arg5=Buffer, arg6=ByteOffset*, arg7=&Length.
; Converts kernel IoStatusBlock (info@0, status@8) -> Windows (status@0, info@8).
nt_read_file:
    sub rsp, 0x58
    mov qword [rsp + 0x00], 0         ; local kernel IOSB
    mov qword [rsp + 0x08], 0
    mov rax, [rsp + 0x80]             ; orig [rsp+0x28] = caller IoStatusBlock*
    mov [rsp + 0x18], rax             ; save caller IOSB*
    lea rax, [rsp + 0x00]
    mov [rsp + 0x20], rax             ; arg4 = local kernel IOSB*
    mov rax, [rsp + 0x88]             ; orig [rsp+0x30] = Buffer
    mov [rsp + 0x28], rax             ; arg5
    mov eax, [rsp + 0x90]             ; orig [rsp+0x38] = Length (u32 value)
    mov [rsp + 0x10], rax             ; local Length cell
    mov rax, [rsp + 0x98]             ; orig [rsp+0x40] = ByteOffset*
    mov [rsp + 0x30], rax             ; arg6
    lea rax, [rsp + 0x10]
    mov [rsp + 0x38], rax             ; arg7 = &Length
    mov r10, rcx                      ; arg0 = FileHandle
    mov eax, 8
    syscall
    mov rdx, [rsp + 0x18]             ; caller IoStatusBlock*
    test rdx, rdx
    jz .done
    mov ecx, [rsp + 0x08]             ; kernel status
    mov [rdx + 0x00], rcx             ; Windows IOSB.Status
    mov rcx, [rsp + 0x00]             ; kernel information
    mov [rdx + 0x08], rcx             ; Windows IOSB.Information
.done:
    add rsp, 0x58
    ret

rtl_nt_status_to_dos_error:
    cmp ecx, 0xC0000005
    je .access
    cmp ecx, 0xC000000D
    je .invalid
    cmp ecx, 0xC0000001
    je .unsuccessful
    cmp ecx, 0xC0000034
    je .not_found
    cmp ecx, 0xC0000008
    je .invalid_handle
    mov eax, 87                       ; ERROR_INVALID_PARAMETER
    ret
.access:
    mov eax, 5                        ; ERROR_ACCESS_DENIED
    ret
.invalid:
    mov eax, 87
    ret
.unsuccessful:
    mov eax, 6                        ; ERROR_INVALID_HANDLE
    ret
.not_found:
    mov eax, 2                        ; ERROR_FILE_NOT_FOUND
    ret
.invalid_handle:
    mov eax, 6
    ret

__p___argc:
    mov rax, [gs:0x60]
    lea rax, [rax + 0x4F0]
    ret

__p___argv:
    mov rax, [gs:0x60]
    lea rax, [rax + 0x4F8]
    ret

__p__commode:
    mov rax, [gs:0x60]
    lea rax, [rax + 0x500]
    ret

__p__fmode:
    mov rax, [gs:0x60]
    lea rax, [rax + 0x504]
    ret

; --- kernel32 ------------------------------------------------------
close_handle:
    SYSCALL_BOOL 2

create_event_w:                       ; (sec, manual, initial, name)
    sub rsp, 0x30
    mov qword [rsp + 0x10], 0
    mov r10, rdx                      ; manual
    mov rdx, r8                       ; initial
    lea r8, [rsp + 0x10]              ; *out handle
    mov eax, 44
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x10]
    add rsp, 0x30
    ret
.fail:
    xor eax, eax
    add rsp, 0x30
    ret

create_file_w:                        ; (name, access, share, sec, disp, flags, tmpl)
    sub rsp, 0x100
    mov [rsp + 0x08], rdx             ; access
    mov rax, [rsp + 0x128]            ; 5th arg = dwCreationDisposition
    mov [rsp + 0x10], rax
    WIDE_TO_ANSI
    test rax, rax
    js .fail
    lea r10, [rsp + 0x80]             ; arg0 = ansi path
    mov rdx, [rsp + 0x10]             ; arg1 = disposition
    mov r8, [rsp + 0x08]              ; arg2 = access
    lea r9, [rsp + 0x18]              ; arg3 = &handle
    mov eax, 10
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x18]
    add rsp, 0x100
    ret
.fail:
    mov rax, -1                       ; INVALID_HANDLE_VALUE
    add rsp, 0x100
    ret

create_thread:                        ; (attrs, stack, start, param, flags, &tid)
    sub rsp, 0x80
    mov rax, [rsp + 0xB0]             ; 6th arg = &lpThreadId
    mov [rsp + 0x60], rax
    mov qword [rsp + 0x68], 0         ; handle cell
    mov qword [rsp + 0x70], 0         ; ClientId.UniqueProcess
    mov qword [rsp + 0x78], 0         ; ClientId.UniqueThread
    mov [rsp + 0x20], r8              ; arg4 = StartAddress
    mov [rsp + 0x28], r9              ; arg5 = Argument
    mov eax, [rsp + 0xA8]             ; 5th arg = dwCreationFlags
    and eax, 4                        ; CREATE_SUSPENDED
    mov [rsp + 0x30], rax             ; arg6 = CreateSuspended
    mov [rsp + 0x38], rdx             ; arg7 = StackSize
    lea r10, [rsp + 0x68]             ; arg0 = &handle
    lea rdx, [rsp + 0x70]             ; arg1 = &ClientId
    mov r8, -1                        ; arg2 = THREAD_ALL_ACCESS
    xor r9d, r9d                      ; arg3 = ObjectAttributes
    mov eax, 47
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x60]             ; &lpThreadId
    test rax, rax
    jz .ok
    mov ecx, [rsp + 0x78]             ; DWORD tid
    mov [rax], ecx
.ok:
    mov rax, [rsp + 0x68]
    add rsp, 0x80
    ret
.fail:
    xor eax, eax
    add rsp, 0x80
    ret

exit_process:                         ; (code) -> NtTerminateProcess(-1, code)
    mov edx, ecx
    mov r10, -1
    mov eax, 4
    syscall
.loop:
    jmp .loop

exit_thread:                          ; (code) -> NtTerminateThread(-2, code)
    mov edx, ecx
    mov r10, -2
    mov eax, 48
    syscall
.loop:
    jmp .loop

get_command_line_w:                   ; -> PEB.ProcessParameters.CommandLine.Buffer
    mov rax, [gs:0x60]                ; PEB
    mov rax, [rax + 0x20]             ; ProcessParameters
    mov rax, [rax + 0x78]             ; CommandLine.Buffer
    ret

get_current_directory_w:              ; (len, buf) -> SSDT 36 (buf*, len)
    mov r10, rdx
    mov rdx, rcx
    mov eax, 36
    syscall
    ret

get_current_process:                  ; HANDLE(-1)
    mov rax, -1
    ret

get_current_process_id:
    mov eax, [gs:0x40]
    ret

get_current_thread:                   ; HANDLE(-2)
    mov rax, -2
    ret

get_current_thread_id:
    mov eax, [gs:0x48]
    ret

get_file_size_ex:                     ; (handle, &lpFileSize)
    mov r10, rcx                      ; arg0 = handle
    mov r8, rdx                       ; arg2 = &lpFileSize
    xor edx, edx                      ; arg1 = unused
    mov eax, 11
    syscall
    test eax, eax
    sete al
    movzx eax, al
    ret

get_last_error:
    mov eax, [gs:0x68]
    ret

get_module_file_name_w:               ; (hModule, lpFilename, nSize)
    mov rax, [gs:0x60]                ; PEB
    mov rax, [rax + 0x20]             ; ProcessParameters
    mov r9, [rax + 0x68]              ; ImagePathName.Buffer
    xor eax, eax
.copy:
    cmp rax, r8
    jae .done
    movzx r10d, word [r9]
    mov word [rdx], r10w
    test r10d, r10d
    jz .done
    add r9, 2
    add rdx, 2
    inc rax
    jmp .copy
.done:
    ret

get_module_handle:                    ; (lpModuleName) -> ImageBase if NULL
    test rcx, rcx
    jnz .none
    mov rax, [gs:0x60]
    mov rax, [rax + 0x10]             ; PEB.ImageBaseAddress
    ret
.none:
    xor eax, eax
    ret

get_module_handle_ex:                 ; (flags, lpModuleName, &hModule)
    test rdx, rdx
    jnz .none
    mov rax, [gs:0x60]
    mov rax, [rax + 0x10]             ; PEB.ImageBaseAddress
    test r8, r8
    jz .ret
    mov [r8], rax
.ret:
    mov eax, 1
    ret
.none:
    xor eax, eax
    ret

get_process_heap:
    mov rax, [gs:0x60]
    mov rax, [rax + 0x30]             ; PEB.ProcessHeap
    ret

get_process_id:                       ; (hProcess) -> pid (single process)
    mov eax, [gs:0x40]
    ret

get_std_handle:                       ; STD_INPUT(-10)/OUTPUT(-11)/ERROR(-12)
    cmp ecx, -10
    je .in
    cmp ecx, -11
    je .out
    cmp ecx, -12
    je .err
    xor eax, eax
    ret
.in:
    mov rax, [gs:0x60]
    mov rax, [rax + 0x20]
    mov rax, [rax + 0x20]             ; StandardInput
    ret
.out:
    mov rax, [gs:0x60]
    mov rax, [rax + 0x20]
    mov rax, [rax + 0x28]             ; StandardOutput
    ret
.err:
    mov rax, [gs:0x60]
    mov rax, [rax + 0x20]
    mov rax, [rax + 0x30]             ; StandardError
    ret

get_system_info:                      ; (lpSystemInfo)
    mov qword [rcx + 0], 0            ; dwOemId
    mov dword [rcx + 4], 4096         ; dwPageSize
    mov qword [rcx + 8], 0x10000      ; lpMinimumApplicationAddress
    mov rax, 0x7FFFFFFFFFFF
    mov [rcx + 16], rax               ; lpMaximumApplicationAddress
    mov qword [rcx + 24], 1           ; dwActiveProcessorMask
    mov dword [rcx + 32], 1           ; dwNumberOfProcessors
    mov dword [rcx + 36], 0x8664      ; dwProcessorType (AMD64)
    mov dword [rcx + 40], 65536       ; dwAllocationGranularity
    mov word [rcx + 44], 15           ; wProcessorLevel
    mov word [rcx + 46], 0x600        ; wProcessorRevision
    ret

get_system_time_precise_as_file_time: ; (&lpSystemTime) -> SSDT 53, BOOL
    SYSCALL_BOOL 53

heap_alloc:                           ; (heap, flags, bytes) via SSDT 0
    sub rsp, 0x40
    mov rax, r8
    add rax, 15
    and rax, -16
    add rax, 16                       ; + 16-byte header
    mov [rsp + 0x10], rax             ; size cell (in/out)
    mov qword [rsp + 0x18], 0         ; base cell (in/out)
    mov qword [rsp + 0x20], 0x3000    ; arg4 = MEM_COMMIT|MEM_RESERVE
    mov qword [rsp + 0x28], 4         ; arg5 = PAGE_READWRITE
    mov r10, -1                       ; arg0 = CURRENT_PROCESS
    lea rdx, [rsp + 0x18]             ; arg1 = &base
    xor r8d, r8d                      ; arg2 = ZeroBits
    lea r9, [rsp + 0x10]              ; arg3 = &size
    mov eax, 0
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x18]
    test rax, rax
    jz .fail
    mov rcx, [rsp + 0x10]
    mov [rax], rcx                    ; header = total size
    add rax, 16
    add rsp, 0x40
    ret
.fail:
    xor eax, eax
    add rsp, 0x40
    ret

heap_free:                            ; (heap, flags, lpMem) via SSDT 3
    test r8, r8
    jz .ok
    sub rsp, 0x30
    lea rax, [r8 - 16]
    mov [rsp + 0x10], rax             ; base cell
    mov rcx, [rax]
    mov [rsp + 0x18], rcx             ; size cell = header
    mov r10, -1                       ; arg0 = CURRENT_PROCESS
    lea rdx, [rsp + 0x10]             ; arg1 = &base
    lea r8, [rsp + 0x18]              ; arg2 = &size
    mov r9d, 0x8000                   ; arg3 = MEM_RELEASE
    mov eax, 3
    syscall
    test eax, eax
    sete al
    movzx eax, al
    add rsp, 0x30
    ret
.ok:
    mov eax, 1
    ret

heap_realloc:                         ; (heap, flags, lpMem, newSize)
    test r8, r8
    jnz .have_old
    mov r8, r9
    jmp heap_alloc
.have_old:
    push r12
    push rdi
    push rsi
    sub rsp, 0x60
    mov [rsp + 0x40], r8              ; old ptr
    mov [rsp + 0x48], r9              ; new size
    mov rax, [r8 - 16]
    sub rax, 16
    mov [rsp + 0x50], rax             ; old size
    ; Allocate new block (rounded + header) via SSDT 0.
    mov rax, r9
    add rax, 15
    and rax, -16
    add rax, 16
    mov [rsp + 0x10], rax             ; size cell
    mov qword [rsp + 0x18], 0         ; base cell
    mov qword [rsp + 0x20], 0x3000    ; arg4 = MEM_COMMIT|MEM_RESERVE
    mov qword [rsp + 0x28], 4         ; arg5 = PAGE_READWRITE
    mov r10, -1
    lea rdx, [rsp + 0x18]
    xor r8d, r8d
    lea r9, [rsp + 0x10]
    mov eax, 0
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x18]
    test rax, rax
    jz .fail
    mov rcx, [rsp + 0x10]
    mov [rax], rcx                    ; header
    ; Copy min(oldSize, newSize) bytes old -> new+16.
    mov r12, rax
    mov rcx, [rsp + 0x48]
    cmp rcx, [rsp + 0x50]
    jb .copy
    mov rcx, [rsp + 0x50]
.copy:
    lea rdi, [rax + 16]
    mov rsi, [rsp + 0x40]
    rep movsb
    ; Free old via SSDT 3.
    mov rax, [rsp + 0x40]
    lea rdx, [rax - 16]
    mov [rsp + 0x10], rdx
    mov rcx, [rdx]
    mov [rsp + 0x18], rcx
    mov r10, -1
    lea rdx, [rsp + 0x10]
    lea r8, [rsp + 0x18]
    mov r9d, 0x8000
    mov eax, 3
    syscall
    mov rax, r12
    add rax, 16
    add rsp, 0x60
    pop rsi
    pop rdi
    pop r12
    ret
.fail:
    xor eax, eax
    add rsp, 0x60
    pop rsi
    pop rdi
    pop r12
    ret

lstrlenw:
    xor eax, eax
.loop:
    cmp word [rcx], 0
    je .done
    add rcx, 2
    inc eax
    jmp .loop
.done:
    ret

query_performance_counter:            ; (&counter)
    mov r10, rcx
    xor edx, edx
    mov eax, 14
    syscall
    test eax, eax
    sete al
    movzx eax, al
    ret

query_performance_frequency:          ; (&frequency)
    sub rsp, 0x20
    mov rdx, rcx                      ; arg1 = &frequency
    lea r10, [rsp + 0x10]             ; arg0 = scratch counter cell
    mov eax, 14
    syscall
    test eax, eax
    sete al
    movzx eax, al
    add rsp, 0x20
    ret

read_file:                            ; (handle, buf, n, &bytesRead, overlapped)
    sub rsp, 0x50
    mov [rsp + 0x18], r9              ; &lpBytesRead
    mov [rsp + 0x10], r8              ; Length cell (in/out)
    mov qword [rsp + 0x00], 0         ; IOSB.Status
    mov qword [rsp + 0x08], 0         ; IOSB.Information
    lea rax, [rsp + 0x00]
    mov [rsp + 0x20], rax             ; arg4 = IOSB*
    mov [rsp + 0x28], rdx             ; arg5 = Buffer
    mov qword [rsp + 0x30], 0         ; arg6 = ByteOffset* = NULL
    lea rax, [rsp + 0x10]
    mov [rsp + 0x38], rax             ; arg7 = &Length
    mov r10, rcx                      ; arg0 = handle
    xor edx, edx
    xor r8d, r8d
    xor r9d, r9d
    mov eax, 8
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x18]
    test rax, rax
    jz .ok
    mov ecx, [rsp + 0x00]             ; DWORD kernel IOSB.Information (@0)
    mov [rax], ecx
.ok:
    mov eax, 1
    add rsp, 0x50
    ret
.fail:
    xor eax, eax
    add rsp, 0x50
    ret

set_current_directory_w:              ; (lpPath) -> SSDT 35 (ansi*)
    sub rsp, 0x100
    WIDE_TO_ANSI
    test rax, rax
    js .fail
    lea r10, [rsp + 0x80]
    mov eax, 35
    syscall
    test eax, eax
    sete al
    movzx eax, al
    add rsp, 0x100
    ret
.fail:
    xor eax, eax
    add rsp, 0x100
    ret

set_file_pointer_ex:                  ; (handle, li, &newPos, method)
    sub rsp, 0x30
    mov [rsp + 0x20], r8              ; arg4 = out_pos*
    mov r10, rcx                      ; arg0 = handle
    mov r8, rdx
    sar r8, 32                        ; arg2 = dist_high (i32)
    mov edx, edx                      ; arg1 = dist_low (u32)
    ; r9 already = method (arg3)
    mov eax, 12
    syscall
    test eax, eax
    sete al
    movzx eax, al
    add rsp, 0x30
    ret

set_last_error:
    mov [gs:0x68], ecx
    ret

sleep_poll:                           ; (ms) poll SSDT 9 until elapsed
    push rbx
    push r12
    mov rbx, rcx
    xor r10d, r10d
    mov eax, 9
    syscall
    mov r12, rax
.loop:
    xor r10d, r10d
    mov eax, 9
    syscall
    sub rax, r12
    cmp rax, rbx
    jb .loop
    pop r12
    pop rbx
    ret

switch_to_thread:
    xor r10d, r10d
    mov eax, 37
    syscall
    test eax, eax
    sete al
    movzx eax, al
    ret

wait_on_address_w:                    ; (addr, &compare, size, timeout)
    sub rsp, 0x30
    mov [rsp + 0x20], r8              ; arg4 = size
    cmp r8, 1
    je .w1
    cmp r8, 2
    je .w2
    cmp r8, 4
    je .w4
    mov rax, [rdx]                    ; 8 bytes
    jmp .call
.w1:
    movzx eax, byte [rdx]
    jmp .call
.w2:
    movzx eax, word [rdx]
    jmp .call
.w4:
    mov eax, dword [rdx]
.call:
    mov r10, rcx                      ; arg0 = address
    mov rdx, rax                      ; arg1 = comparison value
    mov r8, r9                        ; arg2 = timeout_ms
    xor r9d, r9d                      ; arg3 = alertable = FALSE
    mov eax, 50
    syscall
    test eax, eax
    jz .ok
    cmp eax, 0x102                    ; STATUS_TIMEOUT
    jne .fail
    mov dword [gs:0x68], 1460         ; ERROR_TIMEOUT
.fail:
    xor eax, eax
    add rsp, 0x30
    ret
.ok:
    mov eax, 1
    add rsp, 0x30
    ret

wake_by_address_single_w:             ; (addr) -> SSDT 51
    mov r10, rcx
    mov eax, 51
    syscall
    test eax, eax
    sete al
    movzx eax, al
    ret

wake_by_address_all_w:                ; (addr) -> SSDT 52
    mov r10, rcx
    mov eax, 52
    syscall
    test eax, eax
    sete al
    movzx eax, al
    ret

write_console_w:                      ; (h, lpBuffer, nChars, &charsWritten, reserved)
    push rbx
    push rdi
    push rsi
    push r12
    push r13
    push r14
    push r15
    sub rsp, 0x260
    mov r12, rcx                      ; handle
    mov r13, rdx                      ; src
    mov r14, r8                       ; remaining
    mov r15, r9                       ; &charsWritten
    xor ebx, ebx                      ; total written (chars)
.loop:
    test r14, r14
    jz .done
    lea rdi, [rsp + 0x50]             ; conv buffer
    mov rcx, rdi                      ; byte cursor
    xor edx, edx                      ; bytes in chunk
    xor esi, esi                      ; chars in chunk
.chunk:
    cmp esi, 256
    jae .flush
    test r14, r14
    jz .flush
    movzx eax, word [r13]
    cmp ax, 0xD800
    jae .surrogate
    cmp eax, 0x80
    jb .b1
    cmp eax, 0x800
    jb .b2
    mov r8d, eax
    shr r8d, 12
    and r8d, 0x07
    or r8d, 0xE0
    mov byte [rcx], r8b
    mov r8d, eax
    shr r8d, 6
    and r8d, 0x3F
    or r8d, 0x80
    mov byte [rcx + 1], r8b
    mov r8d, eax
    and r8d, 0x3F
    or r8d, 0x80
    mov byte [rcx + 2], r8b
    add rcx, 3
    add edx, 3
    jmp .next
.b1:
    mov byte [rcx], al
    inc rcx
    inc edx
    jmp .next
.b2:
    mov r8d, eax
    shr r8d, 6
    and r8d, 0x1F
    or r8d, 0xC0
    mov byte [rcx], r8b
    mov r8d, eax
    and r8d, 0x3F
    or r8d, 0x80
    mov byte [rcx + 1], r8b
    add rcx, 2
    add edx, 2
    jmp .next
.surrogate:
    mov byte [rcx], '?'
    inc rcx
    inc edx
.next:
    add r13, 2
    dec r14
    inc esi
    jmp .chunk
.flush:
    test edx, edx
    jz .done
    mov qword [rsp + 0x00], 0         ; IOSB
    mov qword [rsp + 0x08], 0
    lea rax, [rsp + 0x00]
    mov [rsp + 0x20], rax             ; arg4 = IOSB*
    mov [rsp + 0x28], rdi             ; arg5 = buffer
    mov [rsp + 0x30], rdx             ; arg6 = length
    mov qword [rsp + 0x38], 0         ; arg7 = offset ptr
    mov r10, r12                      ; arg0 = handle
    xor edx, edx
    xor r8d, r8d
    xor r9d, r9d
    mov eax, 1
    syscall
    test eax, eax
    jnz .fail
    add ebx, esi
    jmp .loop
.done:
    test r15, r15
    jz .ret
    mov [r15], ebx                    ; DWORD charsWritten
.ret:
    mov eax, 1
    add rsp, 0x260
    pop r15
    pop r14
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbx
    ret
.fail:
    xor eax, eax
    add rsp, 0x260
    pop r15
    pop r14
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbx
    ret

write_file:                           ; (handle, buf, n, &bytesWritten, overlapped)
    sub rsp, 0x50
    mov [rsp + 0x10], r9              ; &lpBytesWritten
    mov qword [rsp + 0x00], 0         ; IOSB
    mov qword [rsp + 0x08], 0
    lea rax, [rsp + 0x00]
    mov [rsp + 0x20], rax             ; arg4 = IOSB*
    mov [rsp + 0x28], rdx             ; arg5 = Buffer
    mov [rsp + 0x30], r8              ; arg6 = Length
    mov qword [rsp + 0x38], 0         ; arg7 = ByteOffset*
    mov r10, rcx                      ; arg0 = handle
    xor edx, edx
    xor r8d, r8d
    xor r9d, r9d
    mov eax, 1
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x10]
    test rax, rax
    jz .ok
    mov ecx, [rsp + 0x00]             ; DWORD kernel IOSB.Information (@0)
    mov [rax], ecx
.ok:
    mov eax, 1
    add rsp, 0x50
    ret
.fail:
    xor eax, eax
    add rsp, 0x50
    ret

get_file_attributes_w:                ; -> INVALID_FILE_ATTRIBUTES
    mov eax, -1
    ret

ret_minus_one:
    mov rax, -1
    ret

ret_false:
    xor eax, eax
    ret

ret_true:
    mov eax, 1
    ret

delete_file_w:                        ; (lpFileName) -> SSDT 15 (ansi*)
    sub rsp, 0x100
    WIDE_TO_ANSI
    test rax, rax
    js .fail
    lea r10, [rsp + 0x80]
    mov eax, 15
    syscall
    test eax, eax
    sete al
    movzx eax, al
    add rsp, 0x100
    ret
.fail:
    xor eax, eax
    add rsp, 0x100
    ret

get_proc_address:                     ; (hModule, lpProcName)
    sub rsp, 0x30
    mov qword [rsp + 0x10], 0         ; out addr cell
    mov r10, rcx                      ; arg0 = hModule
    ; rdx = lpProcName (arg1)
    lea r8, [rsp + 0x10]              ; arg2 = out_addr*
    mov eax, 13
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x10]
    add rsp, 0x30
    ret
.fail:
    xor eax, eax
    add rsp, 0x30
    ret

tls_get_value:                        ; (dwTlsIndex) -> TlsSlots[index]
    mov rax, [gs:0x558 + rcx * 8]
    ret

fls_alloc:                            ; -> index into TEB+0x758 slots
    mov rax, [gs:0x3C0]               ; used-bitmask
    xor ecx, ecx
.scan:
    cmp ecx, 32
    jae .fail
    mov edx, 1
    shl edx, cl
    test rax, rdx
    jz .found
    inc ecx
    jmp .scan
.found:
    or rax, rdx
    mov [gs:0x3C0], rax
    mov eax, ecx
    ret
.fail:
    mov eax, -1
    ret

fls_free:                             ; (index)
    mov rax, [gs:0x3C0]
    mov edx, 1
    shl edx, cl
    not rdx
    and rax, rdx
    mov [gs:0x3C0], rax
    mov eax, 1
    ret

fls_get_value:                        ; (index)
    mov rax, [gs:0x758 + rcx * 8]
    ret

fls_set_value:                        ; (index, value)
    mov [gs:0x758 + rcx * 8], rdx
    mov eax, 1
    ret

init_critical_section:                ; (lpCriticalSection) zero 32 bytes
    mov qword [rcx], 0
    mov qword [rcx + 8], 0
    mov qword [rcx + 16], 0
    mov qword [rcx + 24], 0
    ret

enter_critical_section:               ; (lpCriticalSection) spinlock + yield
.loop:
    xor eax, eax
    mov r8d, 1
    lock cmpxchg dword [rcx], r8d
    je .done
    push rcx
    xor r10d, r10d
    mov eax, 37
    syscall
    pop rcx
    jmp .loop
.done:
    ret

leave_critical_section:
    mov dword [rcx], 0
    ret

delete_critical_section:
    mov qword [rcx], 0
    mov qword [rcx + 8], 0
    mov qword [rcx + 16], 0
    mov qword [rcx + 24], 0
    ret

wait_for_multiple_objects_failed:
    mov eax, 0xFFFFFFFF               ; WAIT_FAILED (honest)
    ret

; --- ucrtbase ------------------------------------------------------
__tls_get_addr:                       ; (index) -> TlsSlots[index] value
    mov rax, [gs:0x58]                ; ThreadLocalStoragePointer
    mov rax, [rax + rcx * 8]
    ret

__p__environ:                         ; -> &ProcessParameters.Environment
    mov rax, [gs:0x60]
    mov rax, [rax + 0x20]
    lea rax, [rax + 0x80]
    ret

malloc_crt:                           ; (size) via SSDT 0 (header scheme)
    sub rsp, 0x40
    mov rax, rcx
    add rax, 15
    and rax, -16
    add rax, 16
    mov [rsp + 0x10], rax
    mov qword [rsp + 0x18], 0
    mov qword [rsp + 0x20], 0x3000
    mov qword [rsp + 0x28], 4
    mov r10, -1
    lea rdx, [rsp + 0x18]
    xor r8d, r8d
    lea r9, [rsp + 0x10]
    mov eax, 0
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x18]
    test rax, rax
    jz .fail
    mov rcx, [rsp + 0x10]
    mov [rax], rcx
    add rax, 16
    add rsp, 0x40
    ret
.fail:
    xor eax, eax
    add rsp, 0x40
    ret

calloc_crt:                           ; (count, size) zeroed
    push rdi
    imul rcx, rdx
    sub rsp, 0x40
    mov rax, rcx
    add rax, 15
    and rax, -16
    add rax, 16
    mov [rsp + 0x10], rax
    mov qword [rsp + 0x18], 0
    mov qword [rsp + 0x20], 0x3000
    mov qword [rsp + 0x28], 4
    mov r10, -1
    lea rdx, [rsp + 0x18]
    xor r8d, r8d
    lea r9, [rsp + 0x10]
    mov eax, 0
    syscall
    test eax, eax
    jnz .fail
    mov rax, [rsp + 0x18]
    test rax, rax
    jz .fail
    mov rcx, [rsp + 0x10]
    mov [rax], rcx
    add rax, 16
    mov rdi, rax
    sub rcx, 16
    mov r8, rax
    xor eax, eax
    rep stosb
    mov rax, r8
    add rsp, 0x40
    pop rdi
    ret
.fail:
    xor eax, eax
    add rsp, 0x40
    pop rdi
    ret

free_crt:                             ; (ptr) header scheme via SSDT 3
    test rcx, rcx
    jz .done
    sub rsp, 0x30
    lea rax, [rcx - 16]
    mov [rsp + 0x10], rax
    mov rcx, [rax]
    mov [rsp + 0x18], rcx
    mov r10, -1
    lea rdx, [rsp + 0x10]
    lea r8, [rsp + 0x18]
    mov r9d, 0x8000
    mov eax, 3
    syscall
    add rsp, 0x30
.done:
    ret

memcpy_crt:                           ; (dst, src, n)
    push rdi
    push rsi
    mov rax, rcx
    mov rdi, rcx
    mov rsi, rdx
    mov rcx, r8
    rep movsb
    pop rsi
    pop rdi
    ret

memmove_crt:                          ; (dst, src, n)
    push rdi
    push rsi
    mov rax, rcx
    cmp rcx, rdx
    jbe .fwd
    ; dst > src: copy backward to handle overlap safely.
    lea rdi, [rcx + r8 - 1]
    lea rsi, [rdx + r8 - 1]
    mov rcx, r8
    std
    rep movsb
    cld
    pop rsi
    pop rdi
    ret
.fwd:
    mov rdi, rcx
    mov rsi, rdx
    mov rcx, r8
    rep movsb
    pop rsi
    pop rdi
    ret

memset_crt:                           ; (dst, value, n)
    push rdi
    mov r9, rcx
    mov rdi, rcx
    mov eax, edx
    mov rcx, r8
    rep stosb
    mov rax, r9
    pop rdi
    ret

strlen_crt:
    mov rax, rcx
    xor ecx, ecx
.loop:
    cmp byte [rax + rcx], 0
    je .done
    inc rcx
    jmp .loop
.done:
    mov rax, rcx
    ret

strncmp_crt:                          ; (s1, s2, n)
    xor eax, eax
.loop:
    test r8, r8
    jz .done
    movzx r9d, byte [rcx]
    movzx r10d, byte [rdx]
    cmp r9d, r10d
    jne .diff
    test r9b, r9b
    jz .done
    inc rcx
    inc rdx
    dec r8
    jmp .loop
.diff:
    sub r9d, r10d
    movsxd rax, r9d
.done:
    ret

wcslen_crt:
    xor eax, eax
.loop:
    cmp word [rcx], 0
    je .done
    add rcx, 2
    inc eax
    jmp .loop
.done:
    ret

memcmp_crt:                           ; (s1, s2, n)
    xor eax, eax
.loop:
    test r8, r8
    jz .done
    movzx r9d, byte [rcx]
    movzx r10d, byte [rdx]
    cmp r9d, r10d
    jne .diff
    inc rcx
    inc rdx
    dec r8
    jmp .loop
.diff:
    sub r9d, r10d
    movsxd rax, r9d
.done:
    ret

initterm_crt:                         ; (begin, end) call each fn ptr
    push rbx
    push rsi
    sub rsp, 0x28                     ; 32B shadow + 16B alignment
    mov rbx, rcx
    mov rsi, rdx
.loop:
    cmp rbx, rsi
    jae .done
    mov rax, [rbx]
    test rax, rax
    jz .next
    call rax
.next:
    add rbx, 8
    jmp .loop
.done:
    xor eax, eax
    add rsp, 0x28
    pop rsi
    pop rbx
    ret

abort_crt:
    mov r10, -1
    mov edx, 3
    mov eax, 4
    syscall
.loop:
    jmp .loop

exit_crt:                             ; (code)
    mov edx, ecx
    mov r10, -1
    mov eax, 4
    syscall
.loop:
    jmp .loop

cexit_crt:
    mov r10, -1
    xor edx, edx
    mov eax, 4
    syscall
.loop:
    jmp .loop

stdio_common_vfprintf_failed:
    mov eax, -1
    ret

; --- bcryptprimitives ----------------------------------------------
process_prng:                         ; (buffer=rcx, cbBuffer=rdx) -> BOOL
    mov r9, rcx                       ; dst ptr
    mov r8, rdx                       ; remaining bytes
    xor r10d, r10d                    ; retry counter
.loop:
    test r8, r8
    jz .done
    cmp r8, 8
    jb .tail
    rdrand rax
    jc .store
    inc r10d
    cmp r10d, 4
    jb .loop
    ; Fallback seed: rdtsc mixed with the buffer address.
    rdtsc
    shl rdx, 32
    or rax, rdx
    xor rax, r9
    mov r11, 0x9E3779B97F4A7C15
    xor rax, r11
.store:
    mov [r9], rax
    add r9, 8
    sub r8, 8
    xor r10d, r10d
    jmp .loop
.tail:
    ; Fewer than 8 bytes left: one value, copy the remainder.
    rdrand rax
    jc .copy
    rdtsc
    shl rdx, 32
    or rax, rdx
.copy:
    xor ecx, ecx
.bcopy:
    cmp rcx, r8
    jae .done
    mov [r9 + rcx], al
    shr rax, 8
    inc rcx
    jmp .bcopy
.done:
    mov eax, 1
    ret
