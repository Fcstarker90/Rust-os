#!/usr/bin/env python3
"""Autonomous WHPX desktop self-test (Commit #4)."""
import os
import socket
import subprocess
import time
from PIL import Image

QEMU = os.environ.get("QEMU_BIN", "C:/Program Files/qemu/qemu-system-x86_64.exe")
OUT_DIR = "target/final_review"
os.makedirs(OUT_DIR, exist_ok=True)


def save_png(ppm_path):
    png_path = ppm_path.replace(".ppm", ".png")
    im = Image.open(ppm_path)
    im.save(png_path)
    return im.size


def send_key(m, k, dt=0.10):
    m.sendall(f"sendkey {k}\n".encode())
    time.sleep(dt)


def move_rel(m, cur, tx, ty, steps=4):
    dx_total = tx - cur[0]
    dy_total = ty - cur[1]
    for i in range(steps):
        sx = int(dx_total * (i + 1) / steps) - int(dx_total * i / steps)
        sy = int(dy_total * (i + 1) / steps) - int(dy_total * i / steps)
        if sx or sy:
            m.sendall(f"mouse_move {sx} {sy}\n".encode())
            time.sleep(0.06)
    cur[0], cur[1] = tx, ty


def click(m, hold=0.22):
    m.sendall(b"mouse_button 1\n")
    time.sleep(hold)
    m.sendall(b"mouse_button 0\n")
    time.sleep(0.35)


def main():
    args = [
        QEMU, "-machine", "q35", "-cpu", "max", "-m", "1G",
        "-monitor", "tcp:127.0.0.1:4445,server,nowait",
        "-drive", "if=pflash,format=raw,readonly=on,file=target/OVMF_CODE.fd",
        "-drive", "format=raw,file=target/esp-release.img,if=ide,index=0",
        "-drive", "format=raw,file=target/blk-test.img,if=none,id=blk0",
        "-device", "virtio-blk-pci,drive=blk0",
        "-netdev", "socket,id=n0,listen=:5555",
        "-device", "virtio-net-pci,netdev=n0",
        "-serial", "tcp:127.0.0.1:4444,server,nowait",
        "-debugcon", "file:target/boot-debug.log",
        "-display", "none", "-no-reboot", "-accel", "whpx",
    ]
    proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    out = bytearray()
    sock = None
    boot_clicked = False
    tested = False
    t0 = time.time()
    deadline = t0 + 120
    try:
        while time.time() < deadline and proc.poll() is None:
            if sock is None:
                try:
                    sock = socket.create_connection(("127.0.0.1", 4444), timeout=2)
                    sock.settimeout(0.5)
                except OSError:
                    time.sleep(0.3)
                    continue
            try:
                d = sock.recv(65536)
                if d:
                    out += d
            except TimeoutError:
                pass
            except OSError:
                sock = None
                continue
            text = out.decode("utf-8", "replace")
            if "GDI: present_surface" in text and "STAGE3C: entering ring 3" in text and not boot_clicked:
                boot_clicked = True
                time.sleep(1.5)
                m = socket.create_connection(("127.0.0.1", 4445), timeout=5)
                m.sendall(b"mouse_move -220 -100\n")
                time.sleep(0.25)
                click(m, 0.3)
                m.close()
            if "SLINT: first frame presented" in text and not tested:
                tested = True
                boot_s = time.time() - t0
                print(f"WHPX desktop boot time: {boot_s:.1f}s")
                time.sleep(2.0)
                cur = [420, 300]
                m = socket.create_connection(("127.0.0.1", 4445), timeout=5)

                # 1. Smooth cursor sweep across wallpaper & 3-island dock (0 phantom clicks)
                for tx, ty in [(960, 540), (960, 1040), (200, 1040), (1700, 1040), (58, 60)]:
                    move_rel(m, cur, tx, ty, steps=5)
                # 2. Click Explorer icon -> capture clean C:\
                click(m)
                time.sleep(1.0)
                m.sendall(f"screendump {OUT_DIR}/explorer_clean_c.ppm\n".encode())
                time.sleep(0.7)
                save_png(f"{OUT_DIR}/explorer_clean_c.ppm")

                # 3. Click Terminal icon -> click fixed input bar -> launch STAGE3C.EXE
                move_rel(m, cur, 58, 162, steps=4)
                click(m)
                time.sleep(0.7)
                move_rel(m, cur, 500, 610, steps=4)
                click(m)
                time.sleep(0.35)
                for ch in ["s", "t", "a", "g", "e", "3", "c", "dot", "e", "x", "e", "ret"]:
                    send_key(m, ch, 0.11)
                time.sleep(5.0)
                m.sendall(f"screendump {OUT_DIR}/desktop_all_apps.ppm\n".encode())
                time.sleep(0.7)
                save_png(f"{OUT_DIR}/desktop_all_apps.ppm")

                # 4. Click inside live Wine 10.0 window to close it cleanly
                move_rel(m, cur, 420, 300, steps=4)
                click(m, 0.3)
                time.sleep(1.2)
                m.sendall(f"screendump {OUT_DIR}/desktop_after_close.ppm\n".encode())
                time.sleep(0.7)
                save_png(f"{OUT_DIR}/desktop_after_close.ppm")
                m.close()
                break
    finally:
        if proc.poll() is None:
            proc.kill()

    text = out.decode("utf-8", "replace")
    open("target/self-test-final.log", "w", encoding="utf-8", errors="replace").write(text)
    for pat in [
        "M1-PASS", "M2-PASS", "M3-PASS",
        "STAGE3A-PASS", "STAGE3B-WINE-PASS", "STAGE3C-GUI-PASS",
        "SLINT: first frame presented", "BUGCHECK", "S16:",
    ]:
        print(f"  {pat}: {text.count(pat)}")
    print(f"  overflow=0 count: {text.count('overflow=0')}")


if __name__ == "__main__":
    main()
