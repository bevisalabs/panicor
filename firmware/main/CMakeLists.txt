set(srcs "app_main.c" "usb_link.c" "session.c" "challenge.c" "provision.c" "sensor.c" "store.c" "rng.c" "tamper.c" "epoch.c"
         "secinfo.c" "update_ota.c" "pcrypto.c" "hostlog.c" "bootslot.c" "secfuse.c" "usj.c" "attest.c" "update_tee.c")
# Requirements are resolved before Kconfig values exist, so they do not depend on CONFIG_*.
set(priv_requires panicor_core bno08x esp_driver_gpio esp_driver_usb_serial_jtag esp_timer nvs_flash mbedtls
                  bootloader_support efuse app_update esp_app_format esp_bootloader_format spi_flash esp_partition
                  panicor_tee tee_sec_storage tee_ota_ops)

if(CONFIG_SECURE_ENABLE_TEE)
    list(APPEND srcs "keystore_tee.c")
    if(CONFIG_PANICOR_TEE_SELFTEST)
        list(APPEND srcs "tee_selftest.c")
        set(selftest_inc "../components/panicor_core/test")
    endif()
elseif(CONFIG_PANICOR_KEYSTORE_EFUSE_ECDSA)
    list(APPEND srcs "keystore_ecdsa.c")
else()
    list(APPEND srcs "keystore_sw.c")
endif()

idf_component_register(SRCS ${srcs}
                       INCLUDE_DIRS "."
                       PRIV_INCLUDE_DIRS ${selftest_inc}
                       PRIV_REQUIRES ${priv_requires})
