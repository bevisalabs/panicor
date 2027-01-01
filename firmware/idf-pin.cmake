# One ESP-IDF state for every firmware build (PLAN.md C41 a): the release/v6.1 commit in
# firmware/idf-version (`git describe --tags` of the ESP-IDF tree, ~/esp/esp-idf-v6.1). A build
# with another ESP-IDF stops here, so device, bootloader and interop builds cannot mix states.
# Only the commit counts: git may print it with more hex digits once the clone holds more
# objects (compared as a prefix), and the distance to the tag depends on the clone's tag
# history (the same commit showed as -382- and as -753-). "-dirty" never passes.
file(STRINGS "${CMAKE_CURRENT_LIST_DIR}/idf-version" panicor_idf_want LIMIT_COUNT 1)
idf_build_get_property(panicor_idf_have IDF_VER)
string(REGEX MATCH "-g([0-9a-f]+)$" _ "${panicor_idf_want}")
set(panicor_idf_commit "${CMAKE_MATCH_1}")
if(NOT panicor_idf_commit OR NOT panicor_idf_have MATCHES "-g${panicor_idf_commit}[0-9a-f]*$")
    message(FATAL_ERROR "ESP-IDF ${panicor_idf_have} at $ENV{IDF_PATH}: this project is pinned to "
                        "${panicor_idf_want} (firmware/idf-version). Use ~/esp/esp-idf-v6.1/export.sh.")
endif()
