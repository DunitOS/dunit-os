#include <cstdio>
#include <pthread.h>
#include <stdexcept>
#include <string>
#include <vector>
#if !defined(__dunit__) || defined(__linux__) || (__cplusplus != 202002L)
#error Expected ordinary native C++20 executable source
#endif
extern "C" { int dunit_pic_global = 37; }
extern "C" int c_pic_add(int value);
std::string cxx_pic_label(int value);
void cxx_pic_throw();
struct Result { int value; bool ok; };
static void *worker(void *user)
{
    auto *result = static_cast<Result *>(user);
    result->value = c_pic_add(5);
    result->ok = cxx_pic_label(5) == "PIC-42";
    return result;
}
int main()
{
    std::vector<int> values{3, 5, 7};
    if (c_pic_add(values[0]) != 40 || cxx_pic_label(5) != "PIC-42")
        return 2;
    bool caught = false;
    try { cxx_pic_throw(); }
    catch (const std::runtime_error &error) { caught = std::string(error.what()) == "C++17-PIC-37"; }
    if (!caught)
        return 3;
    pthread_t thread;
    Result result{0, false};
    void *joined = nullptr;
    if (pthread_create(&thread, nullptr, worker, &result) || pthread_join(thread, &joined) ||
            joined != &result || result.value != 42 || !result.ok)
        return 4;
    std::printf("[CMAKE-STATIC-PIC] C GNU11 + C++17 PIC + C++20 ET_EXEC; 40/42; exception and ordinary pthread join passed\n");
    return 0;
}
