#pragma once

#include <cstddef>
#include <cstdlib>
#include <unistd.h>

namespace integrated {
constexpr char plugin_path[] = "/system/lib/libdunit_sdk_integrated.so.1";
constexpr char entry_name[] = "dunit_integrated_run";
constexpr char reverse_message[] = "executable-to-plugin-to-executable";
constexpr char forward_message[] = "plugin-to-executable";

using ThrowFromApp = void (*)();
using Probe = void (*)(bool reverse, ThrowFromApp);
using AppWorker = bool (*)(Probe);
using Run = bool (*)(AppWorker);

inline void trace(char tag)
{
    // Only the spawned child (whose stdout is a private report pipe) calls this.
    if (::write(STDOUT_FILENO, &tag, 1) != 1)
        std::_Exit(97);
}

template <std::size_t N> bool serial(const char (&line)[N])
{
    // The Dunit console attaches its own prefix to each individual write.
    return ::write(STDOUT_FILENO, line, N - 1) == static_cast<ssize_t>(N - 1);
}
} // namespace integrated

extern "C" bool dunit_integrated_run(integrated::AppWorker);
