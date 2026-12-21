/* Only the pure literal parser: no socket, resolver or peer. */
#include "numeric_ipv6.h"

#include <assert.h>

static void expect(const char *text, int expected, const char *base, uint32_t zone)
{
    struct in6_addr actual;
    uint32_t scope = UINT32_MAX;
    assert(dunit_posix_ipv6_literal(text, &actual, &scope) == expected);
    assert(scope == zone);
    if (base) {
        struct in6_addr address;
        assert(inet_pton(AF_INET6, base, &address) == 1);
        assert(memcmp(&actual, &address, sizeof address) == 0);
    }
}

int main(void)
{
    expect("", 0, NULL, 0);
    expect("192.0.2.10", 0, NULL, 0);
    expect("host.du.net.test", 0, NULL, 0);
    expect("fe80::a", 1, "fe80::a", 0);
    expect("2001:db8::1", 1, "2001:db8::1", 0);
    expect("::ffff:192.0.2.10", 1, "::ffff:192.0.2.10", 0);
    expect("fe80::a%2", 1, "fe80::a", 2);
    expect("FE80::a%00001", 1, "fe80::a", 1);
    expect("febf::a%4294967295", 1, "febf::a", UINT32_MAX);

    const char *invalid[] = {
        "fe80::a%", "fe80::a%0", "fe80::a%+1", "fe80::a%-1", "fe80::a% 1",
        "fe80::a%1 ", "fe80::a%2%3", "fe80::a%nic1", "fe80::a%4294967296",
        "fe80::a%00000000001", "%2", "fe80::g%2", "fc00::a%2", "ff02::1%2",
        "2001:db8::1%2", "192.0.2.10%2", "fe80::xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx%2",
        "::ffff:192.0.2.10%2",
    };
    for (size_t i = 0; i < sizeof invalid / sizeof *invalid; ++i)
        expect(invalid[i], -1, NULL, 0);
    return 0;
}
