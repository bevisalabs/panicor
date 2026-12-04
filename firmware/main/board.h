/*
 * Pin assignment of the ESP32-C5 (PLAN.md C40, C42). One header for the devkit wiring
 * (docs/sensor-wiring.md), the PCB (hardware/gen/design.py, being redone for the C5: PLAN.md
 * C43; until then every C5 build uses the devkit map) and the firmware.
 *
 * Devkit: ESP32-C5HF4 board (3V3, IO1-IO10, RX = IO12, TX = IO11, IO15) with the BNO085
 * breakout. Avoided: strapping IO2 (also the crystal selection), IO3, IO7, IO27, IO28;
 * USB-Serial-JTAG IO13 (D-) / IO14 (D+); UART0 TX IO11 (console output); IO0/IO1 would take a
 * 32 kHz crystal on a PCB (IO1 is MOSI here). The mesh is on LP GPIOs (IO4/IO5) so that an
 * LP-core check stays possible (battery variant). SPI goes through the GPIO matrix where the
 * IO_MUX pins are taken, which is fine at 3 MHz.
 *
 * The linux interop build (firmware/test/linux-device) uses this map; only the pins it
 * simulates are touched there.
 */
#pragma once

#include "driver/gpio.h"
#include "sdkconfig.h"

#define BOARD_BNO_SPI_HOST      SPI2_HOST
#define BOARD_BNO_SPI_HZ        (3 * 1000 * 1000)   /* SPI mode 3, max 3 MHz */

#define BOARD_BNO_SCK           GPIO_NUM_6    /* SPI2 IO_MUX CLK -> BNO pin 19 H_SCL/SCK       */
#define BOARD_BNO_MOSI          GPIO_NUM_1    /* -> BNO pin 17 SA0/H_MOSI                      */
#define BOARD_BNO_MISO          GPIO_NUM_8    /* <- BNO pin 20 H_SDA/H_MISO                    */
#define BOARD_BNO_CS            GPIO_NUM_10   /* SPI2 IO_MUX CS -> BNO pin 18 H_CSN            */
#define BOARD_BNO_INT           GPIO_NUM_9    /* <- BNO pin 14 H_INTN (active low)             */
/* Devkit: NRST on a GPIO (CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO, IO15). A PCB ties the BNO085
 * NRST to the ESP32's EN net (PLAN.md C12): no GPIO, software reset only. */
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO >= 0
#define BOARD_BNO_RST           ((gpio_num_t)CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO)
#else
#define BOARD_BNO_RST           GPIO_NUM_NC
#endif
/* IO12 is UART0 RX: the console takes no input (IO11 TX still logs). */
#define BOARD_BNO_WAKE          GPIO_NUM_12   /* -> BNO pin 6 PS0/WAKE (high at reset)         */
#define BOARD_BNO_BOOTN         GPIO_NUM_NC   /* BOOTN only pulled up (no BNO firmware update) */
/* No status LED: no free pin on the devkit (BOARD_LED undefined). */
/* Tamper mesh: drive a random pattern on OUT and read it back on IN; a cut line (open) or
 * contact with GND (short) changes the read-back. Devkit: a wire from IO4 to IO5. */
#define BOARD_HAS_MESH          1
#define BOARD_MESH_OUT          GPIO_NUM_4
#define BOARD_MESH_IN           GPIO_NUM_5
/* Switch loop (PLAN.md C34 #5): normally-closed switches in series to GND, internal pull-up;
 * high = a switch open or the wire cut (CONFIG_PANICOR_SWITCH_GPIO; none on the devkit). */
#if defined(CONFIG_PANICOR_SWITCH_GPIO) && CONFIG_PANICOR_SWITCH_GPIO >= 0
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO == CONFIG_PANICOR_SWITCH_GPIO
#error "CONFIG_PANICOR_SWITCH_GPIO is the BNO085 NRST GPIO"
#endif
#define BOARD_HAS_SWITCH        1
#define BOARD_SWITCH            ((gpio_num_t)CONFIG_PANICOR_SWITCH_GPIO)
#endif
