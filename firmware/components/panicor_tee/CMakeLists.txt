idf_build_get_property(esp_tee_build ESP_TEE_BUILD)

if(esp_tee_build)
    # Inside the TEE (machine mode).
    # ESP-IDF's ECDSA HAL is not part of its TEE build; the IK service needs it (unchanged).
    idf_component_register(SRCS "panicor_tee_srv.c" "pc_tbs.c" "$ENV{IDF_PATH}/components/esp_hal_security/ecdsa_hal.c"
                           INCLUDE_DIRS include
                           PRIV_REQUIRES main efuse mbedtls tee_sec_storage esp_hal_security esp_security bootloader_support esp_rom esp_system)
else()
    # The app (REE): wrappers around the service calls.
    idf_component_register(SRCS "panicor_tee_ree.c"
                           INCLUDE_DIRS include
                           PRIV_REQUIRES esp_tee)
endif()
