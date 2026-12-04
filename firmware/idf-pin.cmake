# One ESP-IDF state for every firmware build (PLAN.md C41 a): the release/v6.1 commit in
# firmware/idf-version (`git describe --tags` of the ESP-IDF tree, ~/esp/esp-idf-v6.1). A build
# with another ESP-IDF stops here, so device, bootloader and interop builds cannot mix states.
file(STRINGS "${CMAKE_CURRENT_LIST_DIR}/idf-version" panicor_idf_want LIMIT_COUNT 1)
idf_build_get_property(panicor_idf_have IDF_VER)
if(NOT panicor_idf_have STREQUAL panicor_idf_want)
    message(FATAL_ERROR "ESP-IDF ${panicor_idf_have} at $ENV{IDF_PATH}: this project is pinned to "
                        "${panicor_idf_want} (firmware/idf-version). Use ~/esp/esp-idf-v6.1/export.sh.")
endif()
