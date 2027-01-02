# The AArch64 native userspace build selects the Minimal
# Rust utilities. Do not select the x86 ELF output, C/musl/TCC, desktop
# applications or installed-system init as though they already ran at EL0.
AARCH64_USERSPACE_TARGET := aarch64-unknown-none-softfloat
AARCH64_USERSPACE_ROOT := $(BUILD_DIR)/architectures/aarch64
AARCH64_USERSPACE_PROGRAMS := $(shell python3 tools/image_profile.py minimal --architecture aarch64 --field programs)

.PHONY: userspace-aarch64-minimal
userspace-aarch64-minimal:
	@set -eu; \
		out="$(abspath $(AARCH64_USERSPACE_ROOT))"; \
		mkdir -p "$$out"; \
		staging=$$(mktemp -d "$$out/.minimal-stage.XXXXXX"); \
		trap 'rm -rf "$$staging"' EXIT HUP INT TERM; \
		for app in $(AARCH64_USERSPACE_PROGRAMS); do \
			echo "[AARCH64 USERSPACE] building $$app"; \
			app_flags=; if [ "$$app" = pbc ]; then app_flags="--features release-discovery"; fi; \
			CARGO_TARGET_DIR="$$out/target" $(CARGO) rustc --locked --release $$app_flags \
				--manifest-path "$(USERSPACE_DIR)/system_apps/$$app/Cargo.toml" \
				--target $(AARCH64_USERSPACE_TARGET) \
				-Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem \
				-- -C link-arg=-z -C link-arg=max-page-size=0x1000 \
				   -C link-arg=-z -C link-arg=noexecstack; \
			cp "$$out/target/$(AARCH64_USERSPACE_TARGET)/release/$$app" "$$staging/$$app"; \
		done; \
		python3 tools/check_userspace_elf.py --arch aarch64 "$$staging"/*; \
		mkdir -p "$$out/userspace"; \
		for app in $(AARCH64_USERSPACE_PROGRAMS); do \
			install -m 755 "$$staging/$$app" "$$out/userspace/$$app"; \
		done; \
		echo "[AARCH64 USERSPACE] validated static Minimal ELFs in $$out/userspace"
