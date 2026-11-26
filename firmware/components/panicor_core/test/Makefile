# Host-run unit tests: make -C firmware/components/panicor_core/test
ROOT    := ../../../..
CORE    := ..
BNO     := ../../bno08x
OUT     ?= build
CC      ?= cc
CFLAGS  ?= -O1 -g
CFLAGS  += -std=c11 -Wall -Wextra -Werror -Wshadow -Wconversion -Wno-sign-conversion \
           -fsanitize=address,undefined -fno-sanitize-recover=all \
           -I$(CORE)/include -I$(BNO)/include \
           -DVECTORS_PATH=\"$(abspath $(ROOT)/docs/test-vectors/vectors.txt)\"
LDLIBS  += -lm

SRCS := test_core.c $(CORE)/src/pc_link.c $(CORE)/src/pc_app.c $(CORE)/src/pc_detect.c $(CORE)/src/pc_mesh.c \
        $(BNO)/src/bno08x_proto.c

.PHONY: test clean
test: $(OUT)/test_core
	./$(OUT)/test_core

$(OUT)/test_core: $(SRCS) $(wildcard $(CORE)/include/*.h) $(BNO)/include/bno08x_proto.h
	mkdir -p $(OUT)
	$(CC) $(CFLAGS) -o $@ $(SRCS) $(LDLIBS)

clean:
	rm -rf $(OUT)
