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

__attribute__((unused)) static void run(const char *name, const char **texts, int count, size_t room, size_t extra, int flags) {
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


#include <fcntl.h>
#include <poll.h>

static void exact(int null_base, int wait_first, int warm) {
    struct sockaddr_in a, b;
    int from_socket = sock(&a), to_socket = sock(&b);
    fcntl(to_socket, F_SETFL, O_NONBLOCK);
    fcntl(from_socket, F_SETFL, O_NONBLOCK);
    const char *texts[] = {"abcdef", "wxyz", "lost", "", "end"};
    const size_t rooms[] = {4, 4, 0, 0, 4};
    for (int i = warm ? 0 : 2; i < 5; i++) sendto(from_socket, texts[i], strlen(texts[i]), 0, (struct sockaddr *)&b, sizeof b);
    if (wait_first) usleep(20000);
    printf("null=%d wait=%d warm=%d:", null_base, wait_first, warm);
    for (int i = warm ? 0 : 2; i < 5; i++) {
        char place[4] = {0}, extra = 0;
        struct sockaddr_in from;
        int tries = 0;
        for (;;) {
            memset(&from, 0, sizeof from);
            struct iovec parts[2] = {{rooms[i] || !null_base ? place : NULL, rooms[i]}, {&extra, 1}};
            struct msghdr message = {&from, 28, parts, 2, 0, 0, 0};
            ssize_t got = recvmsg(to_socket, &message, 0);
            if (got >= 0) {
                printf(" [%zd n=%u f=%d x=%d flags=%#x '%.4s' t=%d]", got, message.msg_namelen, from.sin_family, extra, message.msg_flags, place, tries);
                break;
            }
            if (errno != EAGAIN) { printf(" [errno %d]", errno); break; }
            if (++tries > 3) { printf(" [nothing]"); break; }
            struct pollfd p = {to_socket, POLLIN, 0};
            poll(&p, 1, 500);
        }
    }
    printf("\n");
    close(from_socket);
    close(to_socket);
}

int main(void) {
    for (int round = 0; round < 4; round++)
        for (int i = 0; i < 8; i++) exact(i & 1, i >> 1 & 1, i >> 2 & 1);
    return 0;
}
