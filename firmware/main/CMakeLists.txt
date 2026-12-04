set(srcs "app_main.c" "usb_link.c" "session.c" "challenge.c" "provision.c" "sensor.c" "store.c" "rng.c" "tamper.c" "epoch.c"
         "secinfo.c" "update_ota.c" "pcrypto.c" "hostlog.c" "bootslot.c" "secfuse.c")
# Requirements are resolved before Kconfig values exist, so they do not depend on CONFIG_*.
set(priv_requires panicor_core bno08x esp_driver_gpio esp_driver_usb_serial_jtag esp_timer nvs_flash mbedtls
                  bootloader_support efuse app_update esp_app_format esp_bootloader_format spi_flash esp_partition)

# A devkit's defaults file names its board; building it for another chip would put the pins
# of one board onto the other (the target comes from -D IDF_TARGET, not from that file).
if(CONFIG_PANICOR_BOARD MATCHES "^devkit-(c5|h2)$")
    set(board_target "esp32${CMAKE_MATCH_1}")
    if(NOT IDF_TARGET STREQUAL board_target)
        message(FATAL_ERROR "board ${CONFIG_PANICOR_BOARD} needs -D IDF_TARGET=${board_target} (target is ${IDF_TARGET})")
    endif()
endif()

if(CONFIG_PANICOR_KEYSTORE_EFUSE_ECDSA)
    list(APPEND srcs "keystore_ecdsa.c")
else()
    list(APPEND srcs "keystore_sw.c")
endif()

idf_component_register(SRCS ${srcs}
                       INCLUDE_DIRS "."
                       PRIV_REQUIRES ${priv_requires})
