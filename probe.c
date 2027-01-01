#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

static int sock(struct sockaddr_in *a) {
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    socklen_t n = sizeof *a;
    memset(a, 0, sizeof *a);
    a->sin_family = AF_INET;
    a->sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    bind(s, (struct sockaddr *)a, n);
    getsockname(s, (struct sockaddr *)a, &n);
    return s;
}

static void run(const char *name, const char **texts, int count, size_t room, size_t extra, int flags) {
    struct sockaddr_in near_address, far_address;
    int near_socket = sock(&near_address), far_socket = sock(&far_address);
    printf("-- %s room=%zu extra=%zu flags=%d\n", name, room, extra, flags);
    for (int i = 0; i < count; i++) {
        ssize_t sent = sendto(near_socket, texts[i], strlen(texts[i]), 0, (struct sockaddr *)&far_address, sizeof far_address);
        printf("   sent %zd errno=%d\n", sent, sent < 0 ? errno : 0);
    }
    usleep(20000);
    for (int i = 0; i < count + 1; i++) {
        char main_buffer[32] = {0}, extra_buffer[32] = {0};
        struct sockaddr_in from;
        memset(&from, 0, sizeof from);
        struct iovec parts[2] = {{main_buffer, room}, {extra_buffer, extra}};
        struct msghdr message = {&from, sizeof from, parts, extra ? 2 : 1, 0, 0, 0};
        ssize_t got = recvmsg(far_socket, &message, MSG_DONTWAIT | flags);
        int error = got < 0 ? errno : 0;
        printf("   got %zd errno=%d flags=%#x name=%u family=%d main='%s' extra='%s'\n", got, error, message.msg_flags,
               message.msg_namelen, from.sin_family, main_buffer, extra_buffer);
    }
    close(near_socket);
    close(far_socket);
}

int main(void) {
    const char *all[] = {"lost", "", "end"};
    const char *empty[] = {"", "end"};
    const char *full[] = {"one", "two", "end"};
    const size_t rooms[][2] = {{0, 1}, {4, 1}, {1, 0}, {0, 0}, {0, 8}, {8, 0}};
    for (int i = 0; i < 6; i++) {
        run("lost,empty,end", all, 3, rooms[i][0], rooms[i][1], 0);
        run("empty,end", empty, 2, rooms[i][0], rooms[i][1], 0);
        run("one,two,end", full, 3, rooms[i][0], rooms[i][1], 0);
    }
    return 0;
}
