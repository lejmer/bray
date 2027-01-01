#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <stdio.h>
#include <process.h>
static volatile LONG64 binds; static volatile LONG stop_all;
static unsigned __stdcall work(void *unused) {
    while (!stop_all) {
        SOCKET s[50]; 
        for (int i = 0; i < 50; i++) {
            struct sockaddr_in a = {0}; a.sin_family = AF_INET; a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
            s[i] = socket(AF_INET, SOCK_DGRAM, 0);
            if (s[i] == INVALID_SOCKET) { printf("socket error %d\n", WSAGetLastError()); continue; }
            if (bind(s[i], (void *)&a, sizeof a)) { int e = WSAGetLastError(); int again = bind(s[i], (void *)&a, sizeof a); printf("bind error %d, a second try gives %d\n", e, again ? WSAGetLastError() : 0); fflush(stdout); }
            InterlockedIncrement64(&binds);
        }
        for (int i = 0; i < 50; i++) closesocket(s[i]);
    }
    return 0;
}
int main(void) {
    WSADATA d; WSAStartup(0x202, &d); HANDLE t[12];
    for (int i = 0; i < 12; i++) t[i] = (HANDLE)_beginthreadex(NULL, 0, work, NULL, 0, NULL);
    Sleep(8 * 60 * 1000); stop_all = 1; WaitForMultipleObjects(12, t, TRUE, 20000); printf("binds %lld\n", binds); return 0;
}
