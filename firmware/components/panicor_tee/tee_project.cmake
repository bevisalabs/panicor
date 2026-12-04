# Included by the project's CMakeLists.txt before project(): registers panicor's TEE services
# with the ESP-TEE build (PLAN.md C46). Without SECURE_ENABLE_TEE nothing uses it.
get_filename_component(directory "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE DIRECTORY)
get_filename_component(name ${CMAKE_CURRENT_LIST_DIR} NAME)
idf_build_set_property(CUSTOM_SECURE_SERVICE_YAML ${CMAKE_CURRENT_LIST_DIR}/sec_srv_tbl_panicor.yml APPEND)
idf_build_set_property(CUSTOM_SECURE_SERVICE_COMPONENT_DIR ${directory} APPEND)
idf_build_set_property(CUSTOM_SECURE_SERVICE_COMPONENT ${name} APPEND)
