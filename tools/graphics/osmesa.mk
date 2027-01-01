# Use Mesa's own classic software driver and GL dispatch source lists.
TOP := ../..
include sources.mak
sources := $(MESA_SOURCES) $(GLAPI_SOURCES) drivers/osmesa/osmesa.c
objects := $(addprefix $(OUT)/,$(sources:.c=.o))

$(OUT)/libOSMesa.a: $(objects)
	ar rcs $@ $^

$(OUT)/%.o: %.c
	@mkdir -p $(@D)
	$(DCC) -std=gnu99 -O1 -fno-strict-aliasing -fPIC -DPTHREADS -D_GNU_SOURCE -U__linux__ -D__DUNIT__ \
		$(INCLUDE_DIRS) -Imain -c $< -o $@
