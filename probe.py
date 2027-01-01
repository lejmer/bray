import socket, time, select, ctypes
from ctypes import wintypes
clock = time.perf_counter
ws = ctypes.WinDLL("ws2_32", use_last_error=True); k = ctypes.WinDLL("kernel32")
class PollFd(ctypes.Structure): _fields_ = [("fd", ctypes.c_size_t), ("events", ctypes.c_short), ("revents", ctypes.c_short)]
ws.WSAPoll.argtypes = [ctypes.POINTER(PollFd), ctypes.c_ulong, ctypes.c_int]
k.SetHandleInformation.argtypes = [ctypes.c_size_t, ctypes.c_uint, ctypes.c_uint]
def poll(s, events, ms):
    p = PollFd(s.fileno(), events, 0); return ws.WSAPoll(ctypes.byref(p), 1, ms)
N = 50
def run(how, limit=-1, inherit=False):
    l = socket.socket(); l.bind(("127.0.0.1", 0)); l.listen(128); l.setblocking(False); port = l.getsockname()[1]
    t = dict(create=0, connect=0, connected=0, accept=0, close=0); misses = 0; waits = 0
    for _ in range(N):
        a = clock(); c = socket.socket(); c.setblocking(False)
        if inherit: k.SetHandleInformation(c.fileno(), 1, 0)
        b = clock(); t["create"] += b - a
        c.connect_ex(("127.0.0.1", port))
        d = clock(); t["connect"] += d - b
        while True:
            try: c.getpeername(); break
            except OSError: misses += 1
        e = clock(); t["connected"] += e - d
        while True:
            try: o, _ = l.accept(); break
            except BlockingIOError:
                waits += 1
                if how == "poll": poll(l, 0x100, limit)
                elif how == "select": select.select([l], [], [])
        f = clock(); t["accept"] += f - e
        o.close(); c.close(); t["close"] += clock() - f
    print("RESULT", how, limit, inherit, {x: round(v / N * 1e6) for x, v in t.items()}, "misses", misses, "waits", waits, flush=True)
for _ in range(2):
    run("spin"); run("select"); run("poll"); run("poll", 1000); run("poll", inherit=True)
