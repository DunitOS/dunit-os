# Khronos Vulkan-Loader 1.4.309. Unix paths, no Linux device sorting or WSI.
sources := allocation.c cJSON.c debug_utils.c extension_manual.c loader_environment.c \
	gpa_helper.c loader.c log.c loader_json.c settings.c terminator.c trampoline.c \
	unknown_function_handling.c wsi.c
objects := $(addprefix $(OUT)/,$(sources:.c=.o))
$(OUT)/libvulkan.so.1: $(objects)
	$(DCC) -shared -Wl,-soname,libvulkan.so.1,-z,defs,-z,noexecstack,-z,now,-z,relro -o $@ $^ -ldl -lpthread -lm
$(OUT)/%.o: %.c
	@mkdir -p $(@D)
	$(DCC) -std=gnu11 -O1 -fPIC -fvisibility=hidden -I. -Igenerated -I$(HEADERS) \
		-D_GNU_SOURCE -DHAVE_ALLOCA_H -DHAVE_SECURE_GETENV -U__linux__ -D__DUNIT__ \
		-DSYSCONFDIR='"/system/etc"' -DFALLBACK_CONFIG_DIRS='"/system/etc/xdg"' \
		-DFALLBACK_DATA_DIRS='"/system/share"' -c $< -o $@
