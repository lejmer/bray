#define _WIN32_WINNT 0x0A00
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <process.h>
#define CLIENTS 3
static volatile LONG stop_all, slow_clients;
static struct sockaddr_in server_address;
static HANDLE port;

static DWORD set(SOCKET s, UINT16 events, UINT8 op, UINT8 trigger) {
    SOCK_NOTIFY_REGISTRATION r = {0};
    r.socket = s; r.completionKey = (PVOID)(ULONG_PTR)s; r.eventFilter = events; r.operation = op; r.triggerFlags = trigger;
    DWORD code = ProcessSocketNotifications(port, 1, &r, 0, 0, NULL, NULL);
    return code ? code : r.registrationResult;
}
/* Returns the events, 0 for none. */
static DWORD take(DWORD ms) {
    OVERLAPPED_ENTRY e[8]; UINT32 n = 0;
    DWORD code = ProcessSocketNotifications(port, 0, NULL, ms, 8, e, &n);
    if (code || !n) return 0;
    DWORD all = 0; for (UINT32 i = 0; i < n; i++) all |= SocketNotificationRetrieveEvents(&e[i]);
    return all | 0x80000000u;
}
static SOCKET udp(void) {
    SOCKET s = socket(AF_INET, SOCK_DGRAM, 0); struct sockaddr_in a = {0};
    a.sin_family = AF_INET; a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(s, (void *)&a, sizeof a)) { printf("bind %d\n", WSAGetLastError()); exit(2); }
    return s;
}
static unsigned __stdcall client(void *unused) {
    SOCKET s = udp(); DWORD limit = 3000; char b[2] = {1, 2};
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, (void *)&limit, sizeof limit);
    connect(s, (void *)&server_address, sizeof server_address);
    unsigned x = (unsigned)(ULONG_PTR)s * 2654435761u | 1; while (!stop_all) { x ^= x << 13; x ^= x >> 17; x ^= x << 5; for (volatile unsigned i = 0; i < x % 8000; i++); send(s, b, 2, 0); if (recv(s, b, 2, 0) < 0 && !stop_all) InterlockedIncrement(&slow_clients); }
    closesocket(s); return 0;
}
enum { EDGE, ONESHOT, EDGE_AGAIN };
static void load(int mode, int seconds) {
    static const char *names[] = {"edge persistent", "level one-shot", "edge, enabled again"};
    port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 0);
    SOCKET s = udp(); int length = sizeof server_address; u_long yes = 1; HANDLE t[CLIENTS];
    getsockname(s, (void *)&server_address, &length); ioctlsocket(s, FIONBIO, &yes);
    UINT8 edge = SOCK_NOTIFY_TRIGGER_PERSISTENT | SOCK_NOTIFY_TRIGGER_EDGE, once = SOCK_NOTIFY_TRIGGER_ONESHOT | SOCK_NOTIFY_TRIGGER_LEVEL;
    if (mode != ONESHOT) printf("register %lu\n", set(s, SOCK_NOTIFY_REGISTER_EVENT_IN | SOCK_NOTIFY_REGISTER_EVENT_OUT, SOCK_NOTIFY_OP_ENABLE, edge));
    stop_all = 0; slow_clients = 0;
    for (int i = 0; i < CLIENTS; i++) t[i] = (HANDLE)_beginthreadex(NULL, 0, client, NULL, 0, NULL);
    ULONGLONG end = GetTickCount64() + seconds * 1000ull; long long served = 0, waits = 0, lost = 0, vain = 0, idle = 0;
    while (GetTickCount64() < end) {
        struct sockaddr_in from; int fl = sizeof from; char b[2];
        if (recvfrom(s, b, 2, 0, (void *)&from, &fl) >= 0) { sendto(s, b, 2, 0, (void *)&from, fl); served++; continue; }
        if (WSAGetLastError() == WSAECONNRESET) continue;
        waits++;
        DWORD code = 0;
        if (mode == ONESHOT) code = set(s, SOCK_NOTIFY_REGISTER_EVENT_IN, SOCK_NOTIFY_OP_ENABLE, once);
        if (mode == EDGE_AGAIN) code = set(s, SOCK_NOTIFY_REGISTER_EVENT_IN | SOCK_NOTIFY_REGISTER_EVENT_OUT, SOCK_NOTIFY_OP_ENABLE, edge);
        if (code) { printf("enable %lu\n", code); break; }
        DWORD events = take(1000);
        char peek[2]; int there = recv(s, peek, 2, MSG_PEEK) >= 0 || WSAGetLastError() == WSAEMSGSIZE;
        if (!events) { if (there) lost++; else idle++; } else if (!there) vain++;
    }
    stop_all = 1; WaitForMultipleObjects(CLIENTS, t, TRUE, 10000);
    printf("%s: served %lld waits %lld LOST %lld idle %lld vain %lld slow clients %ld\n", names[mode], served, waits, lost, idle, vain, slow_clients);
    fflush(stdout); closesocket(s); CloseHandle(port);
}
static void tcp(SOCKET *near_end, SOCKET *far_end) {
    SOCKET l = socket(AF_INET, SOCK_STREAM, 0); struct sockaddr_in a = {0}; int n = sizeof a; u_long yes = 1;
    a.sin_family = AF_INET; a.sin_addr.s_addr = htonl(INADDR_LOOPBACK); bind(l, (void *)&a, sizeof a); listen(l, 1); getsockname(l, (void *)&a, &n);
    *near_end = socket(AF_INET, SOCK_STREAM, 0); connect(*near_end, (void *)&a, sizeof a); *far_end = accept(l, NULL, NULL); closesocket(l); ioctlsocket(*near_end, FIONBIO, &yes);
}
static void fill(SOCKET s) { static char b[65536]; for (;;) { if (send(s, b, sizeof b, 0) < 0) { Sleep(50); if (send(s, b, 1, 0) < 0) return; } } }
#define IN_ SOCK_NOTIFY_REGISTER_EVENT_IN
#define OUT_ SOCK_NOTIFY_REGISTER_EVENT_OUT
#define HUP_ SOCK_NOTIFY_REGISTER_EVENT_HANGUP
static void details(void) {
    SOCKET a, b; UINT8 once = SOCK_NOTIFY_TRIGGER_ONESHOT | SOCK_NOTIFY_TRIGGER_LEVEL; struct linger hard = {1, 0}; DWORD c, e;
    printf("bits IN %x OUT %x HANGUP %x; event IN %x OUT %x HANGUP %x ERR %x REMOVE %x\n", IN_, OUT_, HUP_, SOCK_NOTIFY_EVENT_IN, SOCK_NOTIFY_EVENT_OUT, SOCK_NOTIFY_EVENT_HANGUP, SOCK_NOTIFY_EVENT_ERR, SOCK_NOTIFY_EVENT_REMOVE);
    port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 0);
    tcp(&a, &b); c = set(a, IN_, SOCK_NOTIFY_OP_ENABLE, once); e = take(100); printf("1 IN on a quiet socket: %lu, %x (want none)\n", c, e);
    c = set(a, IN_ | OUT_, SOCK_NOTIFY_OP_ENABLE, once); e = take(100); printf("2 add OUT while IN is enabled: %lu, %x (want OUT)\n", c, e);
    e = take(100); printf("3 after the one shot: %x (want none)\n", e);
    send(b, "x", 1, 0); e = take(100); printf("4 data while disabled: %x (want none)\n", e);
    c = set(a, IN_, SOCK_NOTIFY_OP_ENABLE, once); e = take(100); printf("5 enable with data there: %lu, %x (want IN)\n", c, e);
    c = set(a, OUT_, SOCK_NOTIFY_OP_ENABLE, once); DWORD c2 = set(a, IN_ | OUT_, SOCK_NOTIFY_OP_ENABLE, once); e = take(100); DWORD e2 = take(100); printf("6 enable twice with a queued notice: %lu %lu, %x then %x\n", c, c2, e, e2);
    closesocket(a); closesocket(b); e = take(50); printf("7 after close: %x\n", e);
    tcp(&a, &b); shutdown(b, SD_SEND); Sleep(50); c = set(a, IN_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("8 IN after the other end finished: %lu, %x\n", c, e);
    c = set(a, IN_ | HUP_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("9 IN|HANGUP after that: %lu, %x\n", c, e);
    fill(a); c = set(a, OUT_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("10 OUT, full, after that: %lu, %x (want none)\n", c, e);
    c = set(a, OUT_ | HUP_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("11 OUT|HANGUP, full: %lu, %x\n", c, e);
    c = set(a, OUT_, SOCK_NOTIFY_OP_ENABLE, once); setsockopt(b, SOL_SOCKET, SO_LINGER, (void *)&hard, sizeof hard); closesocket(b); e = take(500); printf("12 OUT, full, when the other end aborts: %lu, %x\n", c, e);
    c = set(a, OUT_, SOCK_NOTIFY_OP_ENABLE, once); e = take(500); printf("13 OUT enabled after the abort: %lu, %x\n", c, e); closesocket(a);
    tcp(&a, &b); c = set(a, IN_, SOCK_NOTIFY_OP_ENABLE, once); setsockopt(b, SOL_SOCKET, SO_LINGER, (void *)&hard, sizeof hard); closesocket(b); e = take(500); printf("14 IN when the other end aborts: %lu, %x\n", c, e);
    c = set(a, IN_, SOCK_NOTIFY_OP_ENABLE, once); e = take(500); printf("15 IN enabled after the abort: %lu, %x\n", c, e); closesocket(a);
    for (int late = 0; late < 2; late++) {
        SOCKET l = socket(AF_INET, SOCK_STREAM, 0); struct sockaddr_in to = {0}; int n = sizeof to; u_long yes = 1;
        to.sin_family = AF_INET; to.sin_addr.s_addr = htonl(INADDR_LOOPBACK); bind(l, (void *)&to, sizeof to); getsockname(l, (void *)&to, &n); closesocket(l);
        a = socket(AF_INET, SOCK_STREAM, 0); ioctlsocket(a, FIONBIO, &yes); connect(a, (void *)&to, sizeof to); if (late) Sleep(4000);
        c = set(a, OUT_, SOCK_NOTIFY_OP_ENABLE, once); e = take(5000); printf("16 OUT of a refused connection, enabled %s: %lu, %x\n", late ? "after" : "before", c, e); closesocket(a);
    }
    SOCKET l = socket(AF_INET, SOCK_STREAM, 0); struct sockaddr_in at = {0}; int n = sizeof at; at.sin_family = AF_INET; at.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    bind(l, (void *)&at, sizeof at); listen(l, 8); getsockname(l, (void *)&at, &n); c = set(l, IN_, SOCK_NOTIFY_OP_ENABLE, once); a = socket(AF_INET, SOCK_STREAM, 0); connect(a, (void *)&at, sizeof at); e = take(500); printf("17 IN of a listener: %lu, %x\n", c, e);
    closesocket(l); closesocket(a);
    tcp(&a, &b); shutdown(a, SD_SEND); c = set(a, IN_ | HUP_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("19 IN|HANGUP after the own end finished: %lu, %x (want none)\n", c, e); closesocket(a); closesocket(b);
    { SOCKET u = udp(), gone = udp(); struct sockaddr_in to = {0}; int k = sizeof to; u_long yes = 1; char x[2] = {0}; getsockname(gone, (void *)&to, &k); closesocket(gone); ioctlsocket(u, FIONBIO, &yes);
      sendto(u, x, 1, 0, (void *)&to, sizeof to); Sleep(50); c = set(u, IN_ | HUP_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("20 UDP after an unreachable port: %lu, %x\n", c, e);
      int r = recv(u, x, 2, 0); printf("21 recv %d error %d\n", r, WSAGetLastError()); r = recv(u, x, 2, 0); printf("22 recv %d error %d\n", r, WSAGetLastError());
      c = set(u, IN_ | HUP_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("23 UDP after that error was taken: %lu, %x (want none)\n", c, e);
      for (int i = 0; i < 3; i++) { sendto(u, x, 1, 0, (void *)&to, sizeof to); } Sleep(50); int errors = 0; while (recv(u, x, 2, 0) < 0 && WSAGetLastError() != WSAEWOULDBLOCK) errors++;
      c = set(u, IN_ | HUP_, SOCK_NOTIFY_OP_ENABLE, once); e = take(200); printf("24 UDP after %d errors: %lu, %x (want none)\n", errors, c, e); closesocket(u); a = udp(); }
    LARGE_INTEGER f, t0, t1; QueryPerformanceFrequency(&f); QueryPerformanceCounter(&t0); for (int i = 0; i < 100000; i++) set(a, IN_, SOCK_NOTIFY_OP_ENABLE, once); QueryPerformanceCounter(&t1);
    printf("18 one enable takes %.0f ns\n", 1e9 * (t1.QuadPart - t0.QuadPart) / f.QuadPart / 100000); fflush(stdout);
}
int main(void) {
    WSADATA d; WSAStartup(0x202, &d); details();
    return 0;
}
