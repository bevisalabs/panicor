idf_component_register(SRCS "src/bno08x_proto.c" "src/bno08x_core.c" "src/bno08x.c"
                       INCLUDE_DIRS "include"
                       REQUIRES esp_driver_spi esp_driver_gpio
                       PRIV_REQUIRES esp_rom)
