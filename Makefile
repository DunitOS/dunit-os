.PHONY: cpu-layout all clean hal kernel userspace list-cargo list-userspace-apps iso disk-image run run-gui run-dwm iso-dwm iso-minimal iso-release
.PHONY: installed-native-c

CC = gcc
AS = nasm
LD_LLD ?= ld.lld
# Prefer the rustup shim so the build works even when a distro-packaged stable
# cargo shadows it on PATH. The shim honors rust-toolchain.toml (nightly +
# rust-src), which the -Z build-std flags below require; fall back to plain
# `cargo` if the shim is absent (e.g. CI with nightly as the PATH default).
CARGO ?= $(shell test -x $(HOME)/.cargo/bin/cargo && echo $(HOME)/.cargo/bin/cargo || echo cargo)
QEMU = qemu-system-x86_64
QEMU_DISPLAY ?= sdl
QEMU_USB_INPUT ?= -device qemu-xhci -device usb-mouse
# Hardware acceleration: q35 machine + KVM (CPU virtualization) + host CPU passthrough.
QEMU_ACCEL ?= -enable-kvm -cpu host -machine q35,accel=kvm
# std VGA with 32 MiB VRAM. `edid=on,xres=1920,yres=1080` advertises 1920x1080 as
# the preferred EDID mode so the Limine GOP path under UEFI/OVMF actually offers
# it (plain `-vga std` GOP tops out ~1280x800 and Limine silently falls back to a
# smaller mode). BIOS/VBE already offered 1920x1080 and ignores the EDID hint.
QEMU_VGA ?= -device VGA,vgamem_mb=32,edid=on,xres=1920,yres=1080
QEMU_EXTRA ?= -no-reboot
QEMU_MEM ?= 512M
LIMINE_CONFIG ?= $(shell python3 tools/image_profile.py $(IMAGE_PROFILE) --field boot_config)
# Release names are stable; microkernel.iso remains the internal test artifact.
IMAGE_PROFILE ?= full
ISO_PATH ?= build/microkernel.iso
WITH_DESKTOP := $(shell python3 tools/image_profile.py $(IMAGE_PROFILE) --field desktop)
WITH_TOOLCHAIN := $(shell python3 tools/image_profile.py $(IMAGE_PROFILE) --field toolchain)

HAL_DIR = hal
KERNEL_DIR = kernel
USERSPACE_DIR = userspace
BUILD_DIR = build
ISO_DIR = $(BUILD_DIR)/iso
USERSPACE_BUILD_DIR = $(BUILD_DIR)/userspace

# Dunit musl port (M6): the x86_64-dunit libc fork lives in the submodule
# toolchains/dunit-musl. build-libc.sh produces a static libc.a + crt objects
# into this sysroot; source/compiler fingerprints invalidate stale artifacts.
MUSL_DIR = toolchains/dunit-musl
MUSL_SYSROOT = $(BUILD_DIR)/dunit-sysroot
MUSL_LIBC = $(MUSL_SYSROOT)/lib/libc.a
# C programs linked against the Dunit musl port (userspace/ctests/<name>.c),
# packed into the initrd as /app/<name>.
LUA_UNITS = lapi lcode lctype ldebug ldo ldump lfunc lgc llex lmem lobject lopcodes lparser lstate lstring ltable ltm lundump lvm lzio lauxlib lbaselib lmathlib lstrlib ltablib
LUA_SOURCES = $(addprefix third_party/lua/src/,$(addsuffix .c,$(LUA_UNITS)))
LUA_FULL_UNITS = $(LUA_UNITS) lcorolib liolib loslib loadlib ldblib lutf8lib linit
LUA_FULL_SOURCES = $(addprefix third_party/lua/src/,$(addsuffix .c,$(LUA_FULL_UNITS)))

MUSL_CTESTS = dwm_lua_test musl_io musl_hello musl_stdio musl_malloc musl_file musl_thread musl_read musl_stat musl_dir musl_cwd musl_time musl_fsmgmt wc_demo musl_child musl_spawn fault_child musl_harden nx_child musl_wx slow_child musl_reap cap_child musl_cap musl_cond musl_lseek musl_fstat musl_dup musl_pipe musl_direxcl musl_fileops musl_profile musl_terminal musl_native_fd musl_mmap_cache musl_scale_oom musl_persist musl_thread_stress musl_signal ipc_fd_pass musl_epoll
MUSL_CTESTS += musl_disk_ldso musl_disk_pressure
MUSL_SOCKET_CTESTS = net_socket_posix net_dns_posix net_listen_posix net_ipv6_posix
MUSL_DSO_TESTS = musl_ldso musl_ldso_nopie musl_disk_pressure_worker

# Dunit TinyCC port (M6 capstone): the x86_64-dunit tcc fork lives in the
# submodule toolchains/dunit-tcc. tools/dunit/build-tcc.sh builds a host-hosted
# cross-tcc that emits native Dunit static ELFs. The programs below are compiled
# BY that tcc (not dunit-cc) from userspace/ctests/<name>.c and packed as
# /app/<name> — proof the tcc toolchain produces runnable Dunit binaries.
TCC_DIR = toolchains/dunit-tcc
TCC_BIN = $(TCC_DIR)/tcc
TCC_CTESTS = tcc_hello
DUNIT_NATIVE_CC = $(abspath tools/dunit-native-cc)
# Only Make-owned C programs/libraries that run in the guest use this prefix.
# Do not export it to HAL, Limine, host cross-TCC or the public SDK driver.
DUNIT_NATIVE_CC_ENV = DUNIT_HOST_CC="$(CC)" CC="$(DUNIT_NATIVE_CC)"
DUNIT_MUSL_CC = $(DUNIT_NATIVE_CC_ENV) "$(abspath $(MUSL_SYSROOT))/bin/dunit-cc"

USERSPACE_APPS = pointer_queue_test pointer_queue_denied pty_args_test pty_terminal_test \
	elf_demo fs_test exit_test args_test cwd_test path_test image_demo bmp_viewer color_test \
	scheduler_test spawn_ready_test yield_child yield_test resumable_child resumable_test \
	ipc_child ipc_parent runtime_stress input_test pointer_test file_api_test env_test calc \
	stdin_test fault_pf fault_ud dtop \
	preempt_child preempt_test kill_target thread_test wait_test waitset_test waitset_pty_peer sdk_api_test sdk_catalog_test vm_test vm_peer vm_guard_fault vm_protect_fault tls_test futex_test handle_test gpu_scanout_test gui_server gui_shbuf_peer gui_client gui_demo gui_calc gui_stat gui_files gui_browser gui_editor gui_image gui_reader rock pty_echo pty_test dsh_calc_test dsh dufetch dnet gui_terminal gui_settings setup init init_probe fsck_dunit abi_test svg_test net_packet_test dsh_backpressure_test netd netd_fixture browser_netd net_socket_test net_dns_test net_listen_test net_reno_test net_http_test net_https_test net_ipv6_test net_acceptance_test net_browser_test
USERSPACE_APPS += nmcli
ifneq ($(IMAGE_PROFILE),full)
USERSPACE_APPS := $(shell python3 tools/image_profile.py $(IMAGE_PROFILE) --field programs)
ifeq ($(IMAGE_PROFILE):$(INSTALLED_SYSTEM_V1),minimal:1)
# Build disk-backed init without adding it to the Minimal Live archive.
USERSPACE_APPS += init
ifeq ($(INSTALLED_DWM_V1),1)
# Build only the compact local applications, never embed them in Minimal Live.
USERSPACE_APPS += gui_server gui_terminal gui_calc
endif
endif
MUSL_CTESTS :=
MUSL_SOCKET_CTESTS :=
MUSL_DSO_TESTS :=
TCC_CTESTS :=
endif

USERSPACE_CARGO_FLAGS = --release --target ../../../userspace/x86_64-unknown-none.json \
	-Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec

KERNEL_FEATURES =
SYSCALL_HAL = $(BUILD_DIR)/syscall.o
ifneq ($(filter limine_test_terminal.conf limine_test_gui.conf,$(notdir $(LIMINE_CONFIG))),)
KERNEL_FEATURES = --features boot-smoke-tests
SYSCALL_HAL = $(BUILD_DIR)/syscall-smoke.o
endif
# `boot-smoke-tests` is enabled ONLY for the two smoke ISOs above; it switches on
# the in-kernel smoke assertions. The DWM config that ships as default.toml is NO
# LONGER an embedded kernel blob: tools/pack_initrd.py selects assets/dwm/test.toml
# (its [startup] autostarts two gui_clients for the M3 isolation invariant) vs
# assets/dwm/default.toml (clean, windowless boot) by the SAME config basename and
# ships it in the initrd archive. The userspace side is built ONCE for every ISO;
# gui_server still learns nothing about which desktop it serves. The in-kernel
# legacy GUI has been removed entirely; the default build is the userspace-DWM
# kernel, and the kernel embeds no application binaries or desktop assets.

HAL_OBJS = $(BUILD_DIR)/boot.o $(BUILD_DIR)/boot_main.o $(BUILD_DIR)/limine.o $(BUILD_DIR)/hal.o $(BUILD_DIR)/ports.o \
           $(BUILD_DIR)/gdt.o $(BUILD_DIR)/gdt_asm.o \
           $(BUILD_DIR)/idt.o $(BUILD_DIR)/idt_asm.o $(BUILD_DIR)/interrupts.o \
           $(BUILD_DIR)/context_switch.o $(SYSCALL_HAL) \
           $(BUILD_DIR)/hal_test.o $(BUILD_DIR)/cpu_local.o $(BUILD_DIR)/mp.o $(BUILD_DIR)/mp_asm.o

CFLAGS = -ffreestanding -fno-stack-protector -fno-pic -mno-red-zone \
         -mcmodel=kernel -mno-sse -mno-sse2 -O2 -Wall -Wextra
ASFLAGS = -f elf64

all: $(BUILD_DIR)/kernel.elf

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(BUILD_DIR)/boot.o: $(HAL_DIR)/src/boot32.asm | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

$(BUILD_DIR)/boot_main.o: $(HAL_DIR)/src/boot_main.c $(HAL_DIR)/src/limine.h | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/limine.o: $(HAL_DIR)/src/limine.c | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/hal.o: $(HAL_DIR)/src/hal.c $(HAL_DIR)/src/cpu_local.h | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/ports.o: $(HAL_DIR)/src/ports.c | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/gdt.o: $(HAL_DIR)/src/gdt.c $(HAL_DIR)/src/cpu_local.h | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/gdt_asm.o: $(HAL_DIR)/src/gdt.asm | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

$(BUILD_DIR)/idt.o: $(HAL_DIR)/src/idt.c | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/idt_asm.o: $(HAL_DIR)/src/idt.asm | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

$(BUILD_DIR)/interrupts.o: $(HAL_DIR)/src/interrupts.asm $(HAL_DIR)/src/cpu_local.inc | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

$(BUILD_DIR)/context_switch.o: $(HAL_DIR)/src/context_switch.asm | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

$(BUILD_DIR)/syscall.o: $(HAL_DIR)/src/syscall.asm $(HAL_DIR)/src/cpu_local.inc | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

$(BUILD_DIR)/syscall-smoke.o: $(HAL_DIR)/src/syscall.asm $(HAL_DIR)/src/cpu_local.inc | $(BUILD_DIR)
	$(AS) $(ASFLAGS) -DSYSCALL_IRQ_PROBE $< -o $@

$(BUILD_DIR)/mp.o: $(HAL_DIR)/src/mp.c $(HAL_DIR)/src/mp.h $(HAL_DIR)/src/cpu_local.h | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/mp_asm.o: $(HAL_DIR)/src/mp.asm | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

$(BUILD_DIR)/cpu_local.o: $(HAL_DIR)/src/cpu_local.c $(HAL_DIR)/src/cpu_local.h | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD_DIR)/hal_test.o: $(HAL_DIR)/src/hal_test.c | $(BUILD_DIR)
	$(CC) $(CFLAGS) -c $< -o $@

hal: $(HAL_OBJS)

$(BUILD_DIR)/kernel.o: hal userspace
	cd $(KERNEL_DIR) && $(CARGO) build --release $(KERNEL_FEATURES) -Z build-std=core,alloc,compiler_builtins -Z build-std-features=compiler-builtins-mem -Z json-target-spec
	cp $(KERNEL_DIR)/target/x86_64-unknown-none/release/libkernel.a $(BUILD_DIR)/kernel.o

kernel: $(BUILD_DIR)/kernel.o

cpu-layout:
	python3 tools/gen_cpu_local.py --check

$(BUILD_DIR)/kernel.elf: kernel cpu-layout
	$(LD_LLD) --gc-sections -T $(KERNEL_DIR)/linker.ld -o $@ $(HAL_OBJS) $(BUILD_DIR)/kernel.o
	python3 tools/check_kernel_elf.py $@

list-cargo:
	@printf '%s\n' $(CARGO)

list-userspace-apps:
	@printf '%s\n' $(USERSPACE_APPS)

# The production and focused host builds use exactly the same four links.
# Keep consumer objects before -ldunit_test_dep for linkers using --as-needed.
define build_musl_ldso_fixtures
echo "  [MUSL-DSO] libdunit_test_dep.so"; \
$(DUNIT_MUSL_CC) -shared -O2 -Wall -Wextra -Werror \
	-Wl,-soname,libdunit_test_dep.so -Wl,-z,relro,-z,now \
	-o $(USERSPACE_BUILD_DIR)/libdunit_test_dep.so \
	$(USERSPACE_DIR)/ctests/dso_dep.c; \
echo "  [MUSL-DSO] libdunit_test_plugin.so"; \
$(DUNIT_MUSL_CC) -shared -O2 -Wall -Wextra -Werror \
	-Wl,-soname,libdunit_test_plugin.so -Wl,-z,relro,-z,now \
	-L$(USERSPACE_BUILD_DIR) \
	-o $(USERSPACE_BUILD_DIR)/libdunit_test_plugin.so \
	$(USERSPACE_DIR)/ctests/dso_plugin.c -ldunit_test_dep; \
echo "  [MUSL-DSO] musl_ldso"; \
$(DUNIT_MUSL_CC) -dynamic -O2 -Wall -Wextra -Werror \
	-Wl,-z,relro,-z,now -Wl,--hash-style=gnu -Wl,-rpath,/system/lib \
	-L$(USERSPACE_BUILD_DIR) \
	-o $(USERSPACE_BUILD_DIR)/musl_ldso \
	$(USERSPACE_DIR)/ctests/musl_ldso.c -ldunit_test_dep; \
echo "  [MUSL-DSO] musl_ldso_nopie"; \
$(DUNIT_MUSL_CC) -dynamic -no-pie -O2 -Wall -Wextra -Werror \
	-Wl,-z,relro -L$(USERSPACE_BUILD_DIR) \
	-o $(USERSPACE_BUILD_DIR)/musl_ldso_nopie \
	$(USERSPACE_DIR)/ctests/musl_ldso_nopie.c -ldunit_test_dep; \
python3 tools/check_musl_ldso_fixtures.py $(USERSPACE_BUILD_DIR);
endef

.PHONY: musl-ldso-fixtures
musl-ldso-fixtures:
	@test -x $(abspath $(MUSL_SYSROOT))/bin/dunit-cc || { echo "Prepare the Dunit musl sysroot with tools/ensure_musl_sysroot.py" >&2; exit 1; }
	mkdir -p $(USERSPACE_BUILD_DIR)
	@set -e; $(build_musl_ldso_fixtures)

# DunitWM retains the native gui_server path and build contract.
.PHONY: dunitwm-source
dunitwm-source:
	@if [ ! -f $(USERSPACE_DIR)/system_apps/gui_server/Cargo.toml ]; then \
		if [ -f .gitmodules ] && command -v git >/dev/null 2>&1; then \
			git submodule update --init --recursive $(USERSPACE_DIR)/system_apps/gui_server; \
		else \
			echo "DunitWM source is missing; use a recursive checkout of DunitOS." >&2; exit 1; \
		fi; \
	fi
	@test -f $(USERSPACE_DIR)/system_apps/gui_server/Cargo.toml

ifneq ($(filter gui_server,$(USERSPACE_APPS)),)
userspace: dunitwm-source
endif
userspace:
	mkdir -p $(USERSPACE_BUILD_DIR)
	rm -f $(USERSPACE_BUILD_DIR)/*
	@set -e; for app in $(USERSPACE_APPS); do \
		echo "[USERSPACE] building $$app"; \
		(cd $(USERSPACE_DIR)/system_apps/$$app && $(CARGO) build $(USERSPACE_CARGO_FLAGS)); \
		cp $(USERSPACE_DIR)/system_apps/$$app/target/x86_64-unknown-none/release/$$app $(USERSPACE_BUILD_DIR)/$$app; \
	done
ifneq ($(WITH_TOOLCHAIN),false)
	@echo "[USERSPACE] building c_hello (freestanding C, Dunit ABI v0 conformance)"
	$(DUNIT_NATIVE_CC_ENV) "$(DUNIT_NATIVE_CC)" -ffreestanding -nostdlib -nostartfiles -static -no-pie -fno-pic -m64 \
		-fno-stack-protector -fno-asynchronous-unwind-tables -fcf-protection=none \
		-I abi/include -O2 \
		-o $(USERSPACE_BUILD_DIR)/c_hello \
		$(USERSPACE_DIR)/ctests/crt0.s $(USERSPACE_DIR)/ctests/hello.c \
		-Wl,-T,$(USERSPACE_DIR)/userspace.ld -Wl,--build-id=none
	@echo "[USERSPACE] building musl ctests ($(MUSL_CTESTS)) against the Dunit port"
	@if [ ! -f $(MUSL_DIR)/tools/dunit/build-libc.sh ] && [ -f .gitmodules ] && \
	   { [ -d .git ] || [ -f .git ]; } && command -v git >/dev/null 2>&1; then \
		echo "[USERSPACE] fetching $(MUSL_DIR) submodule (git submodule update --init)"; \
		git submodule update --init --recursive $(MUSL_DIR) || \
			echo "[USERSPACE] WARNING: submodule fetch failed (offline?)"; \
	fi
	@if [ -f $(MUSL_DIR)/tools/dunit/build-libc.sh ]; then set -e; \
		CC=$(CC) python3 tools/ensure_musl_sysroot.py; \
		$(DUNIT_MUSL_CC) -Os -ffunction-sections -fdata-sections \
			-Wl,--gc-sections -I third_party/audio-decoding \
			-o $(USERSPACE_BUILD_DIR)/play $(USERSPACE_DIR)/system_apps/play/main.c; \
		python3 tools/ensure_c_ui.py --sysroot $(abspath $(MUSL_SYSROOT)); \
		$(DUNIT_NATIVE_CC_ENV) python3 tools/ensure_posix_sockets.py --sysroot $(abspath $(MUSL_SYSROOT)); \
		for prog in $(MUSL_CTESTS); do \
			echo "  [MUSL] $$prog"; \
			$(DUNIT_MUSL_CC) -O2 \
				-o $(USERSPACE_BUILD_DIR)/$$prog \
				$(USERSPACE_DIR)/ctests/$$prog.c; \
		done; \
		for prog in $(MUSL_SOCKET_CTESTS); do \
			echo "  [MUSL-SOCKETS] $$prog"; \
			$(DUNIT_MUSL_CC) -O2 -Wall -Wextra -Werror \
				-o $(USERSPACE_BUILD_DIR)/$$prog $(USERSPACE_DIR)/ctests/$$prog.c \
				-ldunit_posix_sockets; \
		done; \
		$(build_musl_ldso_fixtures) \
		echo "  [MUSL-DSO] libdunit_disk_pressure.so"; \
		$(DUNIT_MUSL_CC) -shared -O2 -Wall -Wextra -Werror \
			-Wl,-soname,libdunit_disk_pressure.so -Wl,-z,relro,-z,now \
			-o $(USERSPACE_BUILD_DIR)/libdunit_disk_pressure.so \
			$(USERSPACE_DIR)/ctests/dso_disk_pressure.c; \
		echo "  [MUSL-DSO] musl_disk_pressure_worker"; \
		$(DUNIT_MUSL_CC) -dynamic -O2 -Wall -Wextra -Werror \
			-Wl,-z,relro,-z,now -Wl,--hash-style=gnu \
			-o $(USERSPACE_BUILD_DIR)/musl_disk_pressure_worker \
			$(USERSPACE_DIR)/ctests/musl_disk_pressure_worker.c; \
	else echo "[USERSPACE] WARNING: $(MUSL_DIR) unavailable (not a git checkout or offline); musl ctests skipped. Fetch with: git submodule update --init --recursive"; fi
	@echo "[USERSPACE] building tcc ctests ($(TCC_CTESTS)) with the Dunit cross-tcc"
	@if [ ! -f $(TCC_DIR)/tools/dunit/build-tcc.sh ] && [ -f .gitmodules ] && \
	   { [ -d .git ] || [ -f .git ]; } && command -v git >/dev/null 2>&1; then \
		echo "[USERSPACE] fetching $(TCC_DIR) submodule (git submodule update --init)"; \
		git submodule update --init --recursive $(TCC_DIR) || \
			echo "[USERSPACE] WARNING: tcc submodule fetch failed (offline?)"; \
	fi
	@if [ -f $(TCC_DIR)/tools/dunit/build-tcc.sh ] && [ -f $(abspath $(MUSL_LIBC)) ]; then set -e; \
		CC=$(CC) python3 tools/ensure_tcc.py --sysroot $(abspath $(MUSL_SYSROOT)); \
		for prog in $(TCC_CTESTS); do \
			echo "  [TCC] $$prog"; \
			$(abspath $(TCC_BIN)) -B$(abspath $(TCC_DIR)) -L$(abspath $(TCC_DIR)) \
				-o $(USERSPACE_BUILD_DIR)/$$prog \
				$(USERSPACE_DIR)/ctests/$$prog.c; \
		done; \
	else echo "[USERSPACE] WARNING: $(TCC_DIR) unavailable or sysroot missing; tcc ctests skipped. Fetch with: git submodule update --init --recursive"; fi
	@echo "[USERSPACE] building system Lua and DWM Lua with Dunit TinyCC"
	@test -x $(TCC_BIN) || { echo "Lua requires the Dunit cross-TCC and musl sysroot" >&2; exit 1; }
	$(TCC_BIN) -std=c11 -Wall -Wextra -B$(abspath $(TCC_DIR)) -L$(abspath $(TCC_DIR)) \
		-Ithird_party/lua/src userspace/ctests/lua_spike.c $(LUA_SOURCES) \
		-o $(USERSPACE_BUILD_DIR)/lua_spike
	$(TCC_BIN) -std=c11 -Wall -Wextra -B$(abspath $(TCC_DIR)) -L$(abspath $(TCC_DIR)) \
		-Ithird_party/lua/src userspace/system_apps/dwm_lua/main.c $(LUA_SOURCES) \
		-o $(USERSPACE_BUILD_DIR)/dwm_lua
	$(TCC_BIN) -std=c11 -Wall -Wextra -B$(abspath $(TCC_DIR)) -L$(abspath $(TCC_DIR)) \
		-Ithird_party/lua/src -include config/lua.h $(LUA_FULL_SOURCES) third_party/lua/src/lua.c \
		-o $(BUILD_DIR)/dunit-lua
	$(TCC_BIN) -std=c11 -Wall -Wextra -B$(abspath $(TCC_DIR)) -L$(abspath $(TCC_DIR)) \
		-Ithird_party/lua/src -include config/lua.h $(LUA_SOURCES) third_party/lua/src/luac.c \
		-o $(BUILD_DIR)/dunit-luac
	@printf '%s\n' '-std=c11' '-I/system/src/lua' '-include' '/system/src/lua/dunit-config.h' \
		'-o' '/tmp/lua' $(addprefix /system/src/lua/,$(notdir $(LUA_FULL_SOURCES))) \
		'/system/src/lua/lua.c' > $(BUILD_DIR)/lua-build.rsp
	@if [ -f $(TCC_DIR)/tools/dunit/build-tcc-dunit.sh ] && [ -f $(TCC_DIR)/config.h ] && [ -f $(abspath $(MUSL_LIBC)) ]; then set -e; \
		rm -f $(abspath $(BUILD_DIR))/dunit-tcc; \
		echo "[USERSPACE] building on-device Dunit tcc -> /system/bin/tcc"; \
		DUNIT_HOST_CC="$(CC)" "$(DUNIT_NATIVE_CC)" --report-dunit-isa; \
		$(DUNIT_NATIVE_CC_ENV) DUNIT_TCC_LINK_MAP="$(abspath $(BUILD_DIR))/dunit-tcc.map" \
			$(TCC_DIR)/tools/dunit/build-tcc-dunit.sh $(abspath $(MUSL_SYSROOT)) $(abspath $(BUILD_DIR))/dunit-tcc; \
		"$(DUNIT_NATIVE_CC)" --report-dunit-link-map "$(abspath $(BUILD_DIR))/dunit-tcc.map"; \
		$(abspath $(MUSL_SYSROOT))/bin/x86_64-dunit-strip $(abspath $(BUILD_DIR))/dunit-tcc 2>/dev/null || strip $(abspath $(BUILD_DIR))/dunit-tcc 2>/dev/null || true; \
	else echo "[USERSPACE] on-device tcc skipped (tcc fork/config/sysroot missing)"; fi
	$(DUNIT_NATIVE_CC_ENV) python3 tools/libc_test.py build --cc "$(abspath $(MUSL_SYSROOT))/bin/dunit-cc" --out-dir $(USERSPACE_BUILD_DIR)
	python3 tools/dunit_sdk.py --sysroot $(MUSL_SYSROOT) --output $(MUSL_SYSROOT)/share/dunit-sdk/cross
	@static_elfs=""; dyn_elfs=""; \
	for f in $(USERSPACE_BUILD_DIR)/*; do \
		case "$$(basename "$$f")" in \
			*.so|musl_ldso|musl_ldso_nopie|musl_disk_pressure_worker) dyn_elfs="$$dyn_elfs $$f" ;; \
			*) static_elfs="$$static_elfs $$f" ;; \
		esac; \
	done; \
	python3 tools/check_userspace_elf.py $$static_elfs $(BUILD_DIR)/dunit-lua $(BUILD_DIR)/dunit-luac $(BUILD_DIR)/dunit-tcc; \
	if [ -n "$$dyn_elfs" ]; then \
		python3 tools/check_userspace_elf.py --allow-dynamic $$dyn_elfs $(MUSL_SYSROOT)/lib/libc.so; \
	fi
else
	python3 tools/check_userspace_elf.py $(USERSPACE_BUILD_DIR)/*
endif
	@echo "Userspace programs built in $(USERSPACE_BUILD_DIR)/"

iso: $(BUILD_DIR)/kernel.elf userspace
	test -f $(LIMINE_CONFIG)
	@if [ ! -d limine ]; then \
		echo "[ISO] cloning Limine bootloader (v8.x-binary)"; \
		git clone https://github.com/limine-bootloader/limine.git --branch=v8.x-binary --depth=1; \
	fi
	@if [ ! -x limine/limine ]; then \
		echo "[ISO] building Limine host tool"; \
		$(CC) -O2 -o limine/limine limine/limine.c; \
	fi
	python3 tools/install_disk.py $(BUILD_DIR)/installer-esp.img --esp-image-only --no-build --config $(LIMINE_CONFIG) --profile $(IMAGE_PROFILE) $(if $(INITRD_OVERLAY),--initrd-overlay "$(INITRD_OVERLAY)",) --yes-i-know-this-erases-the-disk
	rm -rf $(ISO_DIR)
	mkdir -p $(ISO_DIR)/boot/limine
	cp $(BUILD_DIR)/kernel.elf $(ISO_DIR)/boot/
	# The default Ventoy ISO mapping can corrupt the module named initrd.img.
	cp $(BUILD_DIR)/initrd.img $(ISO_DIR)/boot/root-archive.bin
	cp $(BUILD_DIR)/installer-esp.img $(ISO_DIR)/boot/
	cp $(BUILD_DIR)/installer-bios.bin $(ISO_DIR)/boot/
	sed '/^[[:space:]]*module_path:/s@boot():/boot/initrd\.img$$@boot():/boot/root-archive.bin@' \
		$(LIMINE_CONFIG) > $(ISO_DIR)/boot/limine/limine.conf
ifneq ($(WITH_DESKTOP),false)
	test -f assets/gui/background.png && cp assets/gui/background.png $(ISO_DIR)/boot/background.png || true
	test -f assets/boot/limine.png && cp assets/boot/limine.png $(ISO_DIR)/boot/limine.png || true
endif
	cp limine/limine-bios.sys $(ISO_DIR)/boot/limine/
	cp limine/limine-bios-cd.bin $(ISO_DIR)/boot/limine/
	cp limine/limine-uefi-cd.bin $(ISO_DIR)/boot/limine/
	mkdir -p $(ISO_DIR)/EFI/BOOT
	cp limine/BOOTX64.EFI $(ISO_DIR)/EFI/BOOT/
	xorriso -as mkisofs -b boot/limine/limine-bios-cd.bin \
		-no-emul-boot -boot-load-size 4 -boot-info-table \
		--efi-boot boot/limine/limine-uefi-cd.bin \
		-efi-boot-part --efi-boot-image --protective-msdos-label \
		$(ISO_DIR) -o $(ISO_PATH) 2>/dev/null || \
	xorriso -as mkisofs -b boot/limine/limine-bios-cd.bin \
		-no-emul-boot -boot-load-size 4 -boot-info-table \
		--efi-boot boot/limine/limine-uefi-cd.bin \
		-efi-boot-part --efi-boot-image --protective-msdos-label \
		"$$(pwd)/$(ISO_DIR)" -o "$$(pwd)/$(ISO_PATH)"
	./limine/limine bios-install $(ISO_PATH)
	@echo "ISO created at $(ISO_PATH) using $(LIMINE_CONFIG)"

iso-test-terminal:
	$(MAKE) iso LIMINE_CONFIG=limine_test_terminal.conf

iso-test-gui:
	$(MAKE) iso LIMINE_CONFIG=limine_test_gui.conf

iso-dwm:
	$(MAKE) iso IMAGE_PROFILE=dwm LIMINE_CONFIG=$(shell python3 tools/image_profile.py dwm --field boot_config) ISO_PATH=$(BUILD_DIR)/dunit_dwm.iso

iso-minimal:
	$(MAKE) iso IMAGE_PROFILE=minimal LIMINE_CONFIG=$(shell python3 tools/image_profile.py minimal --field boot_config) ISO_PATH=$(BUILD_DIR)/dunit_minimal.iso

# Recursive builds intentionally run sequentially: staging and kernel are shared.
iso-release:
	$(MAKE) iso-dwm
	$(MAKE) iso-minimal

disk-image: all userspace
	python3 tools/install_disk.py $(BUILD_DIR)/dunit-disk.img --config $(LIMINE_CONFIG) --profile $(IMAGE_PROFILE) --no-build --yes-i-know-this-erases-the-disk

# Optional native-C fixtures for a separately built installed image. This
# target neither runs the stock userspace recipe nor fetches submodules.
installed-native-c:
	CC="$(CC)" python3 tools/build_installed_native_c.py

run: iso
	$(QEMU) $(QEMU_ACCEL) $(QEMU_EXTRA) -boot d -cdrom $(ISO_PATH) -m $(QEMU_MEM) -serial stdio -display $(QEMU_DISPLAY) $(QEMU_VGA) $(QEMU_USB_INPUT) -boot menu=on

run-gui: iso-test-gui
	$(QEMU) $(QEMU_ACCEL) $(QEMU_EXTRA) -boot d -cdrom $(ISO_PATH) -m $(QEMU_MEM) -serial stdio -display $(QEMU_DISPLAY) $(QEMU_VGA) $(QEMU_USB_INPUT) -boot menu=on

run-dwm: iso-dwm
	$(QEMU) $(QEMU_ACCEL) $(QEMU_EXTRA) -boot d -cdrom $(BUILD_DIR)/dunit_dwm.iso -m $(QEMU_MEM) -serial stdio -display $(QEMU_DISPLAY) $(QEMU_VGA) $(QEMU_USB_INPUT) -boot menu=on

run-terminal: iso
	$(QEMU) $(QEMU_ACCEL) $(QEMU_EXTRA) -boot d -cdrom $(ISO_PATH) -m $(QEMU_MEM) -serial stdio -nographic $(QEMU_USB_INPUT) -boot menu=on

clean:
	rm -rf $(BUILD_DIR)
	cd $(KERNEL_DIR) && $(CARGO) clean
