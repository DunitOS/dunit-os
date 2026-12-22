#ifndef DUNIT_CPP20_LIBCXX_SHARED_BRIDGE_H
#define DUNIT_CPP20_LIBCXX_SHARED_BRIDGE_H

#include <string>
#include <vector>

// Fixture-only C entry point with a C++ container interface. Both sides use
// the same pinned generated libc++ headers and shared runtime.
extern "C" int transform_cells(std::vector<std::string> *cells, std::string *description,
                               const char *integer, const char *fraction);

#endif
