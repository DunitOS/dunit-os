#include <stdint.h>

#define NULL ((void*)0)

#define MEM_REGION_MAX 32

typedef struct {
    uint64_t base;
    uint64_t length;
    uint32_t type;
    uint32_t _pad;
} MemRegion;

MemRegion boot_mem_regions[MEM_REGION_MAX];
uint64_t boot_mem_region_count;

struct limine_framebuffer {
    void *address;
    uint64_t width;
    uint64_t height;
    uint64_t pitch;
    uint16_t bpp;
    uint8_t memory_model;
    uint8_t red_mask_size;
    uint8_t red_mask_shift;
    uint8_t green_mask_size;
    uint8_t green_mask_shift;
    uint8_t blue_mask_size;
    uint8_t blue_mask_shift;
    uint8_t unused[7];
    uint64_t edid_size;
    void *edid;
    uint64_t mode_count;
    void **modes;
};

struct limine_framebuffer_response {
    uint64_t revision;
    uint64_t framebuffer_count;
    struct limine_framebuffer **framebuffers;
};

struct limine_terminal;

typedef void (*limine_terminal_write)(struct limine_terminal *, const char *, uint64_t);

struct limine_terminal {
    uint64_t columns;
    uint64_t rows;
    struct limine_framebuffer *framebuffer;
};

struct limine_terminal_response {
    uint64_t revision;
    uint64_t terminal_count;
    struct limine_terminal **terminals;
    limine_terminal_write write;
};

struct limine_kernel_file {
    uint64_t revision;
    void *address;
    uint64_t size;
    char *path;
    char *cmdline;
    uint32_t media_type;
    uint32_t unused;
    uint32_t tftp_ip;
    uint32_t tftp_port;
    uint32_t partition_index;
    uint32_t mbr_disk_id;
    void *gpt_disk_uuid;
    void *gpt_part_uuid;
    void *part_uuid;
};

struct limine_kernel_file_response {
    uint64_t revision;
    struct limine_kernel_file *kernel_file;
};

struct limine_module_response {
    uint64_t revision;
    uint64_t module_count;
    struct limine_kernel_file **modules;
};

struct limine_hhdm_response {
    uint64_t revision;
    uint64_t offset;
};

struct limine_memmap_entry {
    uint64_t base;
    uint64_t length;
    uint64_t type;
};

struct limine_memmap_response {
    uint64_t revision;
    uint64_t entry_count;
    struct limine_memmap_entry **entries;
};

struct limine_firmware_type_response {
    uint64_t revision;
    uint64_t firmware_type;
};

extern struct limine_framebuffer_response *get_framebuffer_response(void);
extern struct limine_terminal_response *get_terminal_response(void);
extern struct limine_kernel_file_response *get_kernel_file_response(void);
extern struct limine_module_response *get_module_response(void);
extern struct limine_hhdm_response *get_hhdm_response(void);
extern struct limine_memmap_response *get_memmap_response(void);
extern struct limine_firmware_type_response *get_firmware_type_response(void);

void serial_init() {
    __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)0x00), "d"((uint16_t)0x3F8 + 1));
    __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)0x80), "d"((uint16_t)0x3F8 + 3));
    __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)0x03), "d"((uint16_t)0x3F8 + 0));
    __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)0x00), "d"((uint16_t)0x3F8 + 1));
    __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)0x03), "d"((uint16_t)0x3F8 + 3));
    __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)0xC7), "d"((uint16_t)0x3F8 + 2));
    __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)0x0B), "d"((uint16_t)0x3F8 + 4));
}

void serial_write(const char* str) {
    for (int i = 0; str[i] != '\0'; i++) {
        while (1) {
            uint8_t status;
            __asm__ volatile("inb %%dx, %%al" : "=a"(status) : "d"((uint16_t)0x3F8 + 5));
            if (status & 0x20) break;
        }
        __asm__ volatile("outb %%al, %%dx" : : "a"((uint8_t)str[i]), "d"((uint16_t)0x3F8));
    }
}

static int strstr_contains(const char *haystack, const char *needle) {
    if (!haystack || !needle) return 0;

    while (*haystack) {
        const char *h = haystack;
        const char *n = needle;

        while (*h && *n && (*h == *n)) {
            h++;
            n++;
        }

        if (!*n) return 1;
        haystack++;
    }
    return 0;
}

static int network_irq_test;
int hal_network_irq_test_enabled(void) { return network_irq_test; }
static int smp_disabled;
int hal_smp_dispatch_disabled(void) { return smp_disabled; }

/* Private smoke configuration, never a substring inside another option. */
static int cmdline_has_token(const char *line, const char *token) {
    if (!line || !token || !*token) return 0;
    for (unsigned i = 0; i < 4096 && line[i];) {
        if (line[i] == ' ' || line[i] == '\t') { ++i; continue; }
        unsigned j = 0;
        while (i + j < 4096 && token[j] && line[i + j] == token[j]) ++j;
        if (!token[j] && i + j < 4096 &&
            (!line[i + j] || line[i + j] == ' ' || line[i + j] == '\t')) return 1;
        while (i < 4096 && line[i] && line[i] != ' ' && line[i] != '\t') ++i;
    }
    return 0;
}

extern void kernel_main(
    struct limine_framebuffer *fb,
    struct limine_terminal_response *term,
    int terminal_mode,
    uint64_t hhdm_offset,
    const void *installer_payload,
    uint64_t installer_payload_size,
    const void *bios_payload,
    uint64_t bios_payload_size,
    const void *initrd_payload,
    uint64_t initrd_payload_size
);

void boot_main(void) {
    boot_mem_region_count = 0;

    serial_init();
    serial_write("[BOOT] START\r\n");

    struct limine_framebuffer_response *fb_resp = get_framebuffer_response();
    struct limine_terminal_response *term_resp = get_terminal_response();
    struct limine_kernel_file_response *kf_resp = get_kernel_file_response();
    struct limine_module_response *module_resp = get_module_response();
    struct limine_hhdm_response *hhdm_resp = get_hhdm_response();
    struct limine_memmap_response *memmap_resp = get_memmap_response();

    uint64_t hhdm_offset = 0;
    if (hhdm_resp) {
        hhdm_offset = hhdm_resp->offset;
        serial_write("[BOOT] hhdm OK\r\n");
    } else {
        serial_write("[BOOT] hhdm FAIL\r\n");
    }

    serial_write("[BOOT] memmap START\r\n");
    if (memmap_resp && memmap_resp->entries) {
        uint64_t count = memmap_resp->entry_count;
        if (count > MEM_REGION_MAX) {
            count = MEM_REGION_MAX;
        }
        for (uint64_t i = 0; i < count; i++) {
            struct limine_memmap_entry *entry = memmap_resp->entries[i];
            if (!entry) {
                continue;
            }
            boot_mem_regions[boot_mem_region_count].base = entry->base;
            boot_mem_regions[boot_mem_region_count].length = entry->length;
            boot_mem_regions[boot_mem_region_count].type = (uint32_t)entry->type;
            boot_mem_regions[boot_mem_region_count]._pad = 0;
            boot_mem_region_count++;
        }
        serial_write("[BOOT] memmap OK\r\n");
    } else {
        serial_write("[BOOT] memmap FAIL\r\n");
    }

    // Firmware type (BIOS vs UEFI) is reported so the installer test matrix can
    // prove it booted under the firmware it meant to exercise.
    struct limine_firmware_type_response *fw_resp = get_firmware_type_response();
    if (fw_resp) {
        serial_write(fw_resp->firmware_type == 0 ? "[BOOT] firmware=BIOS\r\n"
                                                 : "[BOOT] firmware=UEFI\r\n");
    } else {
        serial_write("[BOOT] firmware=unknown\r\n");
    }

    int terminal_mode = 0;
    if (kf_resp && kf_resp->kernel_file && kf_resp->kernel_file->cmdline) {
        network_irq_test = cmdline_has_token(kf_resp->kernel_file->cmdline,
                                            "net_irq_test=1");
        smp_disabled = cmdline_has_token(kf_resp->kernel_file->cmdline, "smp=off");
        if (strstr_contains(kf_resp->kernel_file->cmdline, "mode=terminal")) {
            terminal_mode = 1;
            serial_write("[BOOT] terminal mode OK\r\n");
        }
    }

    struct limine_framebuffer *fb = NULL;
    if (fb_resp && fb_resp->framebuffer_count > 0) {
        fb = fb_resp->framebuffers[0];
        serial_write("[BOOT] framebuffer OK\r\n");
    } else {
        serial_write("[BOOT] framebuffer FAIL\r\n");
    }

    // Boot modules are matched by basename substring, not by position: the Live
    // ISO ships three (initrd.img + installer-esp.img + installer-bios.bin) while
    // an installed system ships only initrd.img. Positional indexing would bind
    // the wrong bytes to the wrong consumer whenever a module is absent.
    const void *installer_payload = NULL;
    uint64_t installer_payload_size = 0;
    const void *bios_payload = NULL;
    uint64_t bios_payload_size = 0;
    const void *initrd_payload = NULL;
    uint64_t initrd_payload_size = 0;
    if (module_resp && module_resp->modules) {
        for (uint64_t i = 0; i < module_resp->module_count; i++) {
            struct limine_kernel_file *m = module_resp->modules[i];
            if (!m || !m->path) {
                continue;
            }
            if (strstr_contains(m->path, "initrd.img")) {
                initrd_payload = m->address;
                initrd_payload_size = m->size;
            } else if (strstr_contains(m->path, "installer-esp.img")) {
                installer_payload = m->address;
                installer_payload_size = m->size;
            } else if (strstr_contains(m->path, "installer-bios.bin")) {
                bios_payload = m->address;
                bios_payload_size = m->size;
            }
        }
    }
    serial_write(initrd_payload ? "[BOOT] initrd payload OK\r\n"
                                : "[BOOT] initrd payload unavailable\r\n");
    serial_write(installer_payload ? "[BOOT] installer payload OK\r\n"
                                   : "[BOOT] installer payload unavailable\r\n");
    serial_write(bios_payload ? "[BOOT] BIOS payload OK\r\n"
                              : "[BOOT] BIOS payload unavailable\r\n");

    serial_write("[BOOT] kernel handoff START\r\n");
    kernel_main(
        fb,
        term_resp,
        terminal_mode,
        hhdm_offset,
        installer_payload,
        installer_payload_size,
        bios_payload,
        bios_payload_size,
        initrd_payload,
        initrd_payload_size
    );
    serial_write("[BOOT] kernel handoff FAIL\r\n");

    while (1) {
        __asm__ volatile("hlt");
    }
}
