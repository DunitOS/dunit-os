#ifndef DUNIT_CPP20_NATIVE_TLS_FIXTURE_H
#define DUNIT_CPP20_NATIVE_TLS_FIXTURE_H

extern "C" __attribute__((visibility("default")))
void dunit_tls_fixture_touch(unsigned slot, int fd, char tag, bool reenter);

#endif
