/* Host shim: logs go to stderr only with SENSOR_TEST_VERBOSE set. */
#pragma once
void shim_log(const char *level, const char *tag, const char *fmt, ...) __attribute__((format(printf, 3, 4)));
#define ESP_LOGE(tag, ...) shim_log("E", tag, __VA_ARGS__)
#define ESP_LOGW(tag, ...) shim_log("W", tag, __VA_ARGS__)
#define ESP_LOGI(tag, ...) shim_log("I", tag, __VA_ARGS__)
