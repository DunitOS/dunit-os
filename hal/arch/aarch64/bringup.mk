.PHONY: kernel-aarch64-early arm64-smoke-esp
kernel-aarch64-early: | $(BUILD_DIR)
	cd $(KERNEL_DIR) && $(CARGO) build --locked --release --target aarch64-unknown-none
	$(LD_LLD) -m aarch64elf -T $(KERNEL_DIR)/linker.ld -z max-page-size=0x1000 --gc-sections \
		-o $(BUILD_DIR)/green-tea-aarch64.elf $(KERNEL_DIR)/target/aarch64-unknown-none/release/libkernel.a

# Disposable FAT file, never a host device. Limine boot assets come from
# the same v8.x-binary checkout as the existing x86 build.
arm64-smoke-esp: kernel-aarch64-early
	python3 tools/arm64_boot_image.py --out-dir $(BUILD_DIR) \
		--loader limine/BOOTAA64.EFI --kernel $(BUILD_DIR)/green-tea-aarch64.elf
