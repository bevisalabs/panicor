# The firmware's link, session and provisioning code as a Linux process (ESP-IDF "linux"
# target): USB is replaced by a pty, the BNO085 by a synthetic sensor. Driven by
# run-interop.sh against the real host tools.
cmake_minimum_required(VERSION 3.16)
set(EXTRA_COMPONENT_DIRS "${CMAKE_CURRENT_LIST_DIR}/../../components/panicor_core")
set(COMPONENTS main)
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
project(panicor-linux-device)
include(${CMAKE_CURRENT_LIST_DIR}/../../idf-pin.cmake)
