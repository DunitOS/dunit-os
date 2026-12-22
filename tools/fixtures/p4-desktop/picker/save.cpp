#include <dunit.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

namespace {
constexpr char directory[] = "/assets/p4-picker";
constexpr char filename[] = "input.c";
constexpr char input_path[] = "/assets/p4-picker/input.c";
constexpr size_t content_limit = 16384;

#define SPAN(s) reinterpret_cast<const uint8_t*>(s), sizeof(s) - 1

const DunitUiFileLabelsV1 labels{
    SPAN("Location"), SPAN("Name"), SPAN("Files"), SPAN("Back"),
    SPAN("Forward"), SPAN("Up"), SPAN("Refresh"), SPAN("Enter"), SPAN("Save"),
    SPAN("Cancel"), SPAN("Hidden"), SPAN("Filter"), SPAN("Name"),
    SPAN("Kind"), SPAN("Size"), SPAN("File"), SPAN("Directory"), SPAN("Device"),
    SPAN("Replace file?"), SPAN("This file exists. Replace?"), SPAN("Replace"),
    SPAN("Invalid path"), SPAN("Invalid name"), SPAN("Missing file"),
    SPAN("Not a directory"), SPAN("Invalid entries"),
};

size_t read_fixture(unsigned char (&data)[content_limit]) {
    FILE* file = fopen(input_path, "rb");
    if (!file) return 0;
    const size_t count = fread(data, 1, sizeof(data), file);
    const bool valid = feof(file) && !ferror(file);
    return fclose(file) == 0 && valid ? count : 0;
}
}

int main(int argc, char** argv, char** envp) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    static unsigned char before[content_limit], after[content_limit];
    const size_t before_len = read_fixture(before);
    if (!before_len) {
        puts("[P4CPPICK] FAIL cannot read original bytes");
        return 2;
    }
    const DunitUiStringV1 extension{SPAN("c")};
    const DunitUiFileFilterV1 filter{SPAN("source"), SPAN("C source"), &extension, 1};
    const DunitUiFileDialogV1 options{
        DUNIT_UI_ABI_VERSION, sizeof(options), DUNIT_UI_FILE_SAVE, 0,
        SPAN("picker"), SPAN("C++20 SDK save file"), SPAN(directory), SPAN(filename),
        &filter, 1, &labels,
    };
    uint8_t path[256];
    memset(path, 0xA5, sizeof(path));
    size_t written = 0;
    const int result = dunit_ui_choose_file_v1(argc, argv, envp, &options, path, sizeof(path), &written);
    if (result != 0 || written != sizeof(input_path) - 1 ||
        memcmp(path, input_path, written) || path[written] != 0xA5) {
        printf("[P4CPPICK] FAIL result=%d bytes=%zu\n", result, written);
        return 3;
    }
    if (read_fixture(after) != before_len || memcmp(before, after, before_len)) {
        puts("[P4CPPICK] FAIL picker altered existing bytes");
        return 4;
    }
    puts("[P4CPPICK] C++20 native save returned exact path without altering file bytes");
    return 0;
}
