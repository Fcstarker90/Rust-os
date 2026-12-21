# subsystems

Active Win32 subsystem workspace crates (`subsystems/`):
- `kernelbase`: `NTSTATUS` → Win32 error mapping, last-error, `VirtualAlloc`/`VirtualFree` over `ntdll`
- `kernel32`: `GetStdHandle`, `CreateFileW` (`CON` aliases), `ReadFile`/`WriteFile`/`CloseHandle`, `ExitProcess`
- `user32`: `CreateWindowEx`/`DestroyWindow`/`ShowWindow`/`GetMessage`/`DispatchMessage`/`PostQuitMessage` over `win32k`
- `gdi32`: `Rectangle`/`FillRect`/`TextOut` over `win32k`

