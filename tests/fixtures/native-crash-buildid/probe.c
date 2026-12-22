#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <dlfcn.h>
#include <elf.h>
#include <inttypes.h>
#include <link.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#define ID_BYTES 20
#define NOTE_LIMIT 4096

static char record[192];

struct image {
    uintptr_t anchor;
    uintptr_t bias;
    char build_id[2 * ID_BYTES + 1];
    unsigned matches;
};

_Noreturn void dunit_crash_dso_point(void);

__attribute__((noinline, visibility("hidden")))
_Noreturn void dunit_crash_pie_point(void)
{
    __builtin_trap();
}

static int read_build_id(struct image *image, const ElfW(Phdr) *phdr)
{
    static const char digits[] = "0123456789abcdef";
    if (phdr->p_filesz > NOTE_LIMIT)
        return 0;
    const unsigned char *data = (const unsigned char *)(image->bias + phdr->p_vaddr);
    size_t left = phdr->p_filesz;
    while (left >= sizeof(ElfW(Nhdr))) {
        ElfW(Nhdr) note;
        memcpy(&note, data, sizeof(note));
        data += sizeof(note);
        left -= sizeof(note);
        if (note.n_namesz > left || note.n_descsz > left)
            return 0;
        const size_t names = (note.n_namesz + 3u) & ~3u;
        const size_t desc = (note.n_descsz + 3u) & ~3u;
        if (names + desc > left)
            return 0;
        if (note.n_type == NT_GNU_BUILD_ID && note.n_namesz == 4 && memcmp(data, "GNU", 4) == 0) {
            if (note.n_descsz != ID_BYTES || image->build_id[0])
                return 0;
            for (size_t i = 0; i < ID_BYTES; ++i) {
                unsigned char byte = data[names + i];
                image->build_id[2 * i] = digits[byte >> 4];
                image->build_id[2 * i + 1] = digits[byte & 15];
            }
            image->build_id[2 * ID_BYTES] = '\0';
        }
        data += names + desc;
        left -= names + desc;
    }
    return left == 0;
}

static int find_image(struct dl_phdr_info *info, size_t size, void *argument)
{
    (void)size;
    struct image *image = argument;
    if (image->anchor < info->dlpi_addr)
        return 0;
    const uintptr_t relative = image->anchor - info->dlpi_addr;
    for (size_t i = 0; i < info->dlpi_phnum; ++i) {
        const ElfW(Phdr) *p = &info->dlpi_phdr[i];
        if (p->p_type != PT_LOAD || (p->p_flags & (PF_R | PF_W | PF_X)) != (PF_R | PF_X) ||
            relative < p->p_vaddr || relative - p->p_vaddr >= p->p_filesz)
            continue;
        ++image->matches;
        image->bias = info->dlpi_addr;
        for (size_t j = 0; j < info->dlpi_phnum; ++j) {
            const ElfW(Phdr) *note = &info->dlpi_phdr[j];
            if (note->p_type != PT_NOTE)
                continue;
            // Do not dereference a program note unless the loader mapped its
            // entire file-backed span into this process as readable bytes.
            int mapped = 0;
            for (size_t k = 0; k < info->dlpi_phnum; ++k) {
                const ElfW(Phdr) *load = &info->dlpi_phdr[k];
                if (load->p_type != PT_LOAD || !(load->p_flags & PF_R) || note->p_vaddr < load->p_vaddr)
                    continue;
                const uint64_t delta = note->p_vaddr - load->p_vaddr;
                if (delta <= load->p_filesz && note->p_filesz <= load->p_filesz - delta)
                    mapped = 1;
            }
            if (!mapped || !read_build_id(image, note))
                return 1;
        }
    }
    return 0;
}

int main(int argc, char **argv)
{
    if (argc != 2 || (strcmp(argv[1], "pie") && strcmp(argv[1], "dso")))
        return 1;
    struct image pie = {.anchor = (uintptr_t)dunit_crash_pie_point};
    struct image dso = {.anchor = (uintptr_t)dlsym(RTLD_DEFAULT, "dunit_crash_dso_point")};
    if (!dso.anchor || dl_iterate_phdr(find_image, &pie) != 0 || dl_iterate_phdr(find_image, &dso) != 0 ||
        pie.matches != 1 || dso.matches != 1 || !pie.build_id[0] || !dso.build_id[0] || pie.bias == dso.bias)
        return 2;
    const int size = snprintf(record, sizeof(record), "[CRASH-ID-PROBE] pid=%d mode=%s pie=%s@0x%" PRIxPTR
                              " dso=%s@0x%" PRIxPTR "\n", getpid(), argv[1], pie.build_id, pie.bias,
                              dso.build_id, dso.bias);
    if (size <= 0 || (size_t)size >= sizeof(record) || write(STDOUT_FILENO, record, size) != size)
        return 3;
    if (!strcmp(argv[1], "dso"))
        dunit_crash_dso_point();
    dunit_crash_pie_point();
}
