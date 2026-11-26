set(fw "${CMAKE_CURRENT_LIST_DIR}/../../../main")
idf_component_register(SRCS "${fw}/app_main.c" "${fw}/session.c" "${fw}/provision.c" "${fw}/store.c"
                            "${fw}/keystore_sw.c" "${fw}/epoch.c"
                            "usb_link_pty.c" "sensor_sim.c" "tamper_sim.c" "secinfo_sim.c" "rng_linux.c" "linux_shims.c"
                       INCLUDE_DIRS "stubs" "${fw}"
                       PRIV_REQUIRES panicor_core nvs_flash esp_partition esp_timer mbedtls esp_hw_support)
target_compile_definitions(${COMPONENT_LIB} PRIVATE CONFIG_PANICOR_KEYSTORE_SOFTWARE=1)
