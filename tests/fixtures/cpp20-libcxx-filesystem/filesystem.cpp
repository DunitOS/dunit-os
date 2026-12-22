#include <cstdio>
#include <cstring>
#include <filesystem>
#include <string>
#include <system_error>
#include <unistd.h>

#if __cplusplus != 202002L || !defined(_LIBCPP_VERSION) || defined(__linux__)
#error Expected native Dunit C++20 with LLVM libc++
#endif
#if !_LIBCPP_HAS_FILESYSTEM
#error Expected the native libc++ filesystem profile
#endif

namespace fs = std::filesystem;
static constexpr char payload[] = "native fs bytes";

struct Scratch {
    fs::path root;
    fs::path branch;
    fs::path leaf;
    fs::path source;
    fs::path renamed;
    bool owned{false};

    ~Scratch()
    {
        if (owned)
            clear();
    }

    bool clear()
    {
        bool ok = true;
        for (const fs::path *p : {&renamed, &source, &leaf, &branch, &root}) {
            std::error_code ec;
            fs::remove(*p, ec);
            ok = ok && !ec;
        }
        std::error_code ec;
        const bool absent = !fs::exists(root, ec) && !ec;
        owned = !absent;
        return ok && absent;
    }
};

static int fail(const char *step, std::error_code ec = {})
{
    std::printf("[CPP20-LIBCXX-FS] FAIL %s errno=%d\n", step, ec.value());
    return 1;
}

static bool write_payload(const fs::path &path)
{
    auto *file = std::fopen(path.c_str(), "wb");
    if (!file)
        return false;
    const auto count = std::fwrite(payload, 1, sizeof(payload) - 1, file);
    const int closed = std::fclose(file);
    return count == sizeof(payload) - 1 && closed == 0;
}

static bool read_payload(const fs::path &path)
{
    auto *file = std::fopen(path.c_str(), "rb");
    if (!file)
        return false;
    char bytes[sizeof(payload)]{};
    const auto count = std::fread(bytes, 1, sizeof(bytes), file);
    const bool read_ok = !std::ferror(file);
    const int closed = std::fclose(file);
    return read_ok && closed == 0 && count == sizeof(payload) - 1
        && std::memcmp(bytes, payload, count) == 0;
}

int main()
{
    const fs::path lexical("branch/./nested/../old file.txt");
    const auto normal = lexical.lexically_normal();
    if (normal != fs::path("branch/old file.txt")
            || normal.stem() != "old file" || normal.extension() != ".txt"
            || normal.parent_path() != "branch")
        return fail("lexical path");

    const auto root = fs::path("/tmp") / ("dunit-cpp-files-" + std::to_string(static_cast<long>(::getpid())));
    const auto branch = root / "branch";
    const auto leaf = branch / "nested";
    Scratch scratch{root, branch, leaf, leaf / "old file.txt", leaf / "renamed.txt"};
    std::error_code ec;
    // Refuse to touch anything under a preexisting path, even on failure.
    if (!fs::create_directory(scratch.root, ec) || ec)
        return fail("own scratch root", ec);
    scratch.owned = true;
    if (!fs::create_directories(scratch.leaf, ec) || ec)
        return fail("create directories", ec);
    if (!fs::is_directory(fs::status(scratch.leaf, ec)) || ec)
        return fail("directory status", ec);
    if (!write_payload(scratch.source))
        return fail("write payload");
    if (!fs::is_regular_file(fs::status(scratch.source, ec)) || ec)
        return fail("regular-file status", ec);
    const auto size = fs::file_size(scratch.source, ec);
    if (ec || size != sizeof(payload) - 1)
        return fail("file size", ec);

    unsigned entries = 0;
    for (fs::directory_iterator it(scratch.leaf, ec), end; !ec && it != end; it.increment(ec)) {
        if (it->path().filename() != scratch.source.filename() || !it->is_regular_file(ec) || ec)
            return fail("directory entry", ec);
        ++entries;
    }
    if (ec || entries != 1)
        return fail("directory iteration", ec);

    fs::rename(scratch.source, scratch.renamed, ec);
    if (ec)
        return fail("rename", ec);
    const auto previous = fs::status(scratch.source, ec);
    if (previous.type() != fs::file_type::not_found || ec != std::errc::no_such_file_or_directory)
        return fail("missing-source status", ec);
    if (!fs::is_regular_file(fs::status(scratch.renamed, ec)) || ec || !read_payload(scratch.renamed))
        return fail("renamed payload", ec);

    if (!scratch.clear())
        return fail("remove disposable files");
    std::puts("[CPP20-LIBCXX-FS] path and directory iteration passed");
    std::printf("[CPP20-LIBCXX-FS] renamed %ju bytes; scratch removed\n", size);
    return 0;
}
