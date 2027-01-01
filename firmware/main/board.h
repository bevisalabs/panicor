/*
 * Pin assignment of the ESP32-C5 (PLAN.md C40, C42, C43): the panicor PCB (default) and the
 * devkit with a BNO085 breakout (CONFIG_PANICOR_BOARD_DEVKIT, sdkconfig.defaults.devkit-c5).
 * Sources: hardware/gen/design.py and hardware/README.md (PCB), docs/sensor-wiring.md (devkit).
 *
 * Both avoid the strapping pins IO2, IO3, IO7, IO25-IO28 for anything sensor-driven or pulled,
 * keep IO13/IO14 for USB-Serial-JTAG (the panicor link) and IO11 (UART0 TX) for the console,
 * use IO12 (UART0 RX, no console input) as WAKE and the LP GPIOs IO4/IO5 for the tamper mesh,
 * and leave IO0/IO1 for a 32 kHz crystal (battery variant). SPI goes through the GPIO matrix
 * where the IO_MUX pins are taken, which is fine at 3 MHz.
 *
 * The linux interop build (firmware/test/linux-device) uses the PCB map; only the pins it
 * simulates are touched there.
 */
#pragma once

#include "driver/gpio.h"
#include "sdkconfig.h"

#define BOARD_BNO_SPI_HOST      SPI2_HOST
#define BOARD_BNO_SPI_HZ        (3 * 1000 * 1000)   /* SPI mode 3, max 3 MHz */

#if CONFIG_PANICOR_BOARD_DEVKIT

/* Devkit: ESP32-C5HF4 board (3V3, IO1-IO10, RX = IO12, TX = IO11, IO15) + BNO085 breakout. */
#define BOARD_BNO_SCK           GPIO_NUM_6    /* SPI2 IO_MUX CLK -> BNO pin 19 H_SCL/SCK       */
#define BOARD_BNO_MOSI          GPIO_NUM_1    /* -> BNO pin 17 SA0/H_MOSI                      */
#define BOARD_BNO_MISO          GPIO_NUM_8    /* <- BNO pin 20 H_SDA/H_MISO                    */
#define BOARD_BNO_CS            GPIO_NUM_10   /* SPI2 IO_MUX CS -> BNO pin 18 H_CSN            */
#define BOARD_BNO_INT           GPIO_NUM_9    /* <- BNO pin 14 H_INTN (active low)             */
#define BOARD_BNO_WAKE          GPIO_NUM_12   /* RX -> BNO pin 6 PS0/WAKE (high at reset)      */
/* No status LED: no free pin on the devkit (BOARD_LED undefined). Mesh: a wire IO4-IO5. */

#else /* the panicor PCB: ESP32-C5-MINI-1-N4, BNO085 on the bottom under the module */

#define BOARD_BNO_SCK           GPIO_NUM_9    /* module pin 21 -> BNO pin 19 H_SCL/SCK         */
#define BOARD_BNO_MOSI          GPIO_NUM_15   /* module pin 26 -> BNO pin 17 SA0/H_MOSI        */
#define BOARD_BNO_MISO          GPIO_NUM_8    /* module pin 20 <- BNO pin 20 H_SDA/H_MISO      */
#define BOARD_BNO_CS            GPIO_NUM_10   /* module pin 22 -> BNO pin 18 H_CSN (R9 pull-up) */
#define BOARD_BNO_INT           GPIO_NUM_24   /* module pin 32 <- BNO pin 14 H_INTN            */
#define BOARD_BNO_WAKE          GPIO_NUM_12   /* module pin 40 (RX0) -> BNO pin 6 PS0/WAKE (R8) */
#define BOARD_LED               GPIO_NUM_23   /* module pin 31, R7 1 kOhm -> D1, active high   */

#endif

/* BNO085 NRST: the PCB ties it to the ESP32's EN net (PLAN.md C12): no GPIO, software reset
 * only. The devkit wires it to a GPIO (CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO, IO15). */
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO >= 0
#define BOARD_BNO_RST           ((gpio_num_t)CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO)
#else
#define BOARD_BNO_RST           GPIO_NUM_NC
#endif
#define BOARD_BNO_BOOTN         GPIO_NUM_NC   /* BOOTN only pulled up (no BNO firmware update) */

/* Tamper mesh: drive a random pattern on OUT and read it back on IN; a cut line (open) or
 * contact with GND (short) changes the read-back. PCB: one meander on In2 under the module
 * and the BNO085 (hardware/gen/gen_pcb.py add_mesh); devkit: a wire from IO4 to IO5. */
#define BOARD_HAS_MESH          1
#define BOARD_MESH_OUT          GPIO_NUM_4
#define BOARD_MESH_IN           GPIO_NUM_5

/* Switch loop (PLAN.md C34 #5): normally-closed switches in series to GND, internal pull-up;
 * high = a switch open or the wire cut. PCB: IO6 -> R12 -> J2 (CONFIG_PANICOR_SWITCH_GPIO
 * default); devkit: none. */
#if defined(CONFIG_PANICOR_SWITCH_GPIO) && CONFIG_PANICOR_SWITCH_GPIO >= 0
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO == CONFIG_PANICOR_SWITCH_GPIO
#error "CONFIG_PANICOR_SWITCH_GPIO is the BNO085 NRST GPIO"
#endif
#define BOARD_HAS_SWITCH        1
#define BOARD_SWITCH            ((gpio_num_t)CONFIG_PANICOR_SWITCH_GPIO)
#endif
