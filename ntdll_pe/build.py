#!/usr/bin/env python3
"""Build native Rust-os C:\\Windows\\System32\\ntdll.dll + Stage 3A test DLLs."""
import os
import re
import subprocess
import sys

CC = "x86_64-w64-mingw32-gcc"
DLLTOOL = "x86_64-w64-mingw32-dlltool"

REAL_EXPORTS = [
    "DllMain",
    "NtAllocateVirtualMemory", "ZwAllocateVirtualMemory",
    "NtFreeVirtualMemory", "ZwFreeVirtualMemory",
    "NtProtectVirtualMemory",
    "NtClose", "ZwClose",
    "NtTerminateProcess", "ZwTerminateProcess",
    "NtTerminateThread",
    "NtWriteFile", "NtReadFile",
    "NtOpenKey", "NtQueryValueKey", "NtSetValueKey",
    "NtQuerySystemTime", "NtQueryPerformanceCounter",
    "NtDelayExecution", "NtWaitForSingleObject",
    "NtWaitOnAddress", "NtWakeByAddressSingle", "NtWakeByAddressAll",
    "NtQuerySystemInformation", "NtQueryInformationProcess", "NtSetInformationProcess",
    "NtQueryInformationFile",
    "RtlCreateHeap", "RtlDestroyHeap", "RtlAllocateHeap", "RtlReAllocateHeap",
    "RtlFreeHeap", "RtlSizeHeap",
    "RtlInitUnicodeString", "RtlInitAnsiString", "RtlUpcaseUnicodeChar",
    "RtlCompareUnicodeString", "RtlUnicodeStringToAnsiString", "RtlAnsiStringToUnicodeString",
    "RtlGetLastWin32Error", "RtlSetLastWin32Error", "RtlNtStatusToDosError",
    "RtlInitializeSListHead",
    "RtlInitializeBitMap", "RtlSetBits", "RtlAreBitsClear", "RtlAreBitsSet",
    "RtlTimeToSecondsSince1970",
    "RtlInitializeCriticalSection", "RtlInitializeCriticalSectionEx",
    "RtlDeleteCriticalSection", "RtlEnterCriticalSection",
    "RtlTryEnterCriticalSection", "RtlLeaveCriticalSection",
    "RtlInitializeSRWLock", "RtlAcquireSRWLockExclusive", "RtlReleaseSRWLockExclusive",
    "RtlAcquireSRWLockShared", "RtlReleaseSRWLockShared",
    "RtlInitializeConditionVariable", "RtlWakeConditionVariable",
    "RtlWakeAllConditionVariable", "RtlSleepConditionVariableSRW",
    "RtlDosPathNameToNtPathName_U", "RtlFreeUnicodeString",
    "LdrGetDllHandle", "LdrLoadDll", "LdrUnloadDll",
    "LdrDisableThreadCalloutsForDll", "LdrGetProcedureAddress",
    "RtlPcToFileHeader", "RtlLookupFunctionEntry",
    "RtlUnwind", "RtlUnwindEx",
    "RtlQueryPerformanceCounter", "RtlQueryPerformanceFrequency",
    "RtlInterlockedFlushSList", "RtlInterlockedPushEntrySList",
    "__C_specific_handler", "RtlGetLocaleFileMappingAddress",
    "NtGetNlsSectionPtr", "NtQueryDefaultLocale", "RtlQueryEnvironmentVariable_U",
    "RtlInitCodePageTable", "NtCreateKey", "RtlOpenCurrentUser",
    "RtlQueryDynamicTimeZoneInformation", "_vsnwprintf",
    "RtlFindClearBitsAndSet", "RtlClearBits", "RtlSetUnhandledExceptionFilter",
    "RtlIsProcessorFeaturePresent",
    "RtlGetCurrentPeb", "RtlAcquirePebLock", "RtlReleasePebLock",
    "memcpy", "memmove", "memset", "memcmp",
    "strlen", "strcmp", "strncmp", "_stricmp", "strcpy", "strncpy", "strchr", "strrchr",
    "wcslen", "wcscmp", "wcsncmp", "_wcsicmp", "wcscpy", "wcsncpy", "wcscat", "wcschr", "wcsrchr",
    "_setjmp", "_setjmpex", "longjmp", "_vsnprintf",
    "wine_get_version",
    "__wine_dbg_get_channel_flags", "__wine_dbg_output",
    "__wine_dbg_header", "__wine_dbg_strdup",
    "wine_nt_to_unix_file_name", "wine_unix_to_nt_file_name",
    "ntdll_log_missing",
]


def main():
    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    src_dir = os.path.join(repo, "ntdll_pe")
    out_dir = os.path.join(repo, "target", "stage3a")
    sys32 = os.path.join(out_dir, "system32")
    os.makedirs(sys32, exist_ok=True)

    # Collect Wine 10.0 ntdll import union so every IAT slot resolves cleanly.
    union_path = os.path.join(repo, "target", "wine_audit", "ntdll_union.txt")
    extra_stubs = []
    real_set = set(REAL_EXPORTS)
    if os.path.isfile(union_path):
        for line in open(union_path, encoding="utf-8"):
            sym = line.strip()
            if not sym or sym in real_set:
                continue
            if not re.match(r"^[A-Za-z_][A-Za-z0-9_]*$", sym):
                continue
            extra_stubs.append(sym)

    # Generate honest STATUS_NOT_IMPLEMENTED traced stubs for remaining Wine imports.
    stubs_c = os.path.join(out_dir, "ntdll_stubs.c")
    with open(stubs_c, "w", encoding="utf-8") as f:
        f.write("/* Auto-generated honest STATUS_NOT_IMPLEMENTED stubs for Wine 10.0 ntdll imports. */\n")
        f.write("typedef int NTSTATUS;\n")
        f.write("#define STATUS_NOT_IMPLEMENTED ((NTSTATUS)0xC0000002)\n")
        f.write("extern void ntdll_log_missing(const char *imp, const char *dll, const char *sym);\n")
        for sym in extra_stubs:
            f.write(
                f"NTSTATUS {sym}(void) {{ "
                f"static int logged = 0; "
                f"if (!logged) {{ logged = 1; ntdll_log_missing(\"wine\", \"ntdll.dll\", \"{sym}\"); }} "
                f"return STATUS_NOT_IMPLEMENTED; }}\n"
            )

    # Generate ntdll.def exporting both real + traced stub symbols.
    def_path = os.path.join(out_dir, "ntdll.def")
    all_exports = REAL_EXPORTS + extra_stubs
    with open(def_path, "w", encoding="utf-8") as f:
        f.write("LIBRARY ntdll.dll\nEXPORTS\n")
        for sym in all_exports:
            f.write(f"    {sym}\n")

    # Generate wine_nls.c from git-ignored .ref/wine_dlls/nls/ (or empty fallback).
    nls_c = os.path.join(out_dir, "wine_nls.c")
    loc_p = os.path.join(repo, ".ref", "wine_dlls", "nls", "locale.nls")
    cp_p = os.path.join(repo, ".ref", "wine_dlls", "nls", "c_1252.nls")
    with open(nls_c, "w", encoding="utf-8") as f:
        f.write("/* Auto-generated NLS tables (git-ignored build artifact). */\n")
        f.write("typedef unsigned char uint8_t; typedef unsigned int uint32_t;\n")
        for sym, path in [("wine_locale_nls", loc_p), ("wine_c1252_nls", cp_p)]:
            data = open(path, "rb").read() if os.path.isfile(path) else (b"\x00" * 4096)
            f.write(f"const uint32_t {sym}_size = {len(data)}u;\n")
            f.write(f"const uint8_t {sym}[] = {{\n")
            for i in range(0, len(data), 24):
                f.write(",".join(str(b) for b in data[i:i + 24]) + ",\n")
            f.write("};\n")

    ntdll_dll = os.path.join(sys32, "ntdll.dll")
    ntdll_lib = os.path.join(out_dir, "libntdll.a")
    cflags = ["-shared", "-nostdlib", "-nostartfiles", "-ffreestanding",
              "-fno-stack-protector", "-mno-red-zone", "-O2", "-Wl,--subsystem,windows",
              "-Wl,-e,DllMain"]
    print(f"Building ntdll.dll ({len(REAL_EXPORTS)} real + {len(extra_stubs)} traced stubs = {len(all_exports)} exports)...")
    subprocess.check_call([
        CC, *cflags,
        os.path.join(src_dir, "ntdll.c"),
        stubs_c,
        nls_c,
        def_path,
        "-Wl,--out-implib," + ntdll_lib,
        "-o", ntdll_dll,
    ])
    print(f"  wrote {ntdll_dll} ({os.path.getsize(ntdll_dll)} bytes)")

    # Build test_b.dll (leaf)
    test_b_dll = os.path.join(sys32, "test_b.dll")
    test_b_lib = os.path.join(out_dir, "libtest_b.a")
    subprocess.check_call([
        CC, *cflags,
        os.path.join(src_dir, "test_b.c"),
        os.path.join(src_dir, "test_b.def"),
        ntdll_lib,
        "-Wl,--out-implib," + test_b_lib,
        "-o", test_b_dll,
    ])
    print(f"  wrote {test_b_dll} ({os.path.getsize(test_b_dll)} bytes)")

    # Build test_a.dll (depends on test_b.dll, forwards name & ordinal exports)
    test_a_dll = os.path.join(sys32, "test_a.dll")
    test_a_lib = os.path.join(out_dir, "libtest_a.a")
    subprocess.check_call([
        CC, *cflags,
        os.path.join(src_dir, "test_a.c"),
        os.path.join(src_dir, "test_a.def"),
        test_b_lib, ntdll_lib,
        "-Wl,--out-implib," + test_a_lib,
        "-o", test_a_dll,
    ])
    print(f"  wrote {test_a_dll} ({os.path.getsize(test_a_dll)} bytes)")

    # Build stage3a_dll_test.exe
    test_exe = os.path.join(out_dir, "stage3a_dll_test.exe")
    subprocess.check_call([
        CC, "-nostdlib", "-nostartfiles", "-ffreestanding",
        "-fno-stack-protector", "-mno-red-zone", "-O2",
        "-Wl,--subsystem,console", "-Wl,-e,mainCRTStartup",
        os.path.join(src_dir, "stage3a_dll_test.c"),
        test_a_lib, ntdll_lib,
        "-o", test_exe,
    ])
    print(f"  wrote {test_exe} ({os.path.getsize(test_exe)} bytes)")

    # Build stage3b_wine_test.exe (standard dynamically-linked Windows CLI exe!)
    s3b_exe = os.path.join(out_dir, "stage3b_wine_test.exe")
    subprocess.check_call([
        CC, "-O2", "-Wl,--subsystem,console",
        os.path.join(src_dir, "stage3b_wine_test.c"),
        "-o", s3b_exe,
    ])
    print(f"  wrote {s3b_exe} ({os.path.getsize(s3b_exe)} bytes)")


if __name__ == "__main__":
    main()
