#!/usr/bin/env python3
"""Standalone socket-netdev peer for interactive QEMU runs.

Usage (two terminals, from repo root):
  1) py -3 tools\\net_peer.py        (this script: DHCP+ARP responder)
  2) the QEMU command using -netdev socket,id=n0,listen=:12345

The peer logic is shared with tools/boot_test.py (_net_peer); this
wrapper just runs it standalone for manual sessions. Stop with
Ctrl+C after QEMU exits (it returns when QEMU disconnects).
"""
import os
import sys
import threading

sys.path.insert(0, os.path.join(os.getcwd(), "tools"))

from boot_test import _net_peer  # noqa: E402

if __name__ == "__main__":
    print("net_peer: waiting for QEMU on 127.0.0.1:12345 (DHCP+ARP responder)...", flush=True)
    _net_peer(threading.Event())
    print("net_peer: QEMU disconnected; exiting", flush=True)
