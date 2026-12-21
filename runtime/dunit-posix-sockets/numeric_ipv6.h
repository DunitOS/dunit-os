#ifndef DUNIT_POSIX_NUMERIC_IPV6_H
#define DUNIT_POSIX_NUMERIC_IPV6_H

#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdint.h>
#include <string.h>

/* 1 = numeric address, 0 = not a v6 literal, -1 = invalid zone syntax.
 * Bare literals retain inet_pton behavior. For link-local unicast, an
 * explicit numeric zone selects the existing nonzero native interface index.
 * This only parses an index; it cannot tell whether that interface exists. */
static int dunit_posix_ipv6_literal(const char *node, struct in6_addr *address, uint32_t *scope)
{
    *scope = 0;
    const char *separator = strchr(node, '%');
    if (!separator)
        return inet_pton(AF_INET6, node, address) == 1;

    char literal[INET6_ADDRSTRLEN];
    size_t length = (size_t)(separator - node);
    if (!length || length >= sizeof literal)
        return -1;
    memcpy(literal, node, length);
    literal[length] = '\0';
    if (inet_pton(AF_INET6, literal, address) != 1 || !IN6_IS_ADDR_LINKLOCAL(address))
        return -1;

    uint32_t value = 0;
    size_t digits = 0;
    for (const char *p = separator + 1; *p; ++p) {
        if (*p < '0' || *p > '9' || ++digits > 10)
            return -1;
        uint32_t digit = (uint32_t)(*p - '0');
        if (value > (UINT32_MAX - digit) / 10)
            return -1;
        value = value * 10 + digit;
    }
    if (!value)
        return -1;

    *scope = value;
    return 1;
}

#endif
