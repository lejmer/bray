import socket, time, ctypes
clock = time.perf_counter
ws = ctypes.WinDLL("ws2_32", use_last_error=True)
class PollFd(ctypes.Structure): _fields_ = [("fd", ctypes.c_size_t), ("events", ctypes.c_short), ("revents", ctypes.c_short)]
ws.WSAPoll.argtypes = [ctypes.POINTER(PollFd), ctypes.c_ulong, ctypes.c_int]
def poll0(s):
    p = PollFd(s.fileno(), 0x10, 0); n = ws.WSAPoll(ctypes.byref(p), 1, 0); return n, hex(p.revents & 0xffff)
def error(s): return s.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR)
def seconds(s): return s.getsockopt(socket.SOL_SOCKET, 0x700C)
def peer(s):
    try: return s.getpeername()[1] > 0
    except OSError as e: return e.winerror
def own(s):
    try: return s.getsockname()[1] > 0
    except OSError as e: return e.winerror
CALLS = [error, seconds, poll0, peer, own]
def timed(f, s):
    a = clock(); r = f(s); return round((clock() - a) * 1e6), r
l = socket.socket(); l.bind(("127.0.0.1", 0)); l.listen(128); port = l.getsockname()[1]
for f in CALLS:
    total = 0; results = {}
    for _ in range(50):
        c = socket.socket(); c.setblocking(False); c.connect_ex(("127.0.0.1", port))
        us, r = timed(f, c); total += us; results[str(r)] = results.get(str(r), 0) + 1
        o, _ = l.accept(); o.close(); c.close()
    print("RESULT loopback", f.__name__, total // 50, results, flush=True)
# the way our code would work with a check that never waits
for mode in ("poll first", "options first"):
    total = 0; looks = 0
    for _ in range(50):
        c = socket.socket(); c.setblocking(False); a = clock(); c.connect_ex(("127.0.0.1", port))
        while True:
            looks += 1
            if mode == "poll first":
                if poll0(c)[0]: error(c); peer(c); break
                p = PollFd(c.fileno(), 0x10, 0); ws.WSAPoll(ctypes.byref(p), 1, 100)
            else:
                if error(c) == 0 and seconds(c) != -1 and peer(c): break
        total += clock() - a; o, _ = l.accept(); o.close(); c.close()
    print("RESULT", mode, round(total / 50 * 1e6), "looks", looks, flush=True)
# a closed port and a machine that never answers
l2 = socket.socket(); l2.bind(("127.0.0.1", 0)); closed = l2.getsockname()[1]; l2.close()
for name, to in (("closed port", ("127.0.0.1", closed)), ("no answer", ("192.0.2.1", 9))):
    for f in CALLS:
        c = socket.socket(); c.setblocking(False); c.connect_ex(to)
        print("RESULT", name, f.__name__, [timed(f, c) for _ in range(4)], flush=True); c.close()
