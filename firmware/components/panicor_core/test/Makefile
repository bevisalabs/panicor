# Host-run unit tests: make -C firmware/components/panicor_core/test
ROOT    := ../../../..
CORE    := ..
BNO     := ../../bno08x
OUT     ?= build
CC      ?= cc
CFLAGS  ?= -O1 -g
CFLAGS  += -std=c11 -Wall -Wextra -Werror -Wshadow -Wconversion -Wno-sign-conversion \
           -fsanitize=address,undefined -fno-sanitize-recover=all \
           -I$(CORE)/include -I$(BNO)/include -I../../panicor_tee/include \
           -DVECTORS_PATH=\"$(abspath $(ROOT)/docs/test-vectors/vectors.txt)\"
LDLIBS  += -lm

SRCS := test_core.c $(CORE)/src/pc_link.c $(CORE)/src/pc_app.c $(CORE)/src/pc_detect.c $(CORE)/src/pc_mesh.c $(CORE)/src/pc_security.c $(CORE)/src/pc_harden.c $(CORE)/src/pc_version.c ../../panicor_tee/pc_tbs.c \
        $(BNO)/src/bno08x_proto.c

BNO_SRCS := test_bno.c $(BNO)/src/bno08x_core.c $(BNO)/src/bno08x_proto.c

# firmware/main/sensor.c on pthreads against a fake bno08x driver (sensor_host/)
MAIN        := ../../../main
SENSOR_SRCS := test_sensor.c sensor_host/shim.c $(MAIN)/sensor.c $(CORE)/src/pc_detect.c $(BNO)/src/bno08x_proto.c
SENSOR_DEPS := $(SENSOR_SRCS) $(MAIN)/sensor.h $(wildcard sensor_host/*.h sensor_host/freertos/*.h)

.PHONY: test clean
test: $(OUT)/test_core $(OUT)/test_bno $(OUT)/test_sensor
	./$(OUT)/test_core
	./$(OUT)/test_bno
	./$(OUT)/test_sensor

$(OUT)/test_sensor: $(SENSOR_DEPS)
	mkdir -p $(OUT)
	$(CC) $(CFLAGS) -pthread -Isensor_host -I$(MAIN) -DCOMMAND_TIMEOUT_MS=300 -o $@ $(SENSOR_SRCS) $(LDLIBS)

$(OUT)/test_bno: $(BNO_SRCS) $(BNO)/include/bno08x_core.h $(BNO)/include/bno08x_proto.h
	mkdir -p $(OUT)
	$(CC) $(CFLAGS) -o $@ $(BNO_SRCS) $(LDLIBS)

$(OUT)/test_core: $(SRCS) tbs_vectors.h $(wildcard $(CORE)/include/*.h) $(BNO)/include/bno08x_proto.h
	mkdir -p $(OUT)
	$(CC) $(CFLAGS) -o $@ $(SRCS) $(LDLIBS)

clean:
	rm -rf $(OUT)
