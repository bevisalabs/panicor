# One ESP-IDF state for every firmware build (PLAN.md C41 a): the release/v6.1 commit in
# firmware/idf-version (`git describe --tags` of the ESP-IDF tree, ~/esp/esp-idf-v6.1). A build
# with another ESP-IDF stops here, so device, bootloader and interop builds cannot mix states.
# git may print the commit with more hex digits once the clone holds more objects (after a
# fetch): the same commit, so the pinned digits are compared as a prefix. "-dirty" never passes.
file(STRINGS "${CMAKE_CURRENT_LIST_DIR}/idf-version" panicor_idf_want LIMIT_COUNT 1)
idf_build_get_property(panicor_idf_have IDF_VER)
string(REGEX REPLACE "([][+.*?^$])" "\\\\\\1" panicor_idf_re "${panicor_idf_want}")
if(NOT panicor_idf_have MATCHES "^${panicor_idf_re}[0-9a-f]*$")
    message(FATAL_ERROR "ESP-IDF ${panicor_idf_have} at $ENV{IDF_PATH}: this project is pinned to "
                        "${panicor_idf_want} (firmware/idf-version). Use ~/esp/esp-idf-v6.1/export.sh.")
endif()
