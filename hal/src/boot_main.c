#include <stdint.h>

#include "limine.h"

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

extern struct limine_framebuffer_response *get_framebuffer_response(void);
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

static int module_basename_is(const char *path, const char *name) {
    if (!path) return 0;
    const char *basename = path;
    for (const char *p = path; *p; p++) {
        if (*p == '/' || *p == '\\') basename = p + 1;
    }
    while (*basename && *basename == *name) {
        basename++;
        name++;
    }
    return *basename == *name;
}

extern const uint8_t DUNIT_INITRD_MAGIC[8];

static int module_has_initrd_magic(const struct limine_file *module) {
    if (module->size < sizeof(DUNIT_INITRD_MAGIC)) return 0;
    const uint8_t *data = module->address;
    for (unsigned i = 0; i < sizeof(DUNIT_INITRD_MAGIC); i++) {
        if (data[i] != DUNIT_INITRD_MAGIC[i]) return 0;
    }
    return 1;
}

/* 0: existing boot, 1: installed System/Data, 2: archive recovery. */
static int installed_root_mode;
int hal_installed_root_mode(void) { return installed_root_mode; }

static int network_irq_test;
int hal_network_irq_test_enabled(void) { return network_irq_test; }
static int wifi_gen2_probe;
int hal_wifi_gen2_probe_enabled(void) { return wifi_gen2_probe; }
static int wifi_gen2_scan;
int hal_wifi_gen2_scan_enabled(void) { return wifi_gen2_scan; }
static int smp_disabled;
int hal_smp_dispatch_disabled(void) { return smp_disabled; }
static int bsp_pit_irq_masked;
int hal_bsp_pit_irq_masked(void) { return bsp_pit_irq_masked; }

/* Match a complete argument within the bounded boot command line. */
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

/* Kernel-private handoff; UUID byte order is the on-disk GPT order on x86. */
struct boot_gpt_identity {
    uint8_t disk_guid[16];
    uint8_t partition_guid[16];
};

_Static_assert(sizeof(struct limine_uuid) == 16, "unexpected Limine UUID layout");

static void copy_boot_gpt_identity(struct boot_gpt_identity *out,
                                   const struct limine_file *file) {
    const unsigned char *disk = (const unsigned char *)&file->gpt_disk_uuid;
    const unsigned char *partition = (const unsigned char *)&file->gpt_part_uuid;
    for (unsigned i = 0; i < sizeof(out->disk_guid); i++) {
        out->disk_guid[i] = disk[i];
        out->partition_guid[i] = partition[i];
    }
}

extern void kernel_main(
    struct limine_framebuffer *fb,
    int terminal_mode,
    uint64_t hhdm_offset,
    const void *installer_payload,
    uint64_t installer_payload_size,
    const void *bios_payload,
    uint64_t bios_payload_size,
    const void *initrd_payload,
    uint64_t initrd_payload_size,
    const struct boot_gpt_identity *boot_identity
);

void boot_main(void) {
    boot_mem_region_count = 0;

    serial_init();
    serial_write("[BOOT] START\r\n");

    struct limine_framebuffer_response *fb_resp = get_framebuffer_response();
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

    const struct limine_file *kernel_file = kf_resp ? kf_resp->kernel_file : NULL;
    struct boot_gpt_identity boot_identity;
    const struct boot_gpt_identity *identity_ptr = NULL;
    if (kernel_file && kernel_file->media_type == LIMINE_MEDIA_TYPE_GENERIC) {
        copy_boot_gpt_identity(&boot_identity, kernel_file);
        identity_ptr = &boot_identity;
    }

    int terminal_mode = 0;
    if (kernel_file && kernel_file->cmdline) {
        network_irq_test = cmdline_has_token(kernel_file->cmdline,
                                            "net_irq_test=1");
        wifi_gen2_probe = cmdline_has_token(kernel_file->cmdline,
                                           "wifi_gen2_probe=1");
        wifi_gen2_scan = cmdline_has_token(kernel_file->cmdline,
                                          "wifi_gen2_scan=1");
        smp_disabled = cmdline_has_token(kernel_file->cmdline, "smp=off");
        bsp_pit_irq_masked = cmdline_has_token(kernel_file->cmdline,
                                              "bsp_pit_irq=off");
        if (cmdline_has_token(kernel_file->cmdline, "dunit.root=recovery")) {
            installed_root_mode = 2;
        } else if (cmdline_has_token(kernel_file->cmdline, "dunit.root=dwm-v1")) {
            installed_root_mode = 4;
        } else if (cmdline_has_token(kernel_file->cmdline, "dunit.root=session-v1")) {
            installed_root_mode = 3;
        } else if (cmdline_has_token(kernel_file->cmdline, "dunit.root=installed")) {
            installed_root_mode = 1;
        }
        // Keep disk-controlled applications out of the privileged desktop
        // supervisor path, including when activation falls back to the archive.
        if (installed_root_mode || strstr_contains(kernel_file->cmdline, "mode=terminal")) {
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

    // Identify the initrd by its signature even if the loader reports a
    // different filename. Keep an explicitly named module for error reporting
    // when there is no signature match. Installer payloads keep their own names.
    const struct limine_file *installer = NULL;
    const struct limine_file *bios = NULL;
    const struct limine_file *named_initrd = NULL;
    const struct limine_file *archive = NULL;
    if (module_resp && module_resp->modules) {
        for (uint64_t i = 0; i < module_resp->module_count; i++) {
            const struct limine_file *m = module_resp->modules[i];
            if (!m || !m->address) {
                continue;
            }
            if (module_basename_is(m->path, "installer-esp.img")) {
                installer = m;
            } else if (module_basename_is(m->path, "installer-bios.bin")) {
                bios = m;
            } else {
                int named = module_basename_is(m->path, "root-archive.bin") ||
                            module_basename_is(m->path, "initrd.img");
                if (named) named_initrd = m;
                if ((!archive || named) && module_has_initrd_magic(m)) archive = m;
            }
        }
    }
    const struct limine_file *initrd = archive ? archive : named_initrd;
    if (archive) {
        serial_write("[BOOT] initrd payload OK\r\n");
    } else if (named_initrd) {
        serial_write("[BOOT] initrd payload has no DUNITRD1 signature\r\n");
    } else {
        serial_write("[BOOT] initrd payload unavailable\r\n");
    }
    serial_write(installer ? "[BOOT] installer payload OK\r\n"
                           : "[BOOT] installer payload unavailable\r\n");
    serial_write(bios ? "[BOOT] BIOS payload OK\r\n"
                      : "[BOOT] BIOS payload unavailable\r\n");

    serial_write("[BOOT] kernel handoff START\r\n");
    kernel_main(
        fb,
        terminal_mode,
        hhdm_offset,
        installer ? installer->address : NULL,
        installer ? installer->size : 0,
        bios ? bios->address : NULL,
        bios ? bios->size : 0,
        initrd ? initrd->address : NULL,
        initrd ? initrd->size : 0,
        identity_ptr
    );
    serial_write("[BOOT] kernel handoff FAIL\r\n");

    while (1) {
        __asm__ volatile("hlt");
    }
}
