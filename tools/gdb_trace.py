#!/usr/bin/env python3
"""Minimal GDB-stub client: breakpoint at the ring-3 trampoline and
single-step until fault/end. Launches QEMU itself (serial to file).

Usage: py -3 tools/gdb_trace.py [--steps N] [breakpoint VAs...]
Defaults: breakpoint 0x25000 (trampoline), step up to 400 insns.
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import time

# QEMU binary: $QEMU_BIN override, else qemu-system-x86_64 on PATH.
QEMU = os.environ.get("QEMU_BIN") or shutil.which("qemu-system-x86_64") or "qemu-system-x86_64"
ADDR_RE = re.compile(r"^0x[0-9a-fA-F]+$")


def checksum(payload: bytes) -> str:
    return f"{sum(payload) & 0xFF:02x}"


class Stub:
    def __init__(self, sock):
        self.sock = sock
        self.buf = b""

    def _read_packet(self):
        # packet: $...#xx ; skip '+'acks and stray data
        while True:
            if self.buf.startswith(b"+"):
                self.buf = self.buf[1:]
                continue
            if self.buf.startswith(b"$"):
                end = self.buf.index(b"#")
                payload = self.buf[1:end]
                self.buf = self.buf[end + 3:]  # skip #xx
                return payload.decode("utf-8", "replace")
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("gdb stub closed")
            self.buf += chunk

    def cmd(self, payload: str, timeout=30):
        self.sock.settimeout(timeout)
        pkt = f"${payload}#{checksum(payload.encode())}".encode()
        self.sock.sendall(b"+" + pkt)
        return self._read_packet()

    def regs(self):
        raw = self.cmd("g")
        # GDB sends each register as 16 hex chars in little-endian
        # byte order.
        vals = [
            int.from_bytes(bytes.fromhex(raw[i:i + 16]), "little")
            for i in range(0, len(raw) - 15, 16)
        ]
        return vals

    def rip_rsp(self):
        r = self.regs()
        return r[16], r[7]  # rip, rsp (x86_64 g packet order: r15..r8, rdi..rax, rip, eflags, cs..)


def main(argv) -> int:
    steps = 400
    hits_mode = False
    bps = []
    args = list(argv)
    it = iter(range(len(args)))
    for i in it:
        a = args[i]
        if a == "--steps":
            steps = int(args[i + 1])
            next(it)
        elif a == "--hits":
            hits_mode = True
        elif ADDR_RE.match(a):
            bps.append(int(a, 16))
    if not bps:
        bps = [0x25000]

    qargs = [
        QEMU, "-machine", "q35", "-m", "256M",
        "-drive", "if=pflash,format=raw,readonly=on,file=target/OVMF_CODE.fd",
        "-drive", "format=raw,file=target/esp.img,if=ide,index=0",
        "-drive", "format=raw,file=target/blk-test.img,if=none,id=blk0",
        "-device", "virtio-blk-pci,drive=blk0",
        "-netdev", "socket,id=n0,listen=:12345",
        "-device", "virtio-net-pci,netdev=n0",
        "-serial", "file:target/boot-serial.log",
        "-debugcon", "file:target/boot-debug.log",
        "-display", "none", "-no-reboot",
        "-gdb", "tcp:127.0.0.1:1235", "-S",
    ]
    proc = subprocess.Popen(qargs, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        sock = None
        for _ in range(50):
            try:
                sock = socket.create_connection(("127.0.0.1", 1235), timeout=2)
                break
            except OSError:
                time.sleep(0.5)
        if sock is None:
            print("could not connect to gdb stub")
            return 1
        stub = Stub(sock)
        print("initial stop:", stub.cmd("?"))
        for bp in bps:
            print(f"bp @{bp:#x}:", stub.cmd(f"Z1,{bp:x},1"))
        print("continue...")
        stop = stub.cmd("c", timeout=120)
        print("stop reply:", stop[:40])
        rip, rsp = stub.rip_rsp()
        print(f"hit bp rip={rip:#x} rsp={rsp:#x}")
        if hits_mode:
            for hit in range(steps):
                regs = stub.regs()
                names = ["rax","rbx","rcx","rdx","rsi","rdi","rbp","rsp","r8","r9","r10","r11","r12","r13","r14","r15"]
                detail = " ".join(f"{n}={regs[i]:#x}" for i, n in enumerate(names))
                print(f"hit{hit}: rip={regs[16]:#x} {detail}", flush=True)
                if regs[16] == 0xFFFFFFFF8005D752:
                    ist = stub.cmd("mffffffff800f4718,8")
                    print("  IST1 raw:", ist, "rsp=", hex(regs[7]), flush=True)
                if regs[16] == 0x25000:
                    tss = stub.cmd("mffffffff800f46f8,8")
                    print("  AT TRAMPOLINE TSS.RSP0 raw:", tss, flush=True)
                if regs[16] == 0xFFFFFFFF8005D791:
                    raw = stub.cmd(f"m{regs[7]:x},28")
                    words = [
                        int.from_bytes(bytes.fromhex(raw[i:i + 16]), "little")
                        for i in range(0, len(raw) - 15, 16)
                    ]
                    if len(words) >= 2 and words[1] in (0x1B, 0x18, 0x20):
                        print("  FRAME slots:", [hex(w) for w in words], "rsp=", hex(regs[7]), flush=True)
                        tss = stub.cmd("mffffffff800f46f8,8")
                        print("  TSS.RSP0 raw:", tss, flush=True)
                # Remove all bps, step once past, reinsert, continue.
                for bp in bps:
                    stub.cmd(f"z1,{bp:x},1")
                stub.cmd("s", timeout=30)
                for bp in bps:
                    stub.cmd(f"Z1,{bp:x},1")
                stop = stub.cmd("c", timeout=60)
                if not stop.startswith("T05"):
                    print("ended:", stop[:60])
                    break
            try:
                stub.cmd("k", timeout=3)
            except Exception:
                pass
            return 0
        for step in range(1, steps + 1):
            stop = stub.cmd("s", timeout=10)
            rip, rsp = stub.rip_rsp()
            print(f"step {step}: rip={rip:#x} rsp={rsp:#x} stop={stop[:12]}")
            if not stop.startswith("T05") and not stop.startswith("T02"):
                print(f"non-trap stop at step {step}: {stop}")
                break
            if rip == 0:
                print("rip==0 reached")
                break
        try:
            stub.cmd("k", timeout=3)
        except Exception:
            pass
        return 0
    finally:
        if proc.poll() is None:
            proc.kill()
        try:
            out = proc.communicate(timeout=5)[0].decode("utf-8", "replace")
            if out.strip():
                print("qemu:", out[-1000:])
        except Exception:
            pass


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
