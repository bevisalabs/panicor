set(srcs "app_main.c" "usb_link.c" "session.c" "provision.c" "sensor.c" "store.c" "rng.c")
set(priv_requires panicor_core bno08x esp_driver_gpio esp_timer nvs_flash mbedtls bootloader_support esp_tinyusb)

if(CONFIG_PANICOR_KEYSTORE_ATECC608)
    list(APPEND srcs "keystore_atecc.c")
    list(APPEND priv_requires esp-cryptoauthlib)
else()
    list(APPEND srcs "keystore_sw.c")
endif()

idf_component_register(SRCS ${srcs}
                       INCLUDE_DIRS "."
                       PRIV_REQUIRES ${priv_requires})
