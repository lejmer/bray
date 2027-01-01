import socket, time, select
clock = time.perf_counter
N = 50
def run(blocking, both, any_address):
    l = socket.socket(socket.AF_INET6 if any_address else socket.AF_INET)
    if any_address:
        l.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 0); l.bind(("::", 0))
    else: l.bind(("127.0.0.1", 0))
    l.listen(128); port = l.getsockname()[1]
    t = dict(create=0, connect=0, wait=0, accept=0, close=0)
    for _ in range(N):
        a = clock(); c = socket.socket(); c.setblocking(blocking)
        b = clock(); t["create"] += b - a
        c.connect_ex(("127.0.0.1", port))
        d = clock(); t["connect"] += d - b
        if not blocking: select.select([], [c], [])
        e = clock(); t["wait"] += e - d
        o, _ = l.accept()
        f = clock(); t["accept"] += f - e
        if both: o.close(); c.close()
        else: c.close(); o.close()
        t["close"] += clock() - f
    print("blocking" if blocking else "non-blocking", "accepted first" if both else "client first", "::" if any_address else "127.0.0.1",
          {k: round(v / N * 1e6) for k, v in t.items()}, flush=True)
for b in (True, False):
    for first in (True, False):
        for any_address in (False, True): run(b, first, any_address)
