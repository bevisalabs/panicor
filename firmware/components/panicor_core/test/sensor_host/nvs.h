/* Host shim: the NVS error code sensor.c compares with (the store is faked in shim.c). */
#pragma once
#include "esp_err.h"
#define ESP_ERR_NVS_NOT_FOUND 0x1102
