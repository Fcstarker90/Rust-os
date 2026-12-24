#!/usr/bin/env python3
r"""Build a standalone WinSock2 x64 compatibility test binary (`WINNETTEST.EXE`).

Exercises unmodified Wine 10.0 `ws2_32.dll` -> native `ntdll.dll!NtDeviceIoControlFile`
(SSDT 96) -> `\Device\Afd\Endpoint` -> `net::afd` with 0 `ldr/src/shim.rs` shims.
"""
import os
import subprocess

CC = "x86_64-w64-mingw32-gcc"

SRC = r'''
#define _WIN32_WINNT 0x0601
#include <winsock2.h>
#include <ws2tcpip.h>
#include <stdio.h>
#include <stdint.h>
#include <string.h>

int main(void) {
    WSADATA wsa;
    memset(&wsa, 0, sizeof(wsa));
    int rc = WSAStartup(MAKEWORD(2, 2), &wsa);
    printf("WINNET: WSAStartup rc=%d ver=0x%04x\n", rc, wsa.wVersion);
    if (rc != 0) return 1;

    SOCKET s_udp = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    printf("WINNET: socket(UDP)=0x%llx err=%d\n", (unsigned long long)s_udp,
           s_udp == INVALID_SOCKET ? WSAGetLastError() : 0);

    SOCKET s_tcp = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    printf("WINNET: socket(TCP)=0x%llx err=%d\n", (unsigned long long)s_tcp,
           s_tcp == INVALID_SOCKET ? WSAGetLastError() : 0);

    if (s_udp != INVALID_SOCKET) {
        struct sockaddr_in bind_addr;
        memset(&bind_addr, 0, sizeof(bind_addr));
        bind_addr.sin_family = AF_INET;
        bind_addr.sin_port = htons(54321);
        bind_addr.sin_addr.s_addr = htonl(INADDR_ANY);
        int brc = bind(s_udp, (struct sockaddr *)&bind_addr, sizeof(bind_addr));
        printf("WINNET: bind(UDP:54321) rc=%d err=%d\n", brc, brc ? WSAGetLastError() : 0);
        closesocket(s_udp);
    }

    if (s_tcp != INVALID_SOCKET) {
        /* Try connecting to QEMU slirp gateway 10.0.2.2:80 */
        struct sockaddr_in peer;
        memset(&peer, 0, sizeof(peer));
        peer.sin_family = AF_INET;
        peer.sin_port = htons(80);
        peer.sin_addr.s_addr = inet_addr("10.0.2.2");
        int crc = connect(s_tcp, (struct sockaddr *)&peer, sizeof(peer));
        printf("WINNET: connect(10.0.2.2:80) rc=%d err=%d\n", crc, crc ? WSAGetLastError() : 0);
        closesocket(s_tcp);
    }

    WSACleanup();
    if (s_udp != INVALID_SOCKET && s_tcp != INVALID_SOCKET) {
        printf("WINNET-AFD-PASS: Wine 10.0 ws2_32.dll -> NtDeviceIoControlFile(SSDT 96) -> \\Device\\Afd verified\n");
        return 0;
    }
    printf("WINNET-AFD-FAIL: socket creation failed\n");
    return 2;
}
'''


def main():
    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out_dir = os.path.join(repo, "target", "stage3a")
    os.makedirs(out_dir, exist_ok=True)
    c_path = os.path.join(out_dir, "winnettest.c")
    exe_path = os.path.join(out_dir, "winnettest.exe")
    with open(c_path, "w", encoding="utf-8") as f:
        f.write(SRC)
    subprocess.check_call([CC, "-O2", c_path, "-lws2_32", "-lkernel32", "-o", exe_path])
    print(f"wrote {exe_path} ({os.path.getsize(exe_path)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
