import socket
a = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); a.bind(("127.0.0.1", 0))
b = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
def send(*m):
    for x in m: b.sendto(x, a.getsockname())
def got(*sizes):
    r = a.recvmsg_into([bytearray(n) for n in sizes]); return r[0], hex(r[2])
send(b"lost", b"", b"end"); print("RESULT empty buffer", got(0), got(0), got(4))
send(b"", b"end"); print("RESULT one byte for an empty datagram", got(1), got(4))
send(b"lost", b"", b"abcd", b"abcde", b"abcdef", b"end")
print("RESULT extra byte", got(0, 1), got(0, 1), got(4, 1), got(4, 1), got(4, 1), got(4, 1))
