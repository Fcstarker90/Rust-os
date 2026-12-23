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

get_module_handle_a:                  ; (lpModuleNameA) -> base VA
    test rcx, rcx
    jnz .check_a
    mov rax, [gs:0x60]
    mov rax, [rax + 0x10]             ; PEB.ImageBaseAddress
    ret
.check_a:
    ; Advance past any directory prefix ('\' or '/').
    mov r8, rcx
.scan_a:
    mov al, [rcx]
    test al, al
    jz .got_a
    cmp al, '\'
    je .mark_a
    cmp al, '/'
    je .mark_a
    inc rcx
    jmp .scan_a
.mark_a:
    inc rcx
    mov r8, rcx
    jmp .scan_a
.got_a:
    ; Read first 4 ASCII chars lowercased into edx.
    xor edx, edx
    xor r9d, r9d
.pack_a:
    cmp r9d, 4
    jae .match_a
    movzx eax, byte [r8 + r9]
    test al, al
    jz .match_a
    or al, 0x20
    shl r9d, 3
    mov ecx, r9d
    shr r9d, 3
    shl eax, cl
    or edx, eax
    inc r9d
    jmp .pack_a
.match_a:
    cmp edx, 0x6C64746E               ; "ntdl"
    je .ntdll
    cmp edx, 0x6E72656B               ; "kern"
    je .k32
    cmp edx, 0x74726375               ; "ucrt"
    je .ucrt
    cmp edx, 0x79726362               ; "bcry"
    je .bcrypt
    cmp edx, 0x72657375               ; "user"
    je .userenv
    cmp edx, 0x5F327377               ; "ws2_"
    je .ws2
    cmp edx, 0x2D697061               ; "api-"
    jne .none
    movzx eax, byte [r8 + 16]
    or al, 0x20
    cmp al, 's'                       ; api-ms-win-core-synch-...
    je .synch
    jmp .ucrt
.ntdll:
    mov rax, 0x00007FF600000000
    ret
.k32:
    mov rax, 0x00007FF610000000
    ret
.ucrt:
    mov rax, 0x00007FF620000000
    ret
.bcrypt:
    mov rax, 0x00007FF630000000
    ret
.userenv:
    mov rax, 0x00007FF640000000
    ret
.ws2:
    mov rax, 0x00007FF650000000
    ret
.synch:
    mov rax, 0x00007FF660000000
    ret
.none:
    xor eax, eax
    ret

get_module_handle_w:                  ; (lpModuleNameW) -> base VA
    test rcx, rcx
    jnz .check_w
    mov rax, [gs:0x60]
    mov rax, [rax + 0x10]
    ret
.check_w:
    mov r8, rcx
.scan_w:
    mov ax, [rcx]
    test ax, ax
    jz .got_w
    cmp ax, '\'
    je .mark_w
    cmp ax, '/'
    je .mark_w
    add rcx, 2
    jmp .scan_w
.mark_w:
    add rcx, 2
    mov r8, rcx
    jmp .scan_w
.got_w:
    xor edx, edx
    xor r9d, r9d
.pack_w:
    cmp r9d, 4
    jae .match_w
    movzx eax, word [r8 + r9 * 2]
    test ax, ax
    jz .match_w
    or al, 0x20
    mov ecx, r9d
    shl ecx, 3
    shl eax, cl
    or edx, eax
    inc r9d
    jmp .pack_w
.match_w:
    cmp edx, 0x6C64746E               ; "ntdl"
    je .ntdll_w
    cmp edx, 0x6E72656B               ; "kern"
    je .k32_w
    cmp edx, 0x74726375               ; "ucrt"
    je .ucrt_w
    cmp edx, 0x79726362               ; "bcry"
    je .bcrypt_w
    cmp edx, 0x72657375               ; "user"
    je .userenv_w
    cmp edx, 0x5F327377               ; "ws2_"
    je .ws2_w
    cmp edx, 0x2D697061               ; "api-"
    jne .none_w
    movzx eax, word [r8 + 32]
    or al, 0x20
    cmp al, 's'
    je .synch_w
    jmp .ucrt_w
.ntdll_w:
    mov rax, 0x00007FF600000000
    ret
.k32_w:
    mov rax, 0x00007FF610000000
    ret
.ucrt_w:
    mov rax, 0x00007FF620000000
    ret
.bcrypt_w:
    mov rax, 0x00007FF630000000
    ret
.userenv_w:
    mov rax, 0x00007FF640000000
    ret
.ws2_w:
    mov rax, 0x00007FF650000000
    ret
.synch_w:
    mov rax, 0x00007FF660000000
    ret
.none_w:
    xor eax, eax
    ret

get_module_handle_ex:                 ; (flags, lpModuleNameW, &hModule)
    test rdx, rdx
    jnz .by_name
    mov rax, [gs:0x60]
    mov rax, [rax + 0x10]
    jmp .store
.by_name:
    ; If GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS (4), return ImageBase.
    test ecx, 4
    jz .lookup
    mov rax, [gs:0x60]
    mov rax, [rax + 0x10]
    jmp .store
.lookup:
    push r8
    mov rcx, rdx
    sub rsp, 0x20
    ; Inline lookup via get_module_handle_w logic:
    mov r8, rcx
.scan_e:
    mov ax, [rcx]
    test ax, ax
    jz .got_e
    cmp ax, '\'
    je .mark_e
    cmp ax, '/'
    je .mark_e
    add rcx, 2
    jmp .scan_e
.mark_e:
    add rcx, 2
    mov r8, rcx
    jmp .scan_e
.got_e:
    xor edx, edx
    xor r9d, r9d
.pack_e:
    cmp r9d, 4
    jae .match_e
    movzx eax, word [r8 + r9 * 2]
    test ax, ax
    jz .match_e
    or al, 0x20
    mov ecx, r9d
    shl ecx, 3
    shl eax, cl
    or edx, eax
    inc r9d
    jmp .pack_e
.match_e:
    xor eax, eax
    cmp edx, 0x6C64746E
    jne .e2
    mov rax, 0x00007FF600000000
    jmp .edone
.e2:
    cmp edx, 0x6E72656B
    jne .e3
    mov rax, 0x00007FF610000000
    jmp .edone
.e3:
    cmp edx, 0x74726375
    jne .edone
    mov rax, 0x00007FF620000000
.edone:
    add rsp, 0x20
    pop r8
    test rax, rax
    jz .none_e
.store:
    test r8, r8
    jz .ret_e
    mov [r8], rax
.ret_e:
    mov eax, 1
    ret
.none_e:
    xor eax, eax
    ret

create_process_w:                     ; (appW, cmdW, ..., lpProcInfo@rsp+0x50) -> BOOL
    sub rsp, 0x160
    mov rax, [rsp + 0x160 + 0x50]     ; lpProcessInformation
    mov [rsp + 0x150], rax
    ; Choose appW if non-null, else cmdW.
    mov r11, rcx
    test r11, r11
    jnz .have_app
    mov r11, rdx
.have_app:
    test r11, r11
    jz .cp_fail
    ; Convert UTF-16LE path to ASCII at [rsp+0x40..0xC0].
    lea r9, [rsp + 0x40]
    xor eax, eax
.cp_path:
    cmp eax, 120
    jae .cp_pend
    movzx ecx, word [r11 + rax * 2]
    test cx, cx
    jz .cp_pend
    mov [r9 + rax], cl
    inc eax
    jmp .cp_path
.cp_pend:
    mov byte [r9 + rax], 0
    ; Convert cmdW if non-null at [rsp+0xC0..0x140].
    lea r10, [rsp + 0xC0]
    mov byte [r10], 0
    test rdx, rdx
    jz .cp_call
    xor eax, eax
.cp_cmd:
    cmp eax, 120
    jae .cp_cend
    movzx ecx, word [rdx + rax * 2]
    test cx, cx
    jz .cp_cend
    mov [r10 + rax], cl
    inc eax
    jmp .cp_cmd
.cp_cend:
    mov byte [r10 + rax], 0
.cp_call:
    mov qword [rsp + 0x30], 0         ; out hProcess
    mov dword [rsp + 0x38], 0         ; out pid
    lea r10, [rsp + 0x40]             ; arg0 = path
    lea rdx, [rsp + 0xC0]             ; arg1 = cmd
    xor r8d, r8d                      ; arg2 = flags
    lea r9, [rsp + 0x30]              ; arg3 = &hProcess
    lea rax, [rsp + 0x38]
    mov [rsp + 0x20], rax             ; arg4 = &pid
    mov eax, 58                       ; SSDT 58 NtCreateUserProcess
    syscall
    test eax, eax
    jnz .cp_fail
    mov r11, [rsp + 0x150]
    test r11, r11
    jz .cp_ok
    mov rax, [rsp + 0x30]
    mov [r11 + 0], rax                ; hProcess
    mov [r11 + 8], rax                ; hThread
    mov eax, [rsp + 0x38]
    mov [r11 + 16], eax               ; dwProcessId
    mov [r11 + 20], eax               ; dwThreadId
.cp_ok:
    mov eax, 1
    add rsp, 0x160
    ret
.cp_fail:
    xor eax, eax
    add rsp, 0x160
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

global_memory_status_ex:              ; (LPMEMORYSTATUSEX) -> SSDT 74, BOOL
    SYSCALL_BOOL 74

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
    mov qword [rsp + 0x18], 0         ; MEM_RELEASE requires RegionSize = 0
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
    mov qword [rsp + 0x18], 0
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

sleep_poll:                           ; (ms) -> NtDelayExecution(0, ms) SSDT 56
    mov edx, ecx                      ; arg1 = delay_ms (u32 zero-ext)
    xor r10d, r10d                    ; arg0 = alertable = 0
    mov eax, 56
    syscall
    xor eax, eax                      ; SleepEx returns 0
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

write_file_ex:                        ; (handle, buf, n, overlapped, completion)
    sub rsp, 0x50
    mov qword [rsp + 0x00], 0
    mov qword [rsp + 0x08], 0
    lea rax, [rsp + 0x00]
    mov [rsp + 0x20], rax
    mov [rsp + 0x28], rdx
    mov [rsp + 0x30], r8
    mov qword [rsp + 0x38], 0
    mov r10, rcx
    xor edx, edx
    xor r8d, r8d
    xor r9d, r9d
    mov eax, 1
    syscall
    test eax, eax
    sete al
    movzx eax, al
    add rsp, 0x50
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

get_file_attributes_w:                ; (lpFileName) -> SSDT 64
    sub rsp, 0x100
    WIDE_TO_ANSI
    test rax, rax
    js .fail
    lea r10, [rsp + 0x80]
    lea rdx, [rsp + 0x10]             ; 16B out (attr@0, size@8)
    mov eax, 64
    syscall
    test eax, eax
    jnz .fail
    mov eax, [rsp + 0x10]
    add rsp, 0x100
    ret
.fail:
    mov eax, -1                       ; INVALID_FILE_ATTRIBUTES
    add rsp, 0x100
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

wait_for_multiple_objects_failed:     ; (count, handles*, waitAll, timeoutMs) -> SSDT 57
    mov r10, rcx
    mov eax, 57
    syscall
    ret

; --- M3 process / sysinfo / compositor shims -----------------------
open_process:                         ; (desiredAccess, inherit, pid) -> SSDT 59
    sub rsp, 0x30
    mov qword [rsp + 0x10], 0
    mov r10d, ecx                     ; arg0 = desiredAccess
    mov edx, r8d                      ; arg1 = pid
    lea r8, [rsp + 0x10]              ; arg2 = &out_handle
    mov eax, 59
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

get_exit_code_process:                ; (hProc, &lpExitCode) -> SSDT 60 class 0
    sub rsp, 0x60
    mov [rsp + 0x08], rdx             ; &lpExitCode
    mov qword [rsp + 0x20], 0         ; arg4 = ret_len* = NULL
    mov r10, rcx                      ; arg0 = handle
    xor edx, edx                      ; arg1 = class 0 (ProcessBasicInformation)
    lea r8, [rsp + 0x28]              ; arg2 = 48B scratch
    mov r9d, 48                       ; arg3 = len
    mov eax, 60
    syscall
    test eax, eax
    jnz .fail
    mov rdx, [rsp + 0x08]
    test rdx, rdx
    jz .ok
    mov eax, [rsp + 0x28]             ; ExitStatus@0
    mov [rdx], eax
.ok:
    mov eax, 1
    add rsp, 0x60
    ret
.fail:
    xor eax, eax
    add rsp, 0x60
    ret

get_process_times:                    ; (hProc, &create, &exit, &kernel, &user) -> SSDT 60 class 4
    sub rsp, 0x70
    mov [rsp + 0x00], rdx             ; &create
    mov [rsp + 0x08], r8              ; &exit
    mov [rsp + 0x10], r9              ; &kernel
    mov rax, [rsp + 0x98]             ; 5th arg (&user)
    mov [rsp + 0x18], rax
    mov qword [rsp + 0x20], 0         ; arg4 = ret_len*
    mov r10, rcx                      ; arg0 = handle
    mov edx, 4                        ; arg1 = class 4 (ProcessTimes)
    lea r8, [rsp + 0x40]              ; arg2 = 32B scratch
    mov r9d, 32                       ; arg3 = len
    mov eax, 60
    syscall
    test eax, eax
    jnz .fail
    mov rcx, [rsp + 0x00]
    test rcx, rcx
    jz .c2
    mov rax, [rsp + 0x40]
    mov [rcx], rax
.c2:
    mov rcx, [rsp + 0x08]
    test rcx, rcx
    jz .c3
    mov rax, [rsp + 0x48]
    mov [rcx], rax
.c3:
    mov rcx, [rsp + 0x10]
    test rcx, rcx
    jz .c4
    mov rax, [rsp + 0x50]
    mov [rcx], rax
.c4:
    mov rcx, [rsp + 0x18]
    test rcx, rcx
    jz .ok
    mov rax, [rsp + 0x58]
    mov [rcx], rax
.ok:
    mov eax, 1
    add rsp, 0x70
    ret
.fail:
    xor eax, eax
    add rsp, 0x70
    ret

query_full_process_image_name_w:      ; (hProc, flags, buf, &size) -> SSDT 60 class 27
    sub rsp, 0x110
    mov [rsp + 0x08], r8              ; dst wide buf
    mov [rsp + 0x10], r9              ; &size (DWORD chars)
    mov qword [rsp + 0x20], 0         ; arg4 = ret_len*
    mov r10, rcx                      ; arg0 = handle
    mov edx, 27                       ; arg1 = ProcessImageFileName
    lea r8, [rsp + 0x40]              ; arg2 = 192B scratch (UNICODE_STRING + UTF-16LE)
    mov r9d, 192
    mov eax, 60
    syscall
    test eax, eax
    jnz .fail
    movzx ecx, word [rsp + 0x40]      ; byte length
    shr ecx, 1                        ; char count
    mov rdx, [rsp + 0x10]
    mov r8d, [rdx]                    ; caller cap (chars)
    cmp ecx, r8d
    jae .fail
    mov r9, [rsp + 0x08]              ; dst
    lea r10, [rsp + 0x50]             ; src UTF-16LE (scratch + 16)
    xor eax, eax
.cp:
    cmp eax, ecx
    jae .nul
    movzx r11d, word [r10 + rax * 2]
    mov [r9 + rax * 2], r11w
    inc eax
    jmp .cp
.nul:
    mov word [r9 + rax * 2], 0
    mov [rdx], ecx
    mov eax, 1
    add rsp, 0x110
    ret
.fail:
    xor eax, eax
    add rsp, 0x110
    ret

set_priority_class:                   ; (hProc, dwPriorityClass) -> SSDT 62 class 18
    sub rsp, 0x30
    mov [rsp + 0x10], edx
    mov r10, rcx
    mov edx, 18
    lea r8, [rsp + 0x10]
    mov r9d, 4
    mov eax, 62
    syscall
    test eax, eax
    sete al
    movzx eax, al
    add rsp, 0x30
    ret

get_tick_count:                       ; () -> u32 ms (SSDT 9)
    xor r10d, r10d
    mov eax, 9
    syscall
    ret

get_tick_count64:                     ; () -> u64 ms (SSDT 9 with out_ptr)
    sub rsp, 0x20
    mov qword [rsp + 0x10], 0
    lea r10, [rsp + 0x10]
    mov eax, 9
    syscall
    mov rax, [rsp + 0x10]
    add rsp, 0x20
    ret

nt_query_info_process:                ; (h, class, buf, len, retLen*) -> SSDT 60
    sub rsp, 0x38
    mov rax, [rsp + 0x60]             ; orig [rsp+0x28] = retLen*
    mov [rsp + 0x20], rax
    mov r10, rcx
    mov eax, 60
    syscall
    add rsp, 0x38
    ret

nt_gdi_create_surface:                ; (w, h, x, y, flags, outInfo*) -> SSDT 65
    sub rsp, 0x38
    mov rax, [rsp + 0x60]             ; orig [rsp+0x28] = flags
    mov [rsp + 0x20], rax
    mov rax, [rsp + 0x68]             ; orig [rsp+0x30] = outInfo*
    mov [rsp + 0x28], rax
    mov r10, rcx
    mov eax, 65
    syscall
    add rsp, 0x38
    ret

nt_gdi_present_surface:               ; (h, dx, dy, dw, dh) -> SSDT 67
    sub rsp, 0x38
    mov rax, [rsp + 0x60]             ; orig [rsp+0x28] = dh
    mov [rsp + 0x20], rax
    mov r10, rcx
    mov eax, 67
    syscall
    add rsp, 0x38
    ret

nt_gdi_move_resize_surface:           ; (h, x, y, w, h2, outInfo*) -> SSDT 68
    sub rsp, 0x38
    mov rax, [rsp + 0x60]             ; orig [rsp+0x28] = h2
    mov [rsp + 0x20], rax
    mov rax, [rsp + 0x68]             ; orig [rsp+0x30] = outInfo*
    mov [rsp + 0x28], rax
    mov r10, rcx
    mov eax, 68
    syscall
    add rsp, 0x38
    ret

nt_gdi_capture_screen:                ; (x, y, w, h, dst*, dstLen) -> SSDT 71
    sub rsp, 0x38
    mov rax, [rsp + 0x60]             ; orig [rsp+0x28] = dst*
    mov [rsp + 0x20], rax
    mov rax, [rsp + 0x68]             ; orig [rsp+0x30] = dstLen
    mov [rsp + 0x28], rax
    mov r10, rcx
    mov eax, 71
    syscall
    add rsp, 0x38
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
    mov qword [rsp + 0x18], 0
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

; --- UCRT math (x87 / SSE2, Win64 ABI: xmm0/xmm1 -> xmm0) ----------

math_hypot:                           ; double _hypot(double x, double y)
    mulsd xmm0, xmm0
    mulsd xmm1, xmm1
    addsd xmm0, xmm1
    sqrtsd xmm0, xmm0
    ret

math_sqrtf:                           ; float sqrtf(float x)
    sqrtss xmm0, xmm0
    ret

math_sqrt:                            ; double sqrt(double x)
    sqrtsd xmm0, xmm0
    ret

math_floorf:                          ; float floorf(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fnstcw [rsp + 8]
    mov ax, [rsp + 8]
    and ax, 0xF3FF
    or ax, 0x0400                     ; round toward -inf
    mov [rsp + 12], ax
    fldcw [rsp + 12]
    fld dword [rsp]
    frndint
    fstp dword [rsp]
    fldcw [rsp + 8]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_floor:                           ; double floor(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fnstcw [rsp + 8]
    mov ax, [rsp + 8]
    and ax, 0xF3FF
    or ax, 0x0400
    mov [rsp + 12], ax
    fldcw [rsp + 12]
    fld qword [rsp]
    frndint
    fstp qword [rsp]
    fldcw [rsp + 8]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_ceilf:                           ; float ceilf(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fnstcw [rsp + 8]
    mov ax, [rsp + 8]
    and ax, 0xF3FF
    or ax, 0x0800                     ; round toward +inf
    mov [rsp + 12], ax
    fldcw [rsp + 12]
    fld dword [rsp]
    frndint
    fstp dword [rsp]
    fldcw [rsp + 8]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_ceil:                            ; double ceil(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fnstcw [rsp + 8]
    mov ax, [rsp + 8]
    and ax, 0xF3FF
    or ax, 0x0800
    mov [rsp + 12], ax
    fldcw [rsp + 12]
    fld qword [rsp]
    frndint
    fstp qword [rsp]
    fldcw [rsp + 8]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_truncf:                          ; float truncf(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fnstcw [rsp + 8]
    mov ax, [rsp + 8]
    or ax, 0x0C00                     ; round toward zero
    mov [rsp + 12], ax
    fldcw [rsp + 12]
    fld dword [rsp]
    frndint
    fstp dword [rsp]
    fldcw [rsp + 8]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_roundf:                          ; float roundf(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fnstcw [rsp + 8]
    mov ax, [rsp + 8]
    and ax, 0xF3FF                    ; round to nearest
    mov [rsp + 12], ax
    fldcw [rsp + 12]
    fld dword [rsp]
    frndint
    fstp dword [rsp]
    fldcw [rsp + 8]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_round:                           ; double round(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fnstcw [rsp + 8]
    mov ax, [rsp + 8]
    and ax, 0xF3FF
    mov [rsp + 12], ax
    fldcw [rsp + 12]
    fld qword [rsp]
    frndint
    fstp qword [rsp]
    fldcw [rsp + 8]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_sinf:                            ; float sinf(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fld dword [rsp]
    fsin
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_sin:                             ; double sin(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fld qword [rsp]
    fsin
    fstp qword [rsp]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_cosf:                            ; float cosf(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fld dword [rsp]
    fcos
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_cos:                             ; double cos(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fld qword [rsp]
    fcos
    fstp qword [rsp]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_tanf:                            ; float tanf(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fld dword [rsp]
    fptan
    fstp st0
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_tan:                             ; double tan(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fld qword [rsp]
    fptan
    fstp st0
    fstp qword [rsp]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_atan2f:                          ; float atan2f(float y, float x)
    sub rsp, 24
    movss [rsp], xmm0
    movss [rsp + 4], xmm1
    fld dword [rsp]
    fld dword [rsp + 4]
    fpatan
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_atan2:                           ; double atan2(double y, double x)
    sub rsp, 24
    movsd [rsp], xmm0
    movsd [rsp + 8], xmm1
    fld qword [rsp]
    fld qword [rsp + 8]
    fpatan
    fstp qword [rsp]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_acosf:                           ; float acosf(float x) = atan2(sqrt(1-x*x), x)
    sub rsp, 24
    movss [rsp], xmm0
    fld1
    fld dword [rsp]
    fmul st0, st0
    fsubp st1, st0
    fldz
    fcomip st0, st1
    jbe .ok
    fstp st0
    fldz
.ok:
    fsqrt
    fld dword [rsp]
    fpatan
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_fma:                             ; double fma(double a, double b, double c)
    mulsd xmm0, xmm1
    addsd xmm0, xmm2
    ret

math_fmodf:                           ; float fmodf(float x, float y)
    sub rsp, 24
    movss [rsp], xmm0
    movss [rsp + 4], xmm1
    fld dword [rsp + 4]
    fld dword [rsp]
.rem:
    fprem
    fnstsw ax
    test ah, 4
    jnz .rem
    fstp dword [rsp]
    fstp st0
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_fmod:                            ; double fmod(double x, double y)
    sub rsp, 24
    movsd [rsp], xmm0
    movsd [rsp + 8], xmm1
    fld qword [rsp + 8]
    fld qword [rsp]
.rem:
    fprem
    fnstsw ax
    test ah, 4
    jnz .rem
    fstp qword [rsp]
    fstp st0
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_expf:                            ; float expf(float x) = 2^(x * log2(e))
    sub rsp, 24
    movss [rsp], xmm0
    fld dword [rsp]
    fldl2e
    fmulp st1, st0
    fld st0
    frndint
    fsub st1, st0
    fxch st1
    f2xm1
    fld1
    faddp st1, st0
    fscale
    fstp st1
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_exp:                             ; double exp(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fld qword [rsp]
    fldl2e
    fmulp st1, st0
    fld st0
    frndint
    fsub st1, st0
    fxch st1
    f2xm1
    fld1
    faddp st1, st0
    fscale
    fstp st1
    fstp qword [rsp]
    movsd xmm0, [rsp]
    add rsp, 24
    ret

math_powf:                            ; float powf(float x, float y)
    sub rsp, 24
    movss [rsp], xmm0
    movss [rsp + 4], xmm1
    mov eax, [rsp + 4]
    and eax, 0x7FFFFFFF
    jz .ret_one                       ; y == 0 -> 1.0
    mov eax, [rsp]
    and eax, 0x7FFFFFFF
    jz .ret_zero                      ; x == 0 -> 0.0
    fld dword [rsp + 4]
    fld dword [rsp]
    fabs
    fyl2x
    fld st0
    frndint
    fsub st1, st0
    fxch st1
    f2xm1
    fld1
    faddp st1, st0
    fscale
    fstp st1
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret
.ret_one:
    mov dword [rsp], 0x3F800000
    movss xmm0, [rsp]
    add rsp, 24
    ret
.ret_zero:
    xorps xmm0, xmm0
    add rsp, 24
    ret

math_pow:                             ; double pow(double x, double y)
    sub rsp, 24
    movsd [rsp], xmm0
    movsd [rsp + 8], xmm1
    mov rax, [rsp + 8]
    shl rax, 1
    jz .ret_one
    mov rax, [rsp]
    shl rax, 1
    jz .ret_zero
    fld qword [rsp + 8]
    fld qword [rsp]
    fabs
    fyl2x
    fld st0
    frndint
    fsub st1, st0
    fxch st1
    f2xm1
    fld1
    faddp st1, st0
    fscale
    fstp st1
    fstp qword [rsp]
    movsd xmm0, [rsp]
    add rsp, 24
    ret
.ret_one:
    mov rax, 0x3FF0000000000000
    mov [rsp], rax
    movsd xmm0, [rsp]
    add rsp, 24
    ret
.ret_zero:
    xorpd xmm0, xmm0
    add rsp, 24
    ret

math_logf:                            ; float logf(float x) = ln(2) * log2(x)
    sub rsp, 24
    movss [rsp], xmm0
    fldln2
    fld dword [rsp]
    fyl2x
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_log2f:                           ; float log2f(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fld1
    fld dword [rsp]
    fyl2x
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_log10f:                          ; float log10f(float x)
    sub rsp, 24
    movss [rsp], xmm0
    fldlg2
    fld dword [rsp]
    fyl2x
    fstp dword [rsp]
    movss xmm0, [rsp]
    add rsp, 24
    ret

math_log:                             ; double log(double x)
    sub rsp, 24
    movsd [rsp], xmm0
    fldln2
    fld qword [rsp]
    fyl2x
    fstp qword [rsp]
    movsd xmm0, [rsp]
    add rsp, 24
    ret
