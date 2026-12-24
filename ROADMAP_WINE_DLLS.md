# ROADMAP_WINE_DLLS.md — ReactOS-Style Rust NT Kernel + Real Wine PE DLLs

Architectural pivot (2026-12-24): instead of maintaining per-`.exe` synthetic assembly shims in `ldr/src/shim.rs`, `Rust-os` provides the **NT kernel** (`ntoskrnl`, `win32k`, `cm`, `fs`) plus native **`C:\Windows\System32\ntdll.dll`** (and later `win32u.dll`). Above `ntdll.dll`, genuine **LGPL-2.1 Wine PE32+ `.dll` binaries** live in `C:\Windows\System32\` on FAT32 — **no `wineserver` and no `ntdll.so`**.

All existing milestones (`M1-PASS` → `M5` `Task Monitor` + frozen desktop + GTA III) remain intact while the real PE DLL subsystem is built alongside the legacy `ldr/src/shim.rs` fallback.

---

## Stages

### Stage 3A — Streaming Recursive PE32+ Loader + Native `C:\Windows\System32\ntdll.dll`
- **Streaming recursive loader (`ldr/src/loader.rs` + `kernel`):**
  - Stream PE32+ headers and sections from VFS into user memory without buffering whole files in a single contiguous kernel heap `Vec`.
  - Apply `.reloc` base relocations when preferred `ImageBase` is occupied.
  - Resolve `DIRECTORY_IMPORT` and `DIRECTORY_DELAY_IMPORT` by **name and ordinal**, recursively searching app dir → `C:\Windows\System32\`, with cycle guards.
  - **Forwarded export resolution:** follow `"TARGETDLL.Export"` and `"TARGETDLL.#Ordinal"` export forwarders recursively.
  - **Windows 10/11 API-Set redirector:** `api-ms-win-crt-*` → `ucrtbase.dll`, `api-ms-win-core-*` → `kernelbase.dll` / `kernel32.dll` / `ntdll.dll`, `ext-ms-*` → host DLLs.
  - **Real `PEB.Ldr`:** populate `PEB_LDR_DATA` and doubly-linked `LDR_DATA_TABLE_ENTRY` chains (`InLoadOrder`, `InMemoryOrder`, `InInitializationOrder`) in user memory.
  - **Static TLS & `DllMain`:** topological dependency ordering (leaves first, `.exe` last) for `DLL_PROCESS_ATTACH`.
  - **x64 `.pdata`:** record `IMAGE_DIRECTORY_ENTRY_EXCEPTION` (`RUNTIME_FUNCTION`) tables per loaded module for `RtlLookupFunctionEntry`.
- **Native `C:\Windows\System32\ntdll.dll` (`ntdll_pe/`):**
  - Genuine compiled PE32+ DLL (`x86_64-w64-mingw32`, zero external DLL imports).
  - Exports `Nt*`/`Zw*` syscall stubs wired directly to `ABI_MAP.md` SSDT indices.
  - Exports `Rtl*` heap (free-list allocator), string helpers, critical sections, SRW locks, condition variables (`NtWaitOnAddress`), error/path conversion, and `.pdata` lookup.
  - Exports `LdrLoadDll`, `LdrUnloadDll`, `LdrGetDllHandle`, `LdrGetProcedureAddress`.
  - Exports Wine compatibility hooks (`__wine_dbg_output`, `__wine_dbg_header`, `__wine_dbg_get_channel_flags`, `wine_get_version`).
  - Logs `DLL-MISSING: <importer> -> <dll>!<symbol>` on any unresolved import/export.
- **Map `KUSER_SHARED_DATA` read-only at `0x7FFE0000`** with live ticks, system time, `NtSystemRoot = C:\Windows`, and processor feature flags.
- **Gate:** `STAGE3A-PASS` — `stage3a_dll_test.exe` + `test_a.dll` + `test_b.dll` + native `ntdll.dll` in real QEMU with `overflow=0`.

### Stage 3B — Real Wine Core DLLs (`ucrtbase.dll` → `kernelbase.dll` → `kernel32.dll`)
- Stage genuine LGPL-2.1 Wine x86_64 PE32+ DLLs via `tools/stage_wine_dlls.py` into git-ignored `.ref/wine_dlls/`, packed into `C:\Windows\System32\` by `tools/make_blk.py`.
- Audit every import with `tools/audit_pe_imports.py` and record the Wine version + audit output here and in `THIRD_PARTY_NOTICES.md`.
- Implement the audited `ntdll.dll` exports and kernel NT syscalls actually invoked by Wine's `ucrtbase.dll`, `kernelbase.dll`, and `kernel32.dll`.
- Bring up in strict layers:
  1. Dynamically-linked `.exe` loading real Wine `ucrtbase.dll`.
  2. Dynamically-linked `.exe` loading real Wine `kernelbase.dll` + `kernel32.dll` + `ucrtbase.dll` over native `ntdll.dll` (**zero** `ldr/src/shim.rs` shims mapped).
- **Gate:** `STAGE3B-WINE-PASS` — unmodified Windows CLI `.exe` executing file I/O, threads, stdout, and exiting cleanly with status `0` and `overflow=0`.

### Stage 3C — `cm` Registry + `win32u.dll` + Wine GUI/Shell DLLs
- **Stage 3C Wine 10.0 Import Audit (completed 2026-12-24 via `tools/audit_pe_imports.py`):**

| Wine 10.0 DLL | `ntdll.dll` | `win32u.dll` | Other notable deps |
|---|---:|---:|---|
| `sechost.dll` | 5 | 0 | `kernelbase`(41), `ucrtbase`(25), `kernel32`(12) |
| `advapi32.dll` | 30 | 0 | `kernelbase`(172), `sechost`(51), `msvcrt`(27), `kernel32`(12) |
| `bcrypt.dll` | 4 | 0 | `ucrtbase`(18), `kernel32`(12), `advapi32`(10) |
| `bcryptprimitives.dll` | 0 | 0 | `advapi32`(1), `kernel32`(1) |
| `gdi32.dll` | 4 | 160 | `kernel32`(48), `ucrtbase`(27), `advapi32`(3), `user32`(1) |
| `user32.dll` | 23 | 220 | `gdi32`(102), `kernelbase`(93), `ucrtbase`(52), `kernel32`(25), `advapi32`(5), `sechost`(2) |
| **Unique union** | **53** (**13 new** vs 3B) | **378** (`155 NtGdi*`, `221 NtUser*`, `2 __wine_get_*`) | — |

- New `ntdll.dll` imports beyond Stage 3B union: `LdrGetDllHandle`, `LdrQueryImageFileExecutionOptions`, `MD4Init`/`MD4Update`/`MD4Final`, `NtCallbackReturn`, `NtRenameKey`, `RtlFindExportedRoutineByName`, `RtlImageRvaToVa`, `RtlInitUnicodeStringEx`, `RtlInitializeNtUserPfn`, `RtlRetrieveNtUserPfn`, `RtlUniform`.
- Wire `cm` Registry syscalls (`NtOpenKey`/`NtQueryValueKey`/`NtSetValueKey`) with essential `HKLM\SYSTEM\CurrentControlSet\Control\Nls\*` & `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion` keys.
- Build standalone native PE32+ `C:\Windows\System32\win32u.dll` (`win32u_pe/`) exporting all 378 audited symbols over the `win32k` multi-surface compositor.
- Stage Wine `sechost.dll`, `advapi32.dll`, `bcrypt.dll`, `bcryptprimitives.dll`, `gdi32.dll`, `user32.dll`, `msvcrt.dll` into `C:\Windows\System32\`.
- Gate: `STAGE3C-GUI-PASS` — unmodified Win32 GUI `.exe` (`STAGE3C_GUI.EXE`) running purely on real Wine `user32.dll` + `gdi32.dll` over native `win32u.dll` + `ntdll.dll`.

### Stage 3D / Phase W1–W3 — Status (2026-12-24)
- **Completed:** True streaming PE32+ loader (`load_pe_streaming_fat32`), SSDTs `81..=89` (incl. `NtLdrLoadDll`, sections, pipes, `FileRenameInformation`), `ntdll.dll` at **`193 / 541` real**, `win32u.dll` at **`96 / 390` real**, `[X]` close teardown (`overflow=0`), **60 Wine 10.0 `System32` DLLs** staged (including `dnsapi.dll`, `mswsock.dll`, `nsi.dll`, and all 12 DLLs needed by `rustyfiles.exe` — **0 missing DLLs**), `_Static_assert` Win64 ABI checks, 4 clean `.ref/` checkouts (80.0 MiB), and `WINETEST.EXE` conformance harness.
- **Next (Phase W3+):** Wire `\Device\Afd` `NtDeviceIoControlFile` onto `net/src/stack.rs` (TCP/UDP/DNS) for `WIN-NET-PASS`, fix `WINETEST` failures (`LdrGetDllHandle`/`PEB.Ldr`, `VirtualQuery` `MEM_COMMIT`, `GetVolumeInformationW`), run interactive HMP verification of `notepad.exe`/`regedit.exe`, and bring up `rustyfiles.exe` runtime.

---

## License Hygiene
- `Rust-os` kernel and native `ntdll.dll`: `GPL-3.0-only`.
- Wine PE32+ DLLs: `LGPL-2.1-or-later` (compatible with `GPL-3.0-only`).
- Third-party Wine DLL binaries are **not** committed to git; reproduce via `py -3 tools/stage_wine_dlls.py` into `.ref/wine_dlls/` (git-ignored).
