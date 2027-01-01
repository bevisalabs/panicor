cmake_minimum_required(VERSION 3.16)
# Only what main needs (and its dependencies): smaller build, and no unused ESP-IDF components
# (ESP-IDF 6.1's esp-tls did not compile with TLS 1.3 for the earlier ESP32-H2, an upstream bug).
# esp_tee and the REE side of its secure storage: their Kconfig must be visible for the TEE
# profile (PLAN.md C46); without SECURE_ENABLE_TEE they add no code.
set(EXTRA_COMPONENT_DIRS "$ENV{IDF_PATH}/components/esp_tee/subproject/components/tee_sec_storage"
                         "$ENV{IDF_PATH}/components/esp_tee/subproject/components/tee_ota_ops")
set(COMPONENTS main esp_tee tee_sec_storage tee_ota_ops panicor_tee)

# Image version (esp_app_desc_t.version, PLAN.md C44): "<major>.<minor>.<patch>+<build>.g<commit>"
# with <build> = commits on this branch, which only grows; the dongle and the host refuse an
# update to a smaller build (pc_version.h). "-dirty": uncommitted changes in firmware/.
file(STRINGS "${CMAKE_CURRENT_LIST_DIR}/main/version.h" panicor_v REGEX "#define FW_VERSION_(MAJOR|MINOR|PATCH)")
string(REGEX REPLACE ".*MAJOR ([0-9]+).*MINOR ([0-9]+).*PATCH ([0-9]+).*" "\\1.\\2.\\3" panicor_semver "${panicor_v}")
execute_process(COMMAND git rev-list --count HEAD WORKING_DIRECTORY ${CMAKE_CURRENT_LIST_DIR}
                OUTPUT_VARIABLE panicor_build OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
execute_process(COMMAND git rev-parse --short=7 HEAD WORKING_DIRECTORY ${CMAKE_CURRENT_LIST_DIR}
                OUTPUT_VARIABLE panicor_commit OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
execute_process(COMMAND git status --porcelain -- . WORKING_DIRECTORY ${CMAKE_CURRENT_LIST_DIR}
                OUTPUT_VARIABLE panicor_dirty OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
if(NOT panicor_build)
    message(FATAL_ERROR "no git build number (PLAN.md C44): build from the git checkout")
endif()
set(PROJECT_VER "${panicor_semver}+${panicor_build}.g${panicor_commit}")
if(panicor_dirty)
    set(PROJECT_VER "${PROJECT_VER}-dirty")
endif()
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
# panicor's TEE services (PLAN.md C46), registered before project()
include(${CMAKE_CURRENT_LIST_DIR}/components/panicor_tee/tee_project.cmake)
project(panicor)
include(${CMAKE_CURRENT_LIST_DIR}/idf-pin.cmake)
