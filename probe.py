import socket, time, ctypes
from ctypes import wintypes as w
clock = time.perf_counter
ws = ctypes.WinDLL("ws2_32", use_last_error=True); k = ctypes.WinDLL("kernel32", use_last_error=True)
class PollFd(ctypes.Structure): _fields_ = [("fd", ctypes.c_size_t), ("events", ctypes.c_short), ("revents", ctypes.c_short)]
class Overlapped(ctypes.Structure): _fields_ = [("a", ctypes.c_size_t), ("b", ctypes.c_size_t), ("c", ctypes.c_size_t), ("event", ctypes.c_void_p)]
ws.WSAPoll.argtypes = [ctypes.POINTER(PollFd), ctypes.c_ulong, ctypes.c_int]
ws.WSAIoctl.argtypes = [ctypes.c_size_t, w.DWORD, ctypes.c_void_p, w.DWORD, ctypes.c_void_p, w.DWORD, ctypes.POINTER(w.DWORD), ctypes.c_void_p, ctypes.c_void_p]
k.CreateEventW.restype = ctypes.c_void_p; k.CreateEventW.argtypes = [ctypes.c_void_p, w.BOOL, w.BOOL, ctypes.c_void_p]
k.WaitForSingleObject.argtypes = [ctypes.c_void_p, w.DWORD]; k.CloseHandle.argtypes = [ctypes.c_void_p]
TYPE = ctypes.WINFUNCTYPE(w.BOOL, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, w.DWORD, ctypes.c_void_p, ctypes.POINTER(Overlapped), use_last_error=True)
def connect_ex_function(s):
    g = (ctypes.c_byte * 16).from_buffer_copy(bytes.fromhex("b907a225f3dd60468ee976e58c74063e")); p = ctypes.c_void_p(); n = w.DWORD()
    assert ws.WSAIoctl(s.fileno(), 0xC8000006, g, 16, ctypes.byref(p), 8, ctypes.byref(n), None, None) == 0
    return TYPE(p.value)
def poll(s, ms):
    p = PollFd(s.fileno(), 0x10, 0); return ws.WSAPoll(ctypes.byref(p), 1, ms)
def error(s): return s.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR)
def seconds(s): return s.getsockopt(socket.SOL_SOCKET, 0x700C)
l = socket.socket(); l.bind(("127.0.0.1", 0)); l.listen(128); port = l.getsockname()[1]
address = (ctypes.c_ubyte * 16)(2, 0, port >> 8, port & 255, 127, 0, 0, 1)
f = connect_ex_function(l); N = 400
def by_connect(c): c.connect_ex(("127.0.0.1", port))
def overlapped(c, how):
    c.bind(("127.0.0.1", 0)); o = Overlapped(0, 0, 0, k.CreateEventW(None, 1, 0, None)); ctypes.set_last_error(0)
    r = f(c.fileno(), address, 16, None, 0, None, ctypes.byref(o)); assert r or ctypes.get_last_error() == 997, ctypes.get_last_error()
    if how == "event": assert k.WaitForSingleObject(o.event, 5000) == 0
    else:
        while not poll(c, 100): pass
    assert ws.setsockopt(ctypes.c_size_t(c.fileno()), 0xffff, 0x7010, None, 0) == 0, ctypes.get_last_error()
    k.CloseHandle(o.event)
WAYS = {
 "connect, poll, error, peer, send": lambda c: (by_connect(c), poll(c, 100), error(c), c.getpeername(), c.send(b"x")),
 "connect, poll, seconds, send": lambda c: (by_connect(c), poll(c, 100), seconds(c), c.send(b"x")),
 "ConnectEx, event, error, peer, send": lambda c: (overlapped(c, "event"), error(c), c.getpeername(), c.send(b"x")),
 "ConnectEx, poll, error, peer, send": lambda c: (overlapped(c, "poll"), error(c), c.getpeername(), c.send(b"x")),
}
for _ in range(3):
    for name, way in WAYS.items():
        times = []
        for _ in range(N):
            c = socket.socket(); c.setblocking(False); a = clock(); way(c); times.append(clock() - a); o, _ = l.accept(); o.close(); c.close()
        times.sort(); print("RESULT", name, "| median", round(times[N // 2] * 1e6), "mean", round(sum(times) / N * 1e6), "longest", round(times[-1] * 1e6), "over 2 ms:", sum(t > .002 for t in times), "of", N, flush=True)
