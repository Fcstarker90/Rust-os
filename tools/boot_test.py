#!/usr/bin/env python3
"""Drive a QEMU boot over a TCP serial socket for interactive triage.

Usage:
  py -3 tools/boot_test.py [--seconds N] [--gdb] [--gui] [--debug-kernel] [--debug-int] [--whpx] [shell commands...]

  --debug-int   pass -d int,cpu_reset -D target/qemu-debug.log (off by default;
                very noisy and slows TCG dramatically)
  --whpx         use Windows Hypervisor Platform acceleration (-accel whpx);
                if the guest wedges early, drop it (TCG is the fallback)

QEMU launches headless (OVMF pflash + ESP ide drive) at the monitor-selected
GOP mode (1920x1080 on QEMU's default VGA; -m 512M), serial is a TCP server on 127.0.0.1:4444, and a
QEMU monitor TCP socket on 127.0.0.1:4445 supports headless `screendump`
capture (`nc 127.0.0.1 4445` -> `screendump target/boot-screen.ppm`).
Pass --gui for an interactive SDL window (-display sdl); GUI mode uses
target/esp-release.img (release kernel) by default for usable software-
rendering speed -- build it with make_esp.py + the --release kernel, or
pass --debug-kernel to use the debug target/esp.img instead. The script
connects, skips the shell countdown, sends each command, collects serial
output + debugcon (port 0xE9) to target/boot-serial.log / target/boot-debug.log,
then kills QEMU. Exit code is QEMU's (killed = 0 for harness purposes).
"""
import contextlib
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time

# QEMU binary: $QEMU_BIN override, else qemu-system-x86_64 on PATH.
QEMU = os.environ.get("QEMU_BIN") or shutil.which("qemu-system-x86_64") or "qemu-system-x86_64"
SERIAL_PORT = 4444
GDB_PORT = 1235
NET_PORT = 12345
# QEMU monitor TCP socket (headless, -display none) used for automated
# `screendump` captures (writes a PPM of the live video RAM). Connect with
# `nc 127.0.0.1 4445` and run `screendump target/boot-screen.ppm`, then `quit`.
MONITOR_PORT = 4445

# --- Socket-netdev peer (DHCP + ARP responder) ---------------------
# This QEMU build's `user` (slirp) backend never answers DHCP/ARP
# (pcap-verified: discovers leave, nothing returns). The canonical
# harness therefore uses `-netdev socket,listen=` plus this peer:
# QEMU strips the Ethernet header on the socket (frames arrive as
# ethertype+payload, replies use the same stripped framing and
# QEMU synthesizes a zeroed header on RX — the guest driver repairs
# dst MAC at its boundary).
PEER_MAC = bytes.fromhex("525400123502")
PEER_IP = bytes([10, 0, 2, 2])
GUEST_IP = bytes([10, 0, 2, 15])


def _cksum(data: bytes) -> int:
    if len(data) % 2:
        data += b"\x00"
    s = sum(int.from_bytes(data[i:i + 2], "big") for i in range(0, len(data), 2))
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return (~s) & 0xFFFF


def _dhcp_reply(req: bytes, msg_type: int, guest_mac: bytes) -> bytes:
    xid = req[4:8]
    b = bytearray(300)
    b[0] = 2
    b[1] = 1
    b[2] = 6
    b[4:8] = xid
    b[10:12] = b"\x80\x00"  # broadcast flag
    b[16:20] = GUEST_IP  # yiaddr
    b[20:24] = PEER_IP  # siaddr
    b[28:34] = guest_mac  # chaddr
    b[236:240] = bytes([99, 130, 83, 99])
    opts = bytes([53, 1, msg_type, 54, 4]) + PEER_IP
    opts += bytes([1, 4, 255, 255, 255, 0])
    opts += bytes([3, 4]) + PEER_IP
    opts += bytes([6, 4, 10, 0, 2, 3])
    opts += b"\xff"
    b[240:240 + len(opts)] = opts
    udp_len = 8 + len(b)
    udp = struct.pack(">HHHH", 67, 68, udp_len, 0) + bytes(b)
    pseudo = PEER_IP + b"\xff\xff\xff\xff" + bytes([0, 17]) + struct.pack(">H", udp_len)
    c = _cksum(pseudo + udp) or 0xFFFF
    udp = udp[:6] + struct.pack(">H", c) + udp[8:]
    ip = struct.pack(">BBHHHBBH", 0x45, 0, 20 + udp_len, 1, 0x4000, 64, 17, 0)
    ip += PEER_IP + b"\xff\xff\xff\xff"
    ip = ip[:10] + struct.pack(">H", _cksum(ip)) + ip[12:]
    return b"\x08\x00" + ip + udp


def _ipv4_udp_reply(src_ip: bytes, src_port: int, dst_ip: bytes, dst_port: int, payload: bytes) -> bytes:
    udp_len = 8 + len(payload)
    udp = struct.pack(">HHHH", src_port, dst_port, udp_len, 0) + payload
    ip = struct.pack(">BBHHHBBH", 0x45, 0, 20 + udp_len, 2, 0x4000, 64, 17, 0)
    ip += src_ip + dst_ip
    ip = ip[:10] + struct.pack(">H", _cksum(ip)) + ip[12:]
    return b"\x08\x00" + ip + udp


def _tcp_reply(src_ip: bytes, src_port: int, dst_ip: bytes, dst_port: int,
               seq: int, ack: int, flags: int, payload: bytes = b"") -> bytes:
    tcp = struct.pack(">HHLLBBHHH", src_port, dst_port, seq, ack, (5 << 4), flags, 65535, 0, 0) + payload
    pseudo = src_ip + dst_ip + struct.pack(">BBH", 0, 6, len(tcp))
    csum = _cksum(pseudo + tcp)
    tcp = tcp[:16] + struct.pack(">H", csum) + tcp[18:]
    ip = struct.pack(">BBHHHBBH", 0x45, 0, 20 + len(tcp), 3, 0x4000, 64, 6, 0)
    ip += src_ip + dst_ip
    ip = ip[:10] + struct.pack(">H", _cksum(ip)) + ip[12:]
    return b"\x08\x00" + ip + tcp


def _dns_reply(query: bytes, answer_ip: bytes) -> bytes | None:
    if len(query) < 12:
        return None
    txid = query[0:2]
    # Walk QNAME from offset 12
    pos = 12
    while pos < len(query):
        ln = query[pos]
        pos += 1
        if ln == 0:
            break
        pos += ln
    if pos + 4 > len(query):
        return None
    qend = pos + 4
    hdr = txid + struct.pack(">HHHHH", 0x8180, 1, 1, 0, 0)
    qsec = query[12:qend]
    ans = struct.pack(">HHHLH", 0xC00C, 1, 1, 60, 4) + answer_ip
    return hdr + qsec + ans


def _net_peer(stop: threading.Event):
    conn = None
    while not stop.is_set():
        try:
            conn = socket.create_connection(("127.0.0.1", NET_PORT), timeout=2)
            break
        except OSError:
            time.sleep(0.3)
    if conn is None:
        return
    conn.settimeout(None)
    f = conn.makefile("rb")
    tcp_seq = 1000
    try:
        while not stop.is_set():
            hdr = f.read(4)
            if len(hdr) < 4:
                return
            (n,) = struct.unpack(">I", hdr)
            frame = f.read(n)
            if len(frame) < n:
                return
            if n >= 30 and frame[0:2] == b"\x08\x06" and frame[8:10] == b"\x00\x01":
                spa = frame[16:20]
                tha_mac = frame[10:16]
                tpa = frame[26:30]
                reply = (
                    b"\x08\x06"
                    + b"\x00\x01\x08\x00\x06\x04\x00\x02"
                    + PEER_MAC
                    + tpa
                    + tha_mac
                    + spa
                )
                conn.sendall(struct.pack(">I", len(reply)) + reply)
            elif n >= 42 and frame[0:2] == b"\x08\x00" and frame[2] == 0x45 and frame[11] == 17:
                src_ip = frame[14:18]
                dst_ip = frame[18:22]
                udp = frame[2 + 20:]  # stripped: ethertype(2) + IP(20) + UDP
                if len(udp) >= 8:
                    src_port, dst_port = struct.unpack(">HH", udp[0:4])
                    if len(udp) >= 8 + 240 and dst_port == 67:
                        dhcp = udp[8:]
                        if len(dhcp) >= 243 and dhcp[242] == 1:
                            guest_mac = dhcp[28:34]
                            reply = _dhcp_reply(dhcp, 2, guest_mac)
                            conn.sendall(struct.pack(">I", len(reply)) + reply)
                        elif len(dhcp) >= 243 and dhcp[242] == 3:
                            guest_mac = dhcp[28:34]
                            reply = _dhcp_reply(dhcp, 5, guest_mac)
                            conn.sendall(struct.pack(">I", len(reply)) + reply)
                    elif dst_port == 53:
                        dns_q = udp[8:]
                        ans = _dns_reply(dns_q, PEER_IP)
                        if ans is not None:
                            reply = _ipv4_udp_reply(dst_ip, 53, src_ip, src_port, ans)
                            conn.sendall(struct.pack(">I", len(reply)) + reply)
            elif n >= 42 and frame[0:2] == b"\x08\x00" and frame[2] == 0x45 and frame[11] == 6:
                src_ip = frame[14:18]
                dst_ip = frame[18:22]
                tcp = frame[2 + 20:]
                if len(tcp) >= 20:
                    src_port, dst_port, seq, ack, data_off_res, flags = struct.unpack(">HHLLBB", tcp[0:14])
                    hdr_len = ((data_off_res >> 4) & 0xF) * 4
                    payload = tcp[hdr_len:]
                    if dst_port == 80:
                        if flags & 0x02:  # SYN
                            tcp_seq = 1000
                            reply = _tcp_reply(dst_ip, 80, src_ip, src_port, tcp_seq, seq + 1, 0x12)
                            tcp_seq += 1
                            conn.sendall(struct.pack(">I", len(reply)) + reply)
                        elif len(payload) > 0:
                            body = b"HTTP/1.0 200 OK\r\nContent-Length: 14\r\n\r\nHello Rust-OS!"
                            ack_pkt = _tcp_reply(dst_ip, 80, src_ip, src_port, tcp_seq, seq + len(payload), 0x10)
                            conn.sendall(struct.pack(">I", len(ack_pkt)) + ack_pkt)
                            data_pkt = _tcp_reply(dst_ip, 80, src_ip, src_port, tcp_seq, seq + len(payload), 0x18, body)
                            tcp_seq += len(body)
                            conn.sendall(struct.pack(">I", len(data_pkt)) + data_pkt)
                        elif flags & 0x01:  # FIN
                            reply = _tcp_reply(dst_ip, 80, src_ip, src_port, tcp_seq, seq + 1, 0x11)
                            tcp_seq += 1
                            conn.sendall(struct.pack(">I", len(reply)) + reply)
    except (OSError, ValueError):
        return
    finally:
        with contextlib.suppress(OSError):
            conn.close()


def strip_ansi(text: str) -> str:
    return re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text)


def main(argv) -> int:
    seconds = 40
    gdb = False
    gui = False
    fullscreen = False
    debug_kernel = False
    debug_int = False
    whpx = False
    gtasa_go = False
    commands = []
    it = iter(range(len(argv)))
    for i in it:
        a = argv[i]
        if a == "--seconds":
            seconds = int(argv[i + 1])
            next(it)
        elif a == "--gdb":
            gdb = True
        elif a == "--gdb-stop":
            gdb = True
            commands.append("__GDB_STOP__")
        elif a == "--gui":
            gui = True
        elif a == "--fullscreen":
            # SDL full-screen: 1920x1080 presented 1:1 with no
            # window-titlebar downscaling blur. Implies --gui.
            gui = True
            fullscreen = True
        elif a == "--debug-kernel":
            debug_kernel = True
        elif a == "--debug-int":
            # Interrupt/reset tracing (-d int,cpu_reset). Very noisy and
            # slows TCG dramatically; opt-in only for triage.
            debug_int = True
        elif a == "--whpx":
            # Hardware acceleration via Windows Hypervisor Platform.
            # Note: legacy PIC + virtio can stall under WHPX; if the
            # guest wedges early, retry with TCG (drop --whpx) or add
            # -global i440fx.kernel-irqchip=off (not wired here).
            whpx = True
        elif a == "--gtasa-go":
            # Optional large-disk GTA San Andreas mode (-m 2G + target/blk-gtasa.img).
            gtasa_go = True
        elif a.startswith("@"):
            with open(a[1:], encoding="utf-8") as f:
                commands.extend(
                    line.strip() for line in f if line.strip() and not line.startswith("#")
                )
        else:
            commands.append(a)
    gdb_stop = "__GDB_STOP__" in commands
    commands = [c for c in commands if c != "__GDB_STOP__"]

    # VirtIO-Blk test disk: FAT32 superfloppy (tools/make_blk.py).
    import os

    if not os.path.exists("target/blk-test.img"):
        from make_blk import write_image

        write_image("target/blk-test.img")
        print("created target/blk-test.img (FAT32)", flush=True)

    # 512 MiB: headroom for a 1920x1080 32-bpp double buffer (~15.8 MiB)
    # plus the kernel heap, frame allocator, and GOP MMIO mapping.
    display_arg = ["-display", "sdl"] if gui else ["-display", "none"]
    if fullscreen:
        display_arg += ["-full-screen"]
    # GUI runs default to the release-kernel ESP (software rendering at
    # opt-level 0 under TCG is unusably slow); --debug-kernel opts back
    # into target/esp.img. Headless runs keep using target/esp.img.
    esp_img = "target/esp.img"
    if gui and not debug_kernel:
        if os.path.exists("target/esp-release.img"):
            esp_img = "target/esp-release.img"
        else:
            print("warning: target/esp-release.img not found; falling back "
                  "to debug target/esp.img (build release ESP for GUI)", flush=True)
    ram_size = "2G" if gtasa_go else "1G"
    blk_img = "target/blk-gtasa.img" if gtasa_go else "target/blk-test.img"
    args = [
        QEMU,
        "-machine", "q35",
        "-cpu", "max",
        "-m", ram_size,
        # Headless monitor socket for automated screendump (connect with
        # `nc 127.0.0.1:4445`, run `screendump <file>.ppm`, then `quit`).
        "-monitor", f"tcp:127.0.0.1:{MONITOR_PORT},server,nowait",
        # QMP socket kept for scripted monitor/QMP control; pointer
        # injection is relative-only via HMP mouse_move (PS/2 path).
        "-qmp", "tcp:127.0.0.1:4446,server,nowait",
        "-drive", "if=pflash,format=raw,readonly=on,file=target/OVMF_CODE.fd",
        "-drive", f"format=raw,file={esp_img},if=ide,index=0",
        "-drive", f"format=raw,file={blk_img},if=none,id=blk0",
        "-device", "virtio-blk-pci,drive=blk0",
        "-netdev", f"socket,id=n0,listen=:{NET_PORT}",
        "-device", "virtio-net-pci,netdev=n0",
        # No usb-tablet/xHCI: the guest drives PS/2 only (IRQ12 +
        # cli-bracketed poll drains). A tablet device only splits host
        # pointer events between two stacks the guest half-consumes.
        "-object", "filter-dump,id=f1,netdev=n0,file=target/net.pcap",
        "-serial", f"tcp:127.0.0.1:{SERIAL_PORT},server,nowait",
        "-debugcon", "file:target/boot-debug.log",
    ] + display_arg + [
        "-no-reboot",
    ]
    if debug_int:
        args += ["-d", "int,cpu_reset", "-D", "target/qemu-debug.log"]
    if whpx:
        args += ["-accel", "whpx"]
    if gdb:
        args += ["-gdb", f"tcp::127.0.0.1:{GDB_PORT}"]
        if gdb_stop:
            args.append("-S")
    print("launch:", " ".join(args[1:]), flush=True)
    peer_stop = threading.Event()
    peer = threading.Thread(target=_net_peer, args=(peer_stop,), daemon=True)
    peer.start()
    proc = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    deadline = time.time() + seconds
    sock = None
    out = bytearray()
    sent = 0
    skipped_countdown = False
    while time.time() < deadline:
        if sock is None:
            try:
                sock = socket.create_connection(("127.0.0.1", SERIAL_PORT), timeout=2)
                sock.settimeout(0.5)
                print("connected to serial socket", flush=True)
            except OSError:
                if proc.poll() is not None:
                    print("qemu exited early:", proc.returncode)
                    break
                time.sleep(0.5)
                continue
        try:
            data = sock.recv(65536)
            if data:
                out += data
        except TimeoutError:
            pass
        except OSError:
            sock = None
            continue
        text = out.decode("utf-8", "replace")
        if not skipped_countdown and "Shell>" in text:
            skipped_countdown = True
        if skipped_countdown and sent < len(commands):
            cmd = commands[sent]
            print(f">>> {cmd}", flush=True)
            sock.sendall((cmd + "\r\n").encode())
            sent += 1
            time.sleep(1.0)
        if proc.poll() is not None:
            break
    if proc.poll() is None:
        proc.kill()
    peer_stop.set()
    try:
        qout = proc.communicate(timeout=5)[0].decode("utf-8", "replace")
    except Exception:
        qout = ""
    log = strip_ansi(out.decode("utf-8", "replace"))
    with open("target/boot-serial.log", "w", encoding="utf-8") as f:
        f.write(log)
    print("--- serial (ansi-stripped) ---")
    print(log[-6000:])
    if qout.strip():
        print("--- qemu stdout ---")
        print(qout[-2000:])
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
