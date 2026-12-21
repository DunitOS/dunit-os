# External-project fixture: SDK, profile and LLVM paths can contain spaces.
MODE ?= static
ifneq ($(MODE),static)
ifneq ($(MODE),pie)
$(error MODE must be static or pie)
endif
endif
ifndef SDK
$(error Set SDK to the prefix containing tools/ and sysroot/)
endif
ifndef CXX_PROFILE_DIR
$(error Set CXX_PROFILE_DIR to the generated profiles outside the SDK)
endif
ifndef LLVM_BIN
$(error Set LLVM_BIN to the pinned LLVM bin directory)
endif
PYTHON ?= python3
BUILD := build/$(MODE)
PROFILE := $(CXX_PROFILE_DIR)/cxx-bootstrap-$(MODE).json
CXX_BOOTSTRAP := $(PYTHON) "$(SDK)/tools/sdk/dunit_cxx.py" --profile "$(PROFILE)" --llvm-bin "$(LLVM_BIN)" --trace
DUNIT_CC := $(SDK)/sysroot/bin/x86_64-dunit-cc
DUNIT_AR := $(SDK)/sysroot/bin/x86_64-dunit-ar
C_MODE = $(if $(filter pie,$(MODE)),-fPIE,-fno-pic)

all: $(BUILD)/cpp20_sdk

$(BUILD):
	mkdir -p "$@"

$(BUILD)/main.o: main.cpp bridge.h | $(BUILD)
	$(CXX_BOOTSTRAP) -c "$<" -o "$@"

$(BUILD)/arithmetic.o: arithmetic.cpp bridge.h | $(BUILD)
	$(CXX_BOOTSTRAP) -c "$<" -o "$@"

$(BUILD)/bridge.o: bridge.c bridge.h | $(BUILD)
	"$(DUNIT_CC)" -std=c11 -O2 -Wall -Wextra -Werror $(C_MODE) -c "$<" -o "$@"

$(BUILD)/libproject.a: $(BUILD)/arithmetic.o $(BUILD)/bridge.o
	"$(DUNIT_AR)" rcs "$@" $^

$(BUILD)/cpp20_sdk: $(BUILD)/main.o $(BUILD)/libproject.a
	$(CXX_BOOTSTRAP) --link-only $^ -o "$@"

# Profiles/tool selections are external to Make's source dependency graph.
# Run clean as a separate invocation before rebuilding after either changes.
clean:
	rm -f -- $(addprefix $(BUILD)/,main.o arithmetic.o bridge.o libproject.a cpp20_sdk)

.PHONY: all clean
