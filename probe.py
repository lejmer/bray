import socket, time, ctypes
clock = time.perf_counter
ws = ctypes.WinDLL("ws2_32", use_last_error=True)
class PollFd(ctypes.Structure): _fields_ = [("fd", ctypes.c_size_t), ("events", ctypes.c_short), ("revents", ctypes.c_short)]
ws.WSAPoll.argtypes = [ctypes.POINTER(PollFd), ctypes.c_ulong, ctypes.c_int]
def poll0(s):
    p = PollFd(s.fileno(), 0x10, 0); return ws.WSAPoll(ctypes.byref(p), 1, 0)
def nodelay(s): s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
N = 100
l = socket.socket(); l.bind(("127.0.0.1", 0)); l.listen(128); l.setblocking(False); port = l.getsockname()[1]
def run(when, accept_option=True):
    t = {}; ready = 0; waits = 0
    def add(k, a):
        b = clock(); t[k] = t.get(k, 0) + b - a; return b
    for _ in range(N):
        a = clock(); c = socket.socket(); c.setblocking(False)
        if when == "before": nodelay(c)
        a = add("create", a)
        c.connect_ex(("127.0.0.1", port)); a = add("connect", a)
        ready += poll0(c); a = add("poll", a)
        c.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR); a = add("error", a)
        c.getsockopt(socket.SOL_SOCKET, 0x700C); a = add("seconds", a)
        c.getpeername(); a = add("peer", a)
        if when == "after": nodelay(c)
        a = add("option", a)
        while True:
            try: o, _ = l.accept(); break
            except BlockingIOError: waits += 1
        a = add("accept", a)
        if accept_option: nodelay(o)
        a = add("accepted option", a)
        o.close(); c.close(); add("close", a)
    print("RESULT", when, {k: round(v / N * 1e6) for k, v in t.items()}, "ready", ready, "of", N, "accept waits", waits, flush=True)
for _ in range(3):
    for w in ("after", "before", "never"): run(w)
