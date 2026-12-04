cmake_minimum_required(VERSION 3.16)
# Only what main needs (and its dependencies): smaller build, and no unused ESP-IDF components
# (ESP-IDF 6.1's esp-tls did not compile with TLS 1.3 for the earlier ESP32-H2, an upstream bug).
set(COMPONENTS main)
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
project(panicor)
include(${CMAKE_CURRENT_LIST_DIR}/idf-pin.cmake)
