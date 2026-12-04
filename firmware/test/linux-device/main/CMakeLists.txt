set(fw "${CMAKE_CURRENT_LIST_DIR}/../../../main")
idf_component_register(SRCS "${fw}/app_main.c" "${fw}/session.c" "${fw}/challenge.c" "${fw}/provision.c" "${fw}/store.c"
                            "keystore_sim.c" "${fw}/epoch.c" "${fw}/attest.c" "${fw}/pcrypto.c" "${fw}/hostlog.c"
                            "usb_link_pty.c" "update_sim.c" "sensor_sim.c" "tamper_sim.c" "secinfo_sim.c" "rng_linux.c" "linux_shims.c"
                       INCLUDE_DIRS "stubs" "${fw}"
                       PRIV_REQUIRES panicor_core nvs_flash esp_partition esp_timer mbedtls esp_hw_support)

# ESP-IDF release/v6.1 (v6.1.1-382): on the linux target tf-psa-crypto's platform.c calls
# esp_mbedtls_mem_calloc/free (esp_mem.c in the mbedtls component library), which the static
# link order puts before it. Declare the dependency so the linker resolves it.
idf_component_get_property(panicor_mbedtls_lib mbedtls COMPONENT_LIB)
target_link_libraries(tfpsacrypto INTERFACE ${panicor_mbedtls_lib})
