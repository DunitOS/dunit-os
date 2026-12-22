#pragma once

#include <errno.h>
#include <unistd.h>

constexpr char plugin_path[] = "/system/lib/libdunit_cxx_lifecycle.so.1";
constexpr char entry_symbol[] = "dunit_cxx_lifecycle_exercise";

inline bool emit_event(char event)
{
    ssize_t written;
    do {
        written = write(STDOUT_FILENO, &event, 1);
    } while (written < 0 && errno == EINTR);
    return written == 1;
}
