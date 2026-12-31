"""Black-box DSU interoperability test. Only uses the Python standard library."""

import argparse
import contextlib
import math
import os
from pathlib import Path
import re
import select
import socket
import struct
import subprocess
import tempfile
import threading
import time
import zlib

VERSION, PORTS, DATA = range(0x100000, 0x100003)


def message(kind, body=b"", uid=0xDEADBEEF):
    raw = bytearray(struct.pack("<4sHHIII", b"DSUC", 1001, len(body) + 4, 0, uid, kind) + body)
    struct.pack_into("<I", raw, 8, zlib.crc32(raw))
    return raw


def receive(sock, kind, length):
    packet = sock.recv(1024)
    assert len(packet) == length, (kind, packet.hex())
    magic, ver, size, crc, server, tag = struct.unpack_from("<4sHHIII", packet)
    assert (magic, ver, size, tag) == (b"DSUS", 1001, length - 16, kind)
    assert crc == zlib.crc32(packet[:8] + bytes(4) + packet[12:])
    return server, packet


def client(port):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.connect(("127.0.0.1", port))
    sock.settimeout(2)
    return sock


def connected(port):
    with client(port) as sock:
        sock.send(message(PORTS, struct.pack("<iB", 1, 0)))
        return receive(sock, PORTS, 32)[1][21] == 2


def discover(sock):
    sock.send(message(VERSION))
    server, reply = receive(sock, VERSION, 24)
    assert reply[20:] == struct.pack("<Hxx", 1001)
    sock.send(message(PORTS, struct.pack("<i4B", 4, 2, 0, 1, 3)))
    slots = {}
    for _ in range(4):
        uid, info = receive(sock, PORTS, 32)
        assert uid == server
        slots[info[20]] = info[21:]
    assert sorted(slots) == list(range(4))
    assert all(slots[n] == bytes(11) for n in range(1, 4))
    assert slots[0][:3] == bytes([2, 2, 1]), slots
    assert slots[0][-1] == 0
    return server, slots[0][3:9]


@contextlib.contextmanager
def service(args, duration, *source):
    cmd = args.runner + [str(args.bin / args.daemon), *source, "--port", "0", "--seconds", str(duration)]
    proc = subprocess.Popen(cmd, stderr=subprocess.PIPE, text=True)
    try:
        for line in proc.stderr:
            m = re.search(r"listening on 127[.]0[.]0[.]1:(\d+)", line)
            if m:
                port = int(m.group(1))
                break
            print(line.rstrip())
        else:
            raise RuntimeError("server did not start")
        # Keep verbose output from filling the child's stderr pipe.
        def drain():
            for entry in proc.stderr:
                if not entry.startswith("DSU "):
                    print(entry.strip())
        reader = threading.Thread(target=drain, daemon=True)
        reader.start()
        for _ in range(20):
            if connected(port):
                break
            time.sleep(0.03)
        else:
            raise RuntimeError("virtual controller not connected")
        yield port
        proc.wait(timeout=duration + 5)
        reader.join(timeout=2)
        assert proc.returncode == 0, proc.returncode
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)


def multi_client(args):
    with service(args, 8, "--simulate", "demo") as port, client(port) as a, client(port) as b, client(port) as bad:
        uid, mac = discover(a)
        assert discover(b) == (uid, mac)
        malformed = message(DATA, bytes(8))
        malformed[8] ^= 32
        for invalid in [malformed, b"x", bytes(2048), message(PORTS, bytes(8)),
                        message(DATA, bytes([1, 1]) + mac), message(DATA, bytes([2, 0]) + bytes(6))]:
            bad.send(invalid)
        assert not select.select([bad], [], [], 0.15)[0]
        # Slot, all-pad and MAC registration from two ports on the same host.
        renew = message(DATA, bytes([1, 0]) + bytes(6))
        a.send(renew)
        a.send(message(DATA, bytes(8)))
        b.send(message(DATA, bytes([2, 0]) + mac))
        start = time.monotonic()
        last_renewal = start
        counts = {a: 0, b: 0}
        seen = {}
        last = {}
        while (elapsed := time.monotonic() - start) < 5.65:
            if time.monotonic() - last_renewal >= 1:
                a.send(renew)
                last_renewal = time.monotonic()
            for sock in select.select([a, b, bad], [], [], 0.1)[0]:
                assert sock is not bad
                server, packet = receive(sock, DATA, 100)
                assert server == uid and packet[20:24] == bytes([0, 2, 2, 1])
                assert packet[24:30] == mac and packet[31] == 1
                count = struct.unpack_from("<I", packet, 32)[0]
                assert packet[36:68] == bytes(4) + bytes([128] * 4) + bytes(24)
                t, x, y, z, pitch, yaw, roll = struct.unpack_from("<Q6f", packet, 68)
                assert math.isclose(x*x+y*y+z*z, 1, abs_tol=1e-5)
                assert all(math.isfinite(v) for v in (pitch, yaw, roll))
                if sock in seen:
                    prev_n, prev_t = seen[sock]
                    assert count > prev_n and t > prev_t
                seen[sock] = (count, t)
                counts[sock] += 1
                last[sock] = elapsed
        assert last[a] > 5.4 and 4.7 < last[b] < 5.3, last
        assert counts[a] > 200 and counts[b] > 200, counts
        print(f"Subscriptions passed: renewed {counts[a]}, expired {counts[b]} at {last[b]:.2f}s")


def replay(args):
    # Three independent report layouts with the same controls: left stick
    # up and left, D-pad up, B, L1, both triggers and guide.
    v1 = bytearray(32)
    v1[:2] = bytes.fromhex("04fe")
    v1[8:11] = bytes([8, 0x21, 4])
    struct.pack_into("<3h", v1, 11, 400, -200, 800)
    # Split yaw of -320 surrounds the inverted vertical stick.
    v1[17:25] = bytes([0, 0xc0, 0, 0xfe, 127, 127, 50, 200])
    struct.pack_into("<h", v1, 26, 200)
    struct.pack_into("<h", v1, 29, -250)

    f = bytearray(32)
    f[:3] = bytes.fromhex("5aa5ef")
    struct.pack_into("<4h", f, 3, -32768, 32767, 0, 0)
    f[11:17] = bytes([0x21, 4, 0, 8, 50, 200])
    v2 = bytearray([4]) + f[:31]
    struct.pack_into("<6h", v2, 18, 8192, -4096, 16384, -1024, 2048, 4096)
    # Old 6 Pro firmware uses Y,X,Z for DSU pitch,yaw,roll.
    struct.pack_into("<6h", f, 17, -164, 328, 820, 0, 0, 4757)
    f[-1] = sum(f[2:-1]) % 256
    segments = [
        ("54 1234", (v1, v1), [0.5, -1, 0.25, 90, 80, -30]),
        ("80 0000", (v2, v2[:30]), [0.25, -1, 0.5, 500, -1000, -250]),
        ("96 9068", (f, bytes(1) + f), [0, -1, 0, 20, -10, 50]),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "sample.txt"
        elapsed = 0
        with path.open("w", encoding="ascii") as capture:
            for info, frames, _ in segments:
                print(elapsed, "info", info, file=capture)
                for i in range(50):
                    print(elapsed, frames[i % 2].hex(), file=capture)
                    elapsed += 10_000
                print(elapsed, "disconnect", file=capture)
        name = ("Z:" + str(path).replace("/", "\\")) if args.runner else str(path)
        with service(args, 4, "--replay", name, "--loop", "--full-pad") as port, client(port) as sock:
            sock.send(message(DATA, bytes(8)))
            last = 0
            seen = []
            for _ in range(175):
                _, data = receive(sock, DATA, 100)
                assert data[36:44] == bytes([16, 0x47, 1, 0, 0, 255, 128, 128]), data.hex()
                assert data[54:56] == bytes([200, 50])
                t, *values = struct.unpack_from("<Q6f", data, 68)
                assert t > last
                last = t
                for info, _, expected in segments:
                    if all(math.isclose(a, b, abs_tol=1e-4) for a, b in zip(values, expected)):
                        if not seen or seen[-1] != info:
                            seen.append(info)
                        break
                else:
                    raise AssertionError(values)
            assert seen[:4] == ["54 1234", "80 0000", "96 9068", "54 1234"], seen
            print("Apex 4, 5 and 6 Pro replay, controls, physical units and loop passed")


def reconnect(args):
    with service(args, 6, "--simulate", "reconnect") as port, client(port) as sock:
        uid, mac = discover(sock)
        time.sleep(3.3)
        assert not connected(port)
        # A client may subscribe while the receiver is waiting for the pad.
        # No stale samples should arrive, then streaming must resume by itself.
        sock.send(message(DATA, bytes([1, 0]) + bytes(6)))
        assert not select.select([sock], [], [], 0.1)[0]
        server, sample = receive(sock, DATA, 100)
        assert server == uid and sample[24:30] == mac
        assert struct.unpack_from("<Q", sample, 68)[0] >= 4_000_000
        assert connected(port)
        print("Disconnect, subscription while offline and reattach passed")


def monitor(args):
    exe = "apex-dsuctl.exe" if args.wine or os.name == "nt" else "apex-dsuctl"
    cmd = args.runner + [str(args.bin / exe)]

    def control(*options):
        return subprocess.check_output(cmd + list(options), text=True, timeout=15)

    with service(args, 5, "--simulate", "stationary") as port:
        status = control("status", "--port", str(port))
        assert "slot 0 connected" in status, status
        bias = control("bias", "--seconds", "1", "--port", str(port))
        assert "--gyro-bias 0.0000,0.0000,0.0000" in bias, bias
        assert control("status", "--port", str(port)) == status
        print("Monitor and stationary calibration passed")

    if os.name == "nt" or args.wine:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as spare:
            spare.bind(("127.0.0.1", 0))
            port = spare.getsockname()[1]
        # Wine can keep the launching process's Unix stdout pipe open for
        # the child's lifetime. Wait for launcher exit instead of pipe EOF.
        launch = cmd + ["start", "--simulate", "--port", str(port)]
        subprocess.run(launch, check=True, stdout=subprocess.DEVNULL, timeout=30)
        try:
            assert "slot 0 connected" in control("status", "--port", str(port))
        finally:
            control("stop", "--port", str(port))
        print("Background start and stop passed")


def soak(args):
    """Emulate frequent Cemu renewals alongside a slower second subscriber."""
    with service(args, args.soak + 2, "--simulate", "--verbose") as port, client(port) as a, client(port) as b:
        subscribe = message(DATA, bytes(8))
        a.send(subscribe)
        b.send(subscribe)
        start = time.monotonic()
        renew = start
        counts = {a: 0, b: 0}
        gaps = {a: 0, b: 0}
        prev = {}
        while time.monotonic() - start < args.soak:
            if time.monotonic() - renew >= 1:
                b.send(subscribe)
                renew = time.monotonic()
            for sock in select.select([a, b], [], [], 0.1)[0]:
                _, data = receive(sock, DATA, 100)
                n = struct.unpack_from("<I", data, 32)[0]
                if sock in prev:
                    assert n > prev[sock]
                    gaps[sock] += n - prev[sock] - 1
                prev[sock] = n
                counts[sock] += 1
                if sock is a:
                    a.send(subscribe)
        for sock in (a,b):
            print(f"{counts[sock]} packets, {counts[sock]/args.soak:.2f} Hz, {gaps[sock]} missing")
            assert counts[sock] >= args.soak * 40 and not gaps[sock]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=Path("target/debug"))
    parser.add_argument("--wine", action="store_true", help="run Windows binaries under Wine")
    parser.add_argument("--soak", type=int, metavar="SECONDS", help="run a two-client load test instead")
    args = parser.parse_args()
    args.runner = ["wine"] if args.wine else []
    args.daemon = "apex-dsud.exe" if args.wine or os.name == "nt" else "apex-dsud"
    if args.soak:
        soak(args)
        return
    multi_client(args)
    replay(args)
    reconnect(args)
    monitor(args)


if __name__ == "__main__":
    main()
