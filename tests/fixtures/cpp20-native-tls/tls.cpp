#include "tls.h"

#include <stdlib.h>
#include <unistd.h>

namespace {
struct Note {
    int fd;
    char tag;
    bool reenter;

    ~Note() {
        if (write(fd, &tag, 1) != 1)
            _Exit(94);
        if (reenter)
            dunit_tls_fixture_touch(2, fd, 'R', false);
    }
};
}

void dunit_tls_fixture_touch(unsigned slot, int fd, char tag, bool reenter) {
    // Each case must actually initialize a different nontrivial TLS slot.
    switch (slot) {
    case 0: { thread_local Note note{fd, tag, reenter}; return; }
    case 1: { thread_local Note note{fd, tag, reenter}; return; }
    case 2: { thread_local Note note{fd, tag, reenter}; return; }
    case 3: { thread_local Note note{fd, tag, reenter}; return; }
    default: _Exit(95);
    }
}
