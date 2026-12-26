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
    "NtProtectVirtualMemory", "ZwProtectVirtualMemory",
    "NtCreateSection", "ZwCreateSection",
    "NtMapViewOfSection", "ZwMapViewOfSection",
    "NtUnmapViewOfSection", "ZwUnmapViewOfSection",
    "NtCreateNamedPipeFile",
    "NtSetInformationFile",
    "NtQueryDirectoryFile",
    "NtCreateUserProcess",
    "NtClose", "ZwClose",
    "NtTerminateProcess", "ZwTerminateProcess",
    "NtCreateThreadEx", "RtlCreateUserThread",
    "NtResumeThread", "NtSuspendThread",
    "NtTerminateThread", "RtlExitUserThread",
    "NtCreateFile", "NtOpenFile",
    "NtWriteFile", "NtReadFile",
    "NtOpenKey", "NtQueryValueKey", "NtSetValueKey",
    "NtQuerySystemTime", "NtQueryPerformanceCounter",
    "NtDelayExecution", "NtWaitForSingleObject", "NtWaitForMultipleObjects",
    "NtWaitOnAddress", "NtWakeByAddressSingle", "NtWakeByAddressAll",
    "NtQuerySystemInformation", "NtQueryInformationProcess", "NtSetInformationProcess",
    "NtQueryInformationFile",
    "RtlCreateHeap", "RtlDestroyHeap", "RtlAllocateHeap", "RtlReAllocateHeap",
    "RtlFreeHeap", "RtlSizeHeap",
    "RtlInitUnicodeString", "RtlInitAnsiString", "RtlInitString", "RtlUpcaseUnicodeChar",
    "RtlCompareUnicodeString", "RtlCompareString", "RtlEqualUnicodeString",
    "RtlUnicodeStringToAnsiString", "RtlAnsiStringToUnicodeString",
    "RtlGetLastWin32Error", "RtlSetLastWin32Error", "RtlNtStatusToDosError",
    "RtlInitializeSListHead",
    "RtlInitializeBitMap", "RtlSetBits", "RtlAreBitsClear", "RtlAreBitsSet",
    "RtlTimeToSecondsSince1970",
    "RtlInitializeCriticalSection", "RtlInitializeCriticalSectionEx",
    "RtlDeleteCriticalSection", "RtlEnterCriticalSection",
    "RtlTryEnterCriticalSection", "RtlLeaveCriticalSection",
    "RtlInitializeSRWLock", "RtlAcquireSRWLockExclusive", "RtlReleaseSRWLockExclusive",
    "RtlAcquireSRWLockShared", "RtlReleaseSRWLockShared",
    "RtlTryAcquireSRWLockExclusive", "RtlTryAcquireSRWLockShared",
    "RtlEncodePointer", "RtlDecodePointer",
    "NtFlushBuffersFile", "NtLockFile", "NtUnlockFile",
    "NtQueryFullAttributesFile",
    "RtlInitializeConditionVariable", "RtlWakeConditionVariable",
    "RtlWakeAllConditionVariable", "RtlSleepConditionVariableSRW",
    "RtlDosPathNameToNtPathName_U", "RtlFreeUnicodeString",
    "LdrGetDllHandle", "LdrLoadDll", "LdrUnloadDll",
    "LdrDisableThreadCalloutsForDll", "LdrGetProcedureAddress",
    "LdrResolveDelayLoadedAPI",
    "RtlGetCurrentDirectory_U", "RtlGetFullPathName_U", "RtlIsDosDeviceName_U", "NtQueryAttributesFile",
    "RtlLockHeap", "RtlUnlockHeap", "RtlValidateHeap",
    "NtDeviceIoControlFile",
    "RtlPcToFileHeader", "RtlLookupFunctionEntry",
    "RtlUnwind", "RtlUnwindEx",
    "RtlQueryPerformanceCounter", "RtlQueryPerformanceFrequency",
    "RtlInterlockedFlushSList", "RtlInterlockedPushEntrySList",
    "__C_specific_handler", "RtlGetLocaleFileMappingAddress",
    "NtGetNlsSectionPtr", "NtQueryDefaultLocale", "RtlQueryEnvironmentVariable_U",
    "RtlInitCodePageTable", "NtCreateKey", "NtOpenKeyEx",
    "NtEnumerateKey", "NtEnumerateValueKey", "NtQueryKey",
    "NtdllDefWindowProc_W", "NtdllDefWindowProc_A", "RtlOpenCurrentUser",
    "RtlQueryDynamicTimeZoneInformation", "_vsnwprintf",
    "RtlFindClearBitsAndSet", "RtlClearBits", "RtlSetUnhandledExceptionFilter",
    "RtlIsProcessorFeaturePresent",
    "RtlGetCurrentPeb", "RtlAcquirePebLock", "RtlReleasePebLock",
    "RtlFlsAlloc", "RtlFlsFree", "RtlFlsGetValue", "RtlFlsSetValue", "RtlProcessFlsData",
    "NtQueryVolumeInformationFile",
    "RtlRunOnceExecuteOnce", "LdrGetDllFullName", "LdrGetDllHandleEx", "RtlExitUserProcess",
    "RtlGetVersion", "RtlImageNtHeader", "RtlImageRvaToVa", "RtlImageDirectoryEntryToData",
    "RtlCreateUnicodeString", "RtlUpcaseUnicodeString",
    "RtlInitializeNtUserPfn", "RtlRetrieveNtUserPfn", "LdrAddRefDll",
    "LdrGetDllPath", "RtlReleasePath",
    "LdrFindResource_U", "LdrAccessResource", "LdrFindResourceDirectory",
    "NtCreateEvent", "NtOpenEvent", "NtSetEvent", "NtResetEvent",
    "NtClearEvent", "NtPulseEvent", "NtQueryEvent",
    "NtCreateMutant", "ZwCreateMutant", "NtOpenMutant", "ZwOpenMutant",
    "NtReleaseMutant", "ZwReleaseMutant", "NtQueryMutant", "ZwQueryMutant",
    "NtCreateSemaphore", "ZwCreateSemaphore", "NtOpenSemaphore", "ZwOpenSemaphore",
    "NtReleaseSemaphore", "ZwReleaseSemaphore", "NtQuerySemaphore", "ZwQuerySemaphore",
    "NtDuplicateObject", "ZwDuplicateObject",
    "NtQueryInformationThread", "ZwQueryInformationThread",
    "NtSetInformationThread", "ZwSetInformationThread",
    "NtCreatePipe", "ZwCreatePipe",
    "RtlWakeAddressSingle", "RtlWakeAddressAll",
    "RtlAddVectoredExceptionHandler", "RtlAddVectoredContinueHandler",
    "RtlVirtualUnwind", "NtQueryVirtualMemory", "RtlGenRandom",
    "RtlUTF8ToUnicodeN", "RtlFindMessage",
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

    # Collect Wine 10.0 ntdll import union (3B + 3C) so every IAT slot resolves cleanly.
    union_paths = [
        os.path.join(repo, "target", "wine_audit", "ntdll_union.txt"),
        os.path.join(repo, "target", "wine_audit_3c", "ntdll_3c.txt"),
        os.path.join(repo, "target", "wine_audit_3d", "ntdll_3d.txt"),
    ]
    extra_stubs = []
    seen = set(REAL_EXPORTS)
    for union_path in union_paths:
        if os.path.isfile(union_path):
            for line in open(union_path, encoding="utf-8"):
                sym = line.strip()
                if not sym or sym in seen:
                    continue
                if not re.match(r"^[A-Za-z_][A-Za-z0-9_]*$", sym):
                    continue
                seen.add(sym)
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
