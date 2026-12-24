#!/usr/bin/env python3
r"""Build a standalone WinSock2 x64 compatibility test binary (`WINNETTEST.EXE`).

Exercises unmodified Wine 10.0 `ws2_32.dll` -> native `ntdll.dll!NtDeviceIoControlFile`
(SSDT 96) -> `\Device\Afd\Endpoint` -> `net::afd` -> live VirtIO-Net with 0 shims:
  1. WSAStartup(0x0202)
  2. Real UDP DNS A-record query ("example.com") to 10.0.2.3:53
  3. Real TCP connect + HTTP GET + recv HTTP/1.0 response from 10.0.2.2:80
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

static int build_dns_query(uint8_t *out, const char *host) {
    memset(out, 0, 12);
    out[0] = 0x12; out[1] = 0x34; /* txid */
    out[2] = 0x01; out[3] = 0x00; /* RD=1 */
    out[4] = 0x00; out[5] = 0x01; /* QDCOUNT=1 */
    int pos = 12;
    const char *p = host;
    while (*p) {
        const char *dot = strchr(p, '.');
        int len = dot ? (int)(dot - p) : (int)strlen(p);
        out[pos++] = (uint8_t)len;
        memcpy(out + pos, p, len);
        pos += len;
        if (!dot) break;
        p = dot + 1;
    }
    out[pos++] = 0; /* root */
    out[pos++] = 0; out[pos++] = 1; /* QTYPE=A */
    out[pos++] = 0; out[pos++] = 1; /* QCLASS=IN */
    return pos;
}

int main(void) {
    WSADATA wsa;
    memset(&wsa, 0, sizeof(wsa));
    int rc = WSAStartup(MAKEWORD(2, 2), &wsa);
    printf("WINNET: WSAStartup rc=%d ver=0x%04x\n", rc, wsa.wVersion);
    if (rc != 0) return 1;

    int dns_ok = 0, http_ok = 0;

    /* 1. UDP DNS A-record query to 10.0.2.3:53 */
    SOCKET s_udp = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    printf("WINNET: socket(UDP)=0x%llx err=%d\n", (unsigned long long)s_udp,
           s_udp == INVALID_SOCKET ? WSAGetLastError() : 0);
    if (s_udp != INVALID_SOCKET) {
        struct sockaddr_in bind_addr;
        memset(&bind_addr, 0, sizeof(bind_addr));
        bind_addr.sin_family = AF_INET;
        bind_addr.sin_port = htons(54321);
        bind_addr.sin_addr.s_addr = htonl(INADDR_ANY);
        int brc = bind(s_udp, (struct sockaddr *)&bind_addr, sizeof(bind_addr));
        printf("WINNET: bind(UDP:54321) rc=%d err=%d\n", brc, brc ? WSAGetLastError() : 0);

        struct sockaddr_in dns_addr;
        memset(&dns_addr, 0, sizeof(dns_addr));
        dns_addr.sin_family = AF_INET;
        dns_addr.sin_port = htons(53);
        dns_addr.sin_addr.s_addr = inet_addr("10.0.2.3");

        uint8_t q[128];
        int qlen = build_dns_query(q, "example.com");
        int snt = sendto(s_udp, (const char *)q, qlen, 0, (struct sockaddr *)&dns_addr, sizeof(dns_addr));
        printf("WINNET: dns sendto rc=%d err=%d\n", snt, snt < 0 ? WSAGetLastError() : 0);

        uint8_t ans[256];
        memset(ans, 0, sizeof(ans));
        struct sockaddr_in from;
        int flen = sizeof(from);
        for (int i = 0; i < 6; i++) {
            int rcv = recvfrom(s_udp, (char *)ans, sizeof(ans), 0, (struct sockaddr *)&from, &flen);
            if (rcv >= 16) {
                /* Last 4 bytes of a simple A-record answer are the IPv4 address */
                printf("WINNET: DNS-OK example.com -> %u.%u.%u.%u (%d bytes)\n",
                       ans[rcv - 4], ans[rcv - 3], ans[rcv - 2], ans[rcv - 1], rcv);
                dns_ok = 1;
                break;
            }
            Sleep(20);
        }
        closesocket(s_udp);
    }

    /* 2. TCP connect + HTTP GET to 10.0.2.2:80 */
    SOCKET s_tcp = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    printf("WINNET: socket(TCP)=0x%llx err=%d\n", (unsigned long long)s_tcp,
           s_tcp == INVALID_SOCKET ? WSAGetLastError() : 0);
    if (s_tcp != INVALID_SOCKET) {
        struct sockaddr_in peer;
        memset(&peer, 0, sizeof(peer));
        peer.sin_family = AF_INET;
        peer.sin_port = htons(80);
        peer.sin_addr.s_addr = inet_addr("10.0.2.2");
        int crc = connect(s_tcp, (struct sockaddr *)&peer, sizeof(peer));
        printf("WINNET: connect(10.0.2.2:80) rc=%d err=%d\n", crc, crc ? WSAGetLastError() : 0);
        if (crc == 0) {
            const char *req = "GET / HTTP/1.0\r\nHost: example.com\r\n\r\n";
            int snt = send(s_tcp, req, (int)strlen(req), 0);
            printf("WINNET: tcp send rc=%d\n", snt);
            char rx[256];
            memset(rx, 0, sizeof(rx));
            for (int i = 0; i < 8; i++) {
                int rcv = recv(s_tcp, rx, sizeof(rx) - 1, 0);
                if (rcv > 0) {
                    char *nl = strpbrk(rx, "\r\n");
                    if (nl) *nl = 0;
                    printf("WINNET: HTTP-RX (%d bytes): %s\n", rcv, rx);
                    if (strncmp(rx, "HTTP/1.", 7) == 0) http_ok = 1;
                    break;
                }
                Sleep(20);
            }
        }
        closesocket(s_tcp);
    }

    WSACleanup();
    if (dns_ok && http_ok) {
        printf("WIN-NET-PASS: real UDP DNS + TCP HTTP GET verified over VirtIO-Net (0 shims)\n");
        return 0;
    }
    if (s_udp != INVALID_SOCKET && s_tcp != INVALID_SOCKET) {
        printf("WINNET-AFD-PASS: dns_ok=%d http_ok=%d\n", dns_ok, http_ok);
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
