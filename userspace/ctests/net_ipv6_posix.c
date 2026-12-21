/* POSIX AF_INET6 socket and getaddrinfo verification over dual-NIC E1000. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dunit/posix-sockets.h>
#include <dunit/syscall.h>
#include <errno.h>
#include <netdb.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#define DEADLINE_MS 30000

static void check(int condition, const char *op)
{
    if (!condition) {
        fprintf(stderr, "[NET-IPV6-POSIX] FAIL %s errno=%d\n", op, errno);
        exit(1);
    }
}

static uint64_t monotonic_ms(void)
{
    struct timespec ts;
    check(clock_gettime(CLOCK_MONOTONIC, &ts) == 0, "clock_gettime");
    return (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
}

static void pause_briefly(uint64_t deadline)
{
    check(monotonic_ms() < deadline, "deadline exhausted");
    poll(NULL, 0, 50);
}

static uint32_t receive_grant(void)
{
    const char *env = getenv("DUNIT_NET_SUPERVISOR");
    check(env && *env, "DUNIT_NET_SUPERVISOR");
    uint32_t supervisor = (uint32_t)strtoul(env, NULL, 10);
    uint64_t deadline = monotonic_ms() + DEADLINE_MS;
    for (;;) {
        uint8_t payload[256];
        uint32_t sender = 0, attachment = 0;
        long n = syscall(SYS_IPC_RECEIVE_HANDLE, (long)payload, (long)sizeof payload,
                         (long)&sender, (long)&attachment, 0L, 0L);
        if (n == -1 && errno == EAGAIN) {
            pause_briefly(deadline);
            continue;
        }
        check(n >= 0, "receive grant");
        if (attachment)
            syscall(SYS_HANDLE_CLOSE, (long)attachment, 0L, 0L, 0L, 0L, 0L);
        if (sender == supervisor && !attachment && n == 4) {
            uint32_t grant = (uint32_t)payload[0] | ((uint32_t)payload[1] << 8) |
                             ((uint32_t)payload[2] << 16) | ((uint32_t)payload[3] << 24);
            check(grant != 0, "nonzero grant");
            return grant;
        }
    }
}

/* The numeric library round-trip is independent of the selected socket grant. */
static struct addrinfo *numeric_scoped_address(void)
{
    static const char literal[] = "fe80::aa:bbff:fecc:dd02%2";
    check(dunit_socket_use_grant(0) == 0, "clear grant for numeric scope");
    struct addrinfo hints = {
        .ai_family = AF_INET6,
        .ai_socktype = SOCK_DGRAM,
        .ai_flags = AI_NUMERICHOST | AI_NUMERICSERV,
    };
    struct addrinfo *addr = NULL;
    check(getaddrinfo(literal, "7001", &hints, &addr) == 0 && addr && !addr->ai_next &&
          addr->ai_family == AF_INET6 && addr->ai_addrlen == sizeof(struct sockaddr_in6) &&
          addr->ai_socktype == SOCK_DGRAM && addr->ai_protocol == IPPROTO_UDP,
          "numeric scoped getaddrinfo");
    const struct sockaddr_in6 *endpoint = (const struct sockaddr_in6 *)addr->ai_addr;
    check(endpoint->sin6_scope_id == 2 && ntohs(endpoint->sin6_port) == 7001, "scope and numeric port");

    char host[INET6_ADDRSTRLEN + 11], service[6];
    check(getnameinfo(addr->ai_addr, addr->ai_addrlen, host, sizeof host, service, sizeof service,
                      NI_NUMERICHOST | NI_NUMERICSERV | NI_NUMERICSCOPE) == 0 &&
          strcmp(host, literal) == 0 && strcmp(service, "7001") == 0,
          "numeric musl getnameinfo round-trip");

    struct addrinfo *bad = NULL;
    hints.ai_flags = AI_NUMERICSERV; /* Even without AI_NUMERICHOST, do not consult DNS. */
    check(getaddrinfo("fe80::aa:bbff:fecc:dd02%nic1", "7001", &hints, &bad) == EAI_NONAME && !bad,
          "no interface-name or DNS fallback");
    hints.ai_family = AF_INET;
    check(getaddrinfo(literal, "7001", &hints, &bad) == EAI_NONAME && !bad, "scoped literal is IPv6 only");
    return addr;
}

static void scoped_udp_echo(struct addrinfo *addr)
{
    int fd = socket(addr->ai_family, addr->ai_socktype, addr->ai_protocol);
    check(fd >= 0, "create scoped IPv6 socket");
    const struct timeval timeout = { .tv_sec = 10 };
    check(setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof timeout) == 0 &&
          setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout) == 0, "scope echo timeouts");

    static const char ping[] = "posix6-zone2-ping", pong[] = "posix6-zone2-pong";
    check(sendto(fd, ping, sizeof ping - 1, 0, addr->ai_addr, addr->ai_addrlen) == sizeof ping - 1,
          "send to link-local scope 2");
    struct sockaddr_in6 src = {0};
    socklen_t slen = sizeof src;
    char data[32];
    ssize_t got = recvfrom(fd, data, sizeof data, 0, (struct sockaddr *)&src, &slen);
    const struct sockaddr_in6 *endpoint = (const struct sockaddr_in6 *)addr->ai_addr;
    check(got == sizeof pong - 1 && memcmp(data, pong, sizeof pong - 1) == 0 &&
          slen == sizeof src && src.sin6_family == AF_INET6 && src.sin6_port == endpoint->sin6_port &&
          memcmp(&src.sin6_addr, &endpoint->sin6_addr, sizeof src.sin6_addr) == 0,
          "link-local echo from the scoped peer");
    check(close(fd) == 0, "close scoped UDP");
    freeaddrinfo(addr);
    puts("[NET-IPV6-POSIX] numeric scope 2 round-trip and UDP echo passed");
}

int main(void)
{
    struct addrinfo *scoped = numeric_scoped_address();
    uint32_t grant = receive_grant();
    check(dunit_socket_use_grant(grant) == 0, "use_grant");

    uint64_t deadline = monotonic_ms() + DEADLINE_MS;
    struct addrinfo hints = { .ai_family = AF_INET6, .ai_socktype = SOCK_STREAM, .ai_flags = AI_CANONNAME };
    struct addrinfo *res = NULL;
    for (;;) {
        int rc = getaddrinfo("posix6.du.net.test", "7000", &hints, &res);
        if (rc == 0)
            break;
        check(rc == EAI_AGAIN || rc == EAI_NONAME || rc == EAI_FAIL || rc == EAI_NODATA, "getaddrinfo retry");
        pause_briefly(deadline);
    }
    check(res != NULL && res->ai_family == AF_INET6 && res->ai_addrlen == sizeof(struct sockaddr_in6),
          "AF_INET6 addrinfo");

    int tcp_fd = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    check(tcp_fd >= 0, "socket AF_INET6");
    check(connect(tcp_fd, res->ai_addr, res->ai_addrlen) == 0, "connect AF_INET6");

    int dom = 0;
    socklen_t dlen = sizeof dom;
    check(getsockopt(tcp_fd, SOL_SOCKET, SO_DOMAIN, &dom, &dlen) == 0 && dom == AF_INET6, "SO_DOMAIN AF_INET6");

    struct sockaddr_in6 peer;
    socklen_t plen = sizeof peer;
    check(getpeername(tcp_fd, (struct sockaddr *)&peer, &plen) == 0 &&
          peer.sin6_family == AF_INET6 && ntohs(peer.sin6_port) == 7000, "getpeername AF_INET6");

    const char *msg = "posix6-tcp-ping";
    check(send(tcp_fd, msg, strlen(msg), 0) == (ssize_t)strlen(msg), "send AF_INET6");
    char buf[64] = {0};
    ssize_t rn = recv(tcp_fd, buf, sizeof buf - 1, 0);
    check(rn == 15 && memcmp(buf, "posix6-tcp-pong", 15) == 0, "recv AF_INET6");
    close(tcp_fd);
    freeaddrinfo(res);

    int udp_fd = socket(AF_INET6, SOCK_DGRAM, 0);
    check(udp_fd >= 0, "udp socket AF_INET6");
    struct sockaddr_in6 dst6 = {0};
    dst6.sin6_family = AF_INET6;
    dst6.sin6_port = htons(7001);
    check(inet_pton(AF_INET6, "2001:db8:1::90", &dst6.sin6_addr) == 1, "inet_pton");
    const char *umsg = "posix6-udp-ping";
    check(sendto(udp_fd, umsg, strlen(umsg), 0, (struct sockaddr *)&dst6, sizeof dst6) == (ssize_t)strlen(umsg),
          "sendto AF_INET6");
    struct sockaddr_in6 src6 = {0};
    socklen_t slen = sizeof src6;
    ssize_t un = recvfrom(udp_fd, buf, sizeof buf - 1, 0, (struct sockaddr *)&src6, &slen);
    check(un == 15 && memcmp(buf, "posix6-udp-pong", 15) == 0 && src6.sin6_family == AF_INET6,
          "recvfrom AF_INET6");
    close(udp_fd);

    printf("[NET-IPV6-POSIX] AF_INET6 getaddrinfo, TCP and UDP passed\n");
    scoped_udp_echo(scoped);
    printf("[NET-IPV6-POSIX] complete\n");
    fflush(stdout);
    return 0;
}

