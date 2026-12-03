/*
 * Pin assignment. One header for the PCB (hardware/gen/design.py), the devkit wiring
 * (docs/sensor-wiring.md) and the firmware.
 *
 * ESP32-H2 (PCB with ESP32-H2-MINI-1, devkit with ESP32-H2FH4S): the last block.
 *   Avoided: strapping GPIO8, GPIO9, GPIO25; JTAG GPIO2/GPIO3; USB-Serial-JTAG GPIO26 (D-) /
 *   GPIO27 (D+); UART0 TX GPIO24 (console output); GPIO15-GPIO21 (in-package flash).
 *   GPIO13/GPIO14 (XTAL_32K, no 32 kHz crystal fitted) carry the tamper mesh.
 *   The BNO085 sits on the PCB bottom under the module (hardware/README.md): each signal uses
 *   the module pin closest to its BNO pad, so the bus is a few mm with one via. SPI goes
 *   through the GPIO matrix (only MOSI/MISO are IO_MUX pins), which is fine at 3 MHz.
 *   The BNO085 has no reset line of its own (NRST on the ESP32 reset, PLAN.md C12).
 *
 * ESP32-C6 (fallback, devkit only): see the first block. VERIFY against the board.
 * ESP32-C5 (devkit, PLAN.md C40): the second block.
 *
 * The linux interop build (firmware/test/linux-device) uses the H2 map; only the LED is
 * touched there.
 */
#pragma once

#include "driver/gpio.h"
#include "sdkconfig.h"

#define BOARD_BNO_SPI_HOST      SPI2_HOST
#define BOARD_BNO_SPI_HZ        (3 * 1000 * 1000)   /* SPI mode 3, max 3 MHz */

#if CONFIG_IDF_TARGET_ESP32C6

#define BOARD_BNO_SCK           GPIO_NUM_6    /* SPI2 IO_MUX CLK  -> BNO pin 19 H_SCL/SCK      */
#define BOARD_BNO_MOSI          GPIO_NUM_7    /* SPI2 IO_MUX MOSI -> BNO pin 17 SA0/H_MOSI     */
#define BOARD_BNO_MISO          GPIO_NUM_2    /* SPI2 IO_MUX MISO <- BNO pin 20 H_SDA/H_MISO   */
#define BOARD_BNO_CS            GPIO_NUM_18   /* GPIO matrix (IO_MUX CS is UART0 TX) -> pin 18 */
#define BOARD_BNO_INT           GPIO_NUM_19   /* <- BNO pin 14 H_INTN (active low)             */
#define BOARD_BNO_RST           GPIO_NUM_20   /* -> BNO pin 11 NRST (active low)               */
#define BOARD_BNO_WAKE          GPIO_NUM_21   /* -> BNO pin 6 PS0/WAKE (high at reset)         */
#define BOARD_BNO_BOOTN         GPIO_NUM_22   /* -> BNO pin 4 BOOTN (10k pull-up)              */
#define BOARD_LED               GPIO_NUM_23   /* active high */

#elif CONFIG_IDF_TARGET_ESP32C5

/* ESP32-C5 devkit (ESP32-C5HF4 board: 3V3, IO1-IO10, RX = IO12, TX = IO11, IO15) with the
 * BNO085 breakout (docs/sensor-wiring.md, PLAN.md C40). Avoided: strapping IO2 (also the
 * crystal selection), IO3, IO7, IO27, IO28; USB-Serial-JTAG IO13 (D-) / IO14 (D+); UART0 TX
 * IO11 (console output); IO0/IO1 would take a 32 kHz crystal on a PCB (IO1 is MOSI here). The
 * mesh is on LP GPIOs (IO4/IO5) so that an LP-core check stays possible (battery variant). */
#define BOARD_BNO_SCK           GPIO_NUM_6    /* SPI2 IO_MUX CLK -> BNO pin 19 H_SCL/SCK       */
#define BOARD_BNO_MOSI          GPIO_NUM_1    /* -> BNO pin 17 SA0/H_MOSI                      */
#define BOARD_BNO_MISO          GPIO_NUM_8    /* <- BNO pin 20 H_SDA/H_MISO                    */
#define BOARD_BNO_CS            GPIO_NUM_10   /* SPI2 IO_MUX CS -> BNO pin 18 H_CSN            */
#define BOARD_BNO_INT           GPIO_NUM_9    /* <- BNO pin 14 H_INTN (active low)             */
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO >= 0
#define BOARD_BNO_RST           ((gpio_num_t)CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) /* IO15 */
#else
#define BOARD_BNO_RST           GPIO_NUM_NC
#endif
/* IO12 is UART0 RX: the console takes no input on this board (IO11 TX still logs). */
#define BOARD_BNO_WAKE          GPIO_NUM_12   /* -> BNO pin 6 PS0/WAKE (high at reset)         */
#define BOARD_BNO_BOOTN         GPIO_NUM_NC   /* breakout pulls BOOTN up                       */
/* No status LED: no free pin on this board (BOARD_LED undefined). */
#define BOARD_HAS_MESH          1             /* devkit: a wire from IO4 to IO5                */
#define BOARD_MESH_OUT          GPIO_NUM_4
#define BOARD_MESH_IN           GPIO_NUM_5
#if defined(CONFIG_PANICOR_SWITCH_GPIO) && CONFIG_PANICOR_SWITCH_GPIO >= 0
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO == CONFIG_PANICOR_SWITCH_GPIO
#error "CONFIG_PANICOR_SWITCH_GPIO is the BNO085 NRST GPIO"
#endif
#define BOARD_HAS_SWITCH        1
#define BOARD_SWITCH            ((gpio_num_t)CONFIG_PANICOR_SWITCH_GPIO)
#endif

#else /* ESP32-H2 */

#define BOARD_BNO_SCK           GPIO_NUM_12   /* MINI-1 pin 16 -> BNO pin 19 H_SCL/SCK         */
#define BOARD_BNO_MOSI          GPIO_NUM_5    /* MINI-1 pin 19 -> BNO pin 17 SA0/H_MOSI        */
#define BOARD_BNO_MISO          GPIO_NUM_0    /* MINI-1 pin 9  <- BNO pin 20 H_SDA/H_MISO      */
#define BOARD_BNO_CS            GPIO_NUM_4    /* MINI-1 pin 18 -> BNO pin 18 H_CSN             */
#define BOARD_BNO_INT           GPIO_NUM_10   /* MINI-1 pin 20 <- BNO pin 14 H_INTN (active low) */
/* PCB: BNO pin 11 NRST is on the ESP32's EN net (reset RC): no GPIO, software reset only.
 * Devkit: optionally a GPIO (CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO, sdkconfig.defaults.devkit). */
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO >= 0
#define BOARD_BNO_RST           ((gpio_num_t)CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO)
#else
#define BOARD_BNO_RST           GPIO_NUM_NC
#endif
/* IO23 is UART0 RX: the console takes no input on this board (IO24 TX still logs). */
#define BOARD_BNO_WAKE          GPIO_NUM_23   /* MINI-1 pin 30 -> BNO pin 6 PS0/WAKE (R8 pull-up) */
#define BOARD_BNO_BOOTN         GPIO_NUM_NC   /* BNO pin 4 BOOTN only pulled up (no BNO firmware update) */
#define BOARD_LED               GPIO_NUM_1    /* MINI-1 pin 10, active high, 1 kOhm */
/* Tamper mesh (hardware/gen/gen_pcb.py add_mesh): one meander line on In2.Cu under the module
 * and the BNO085, surrounded by a GND fill. Drive a random pattern on OUT and read it back on
 * IN: a cut line (open) or contact with GND (short) changes the read-back. */
#define BOARD_HAS_MESH          1
#define BOARD_MESH_OUT          GPIO_NUM_13   /* MINI-1 pin 12 */
#define BOARD_MESH_IN           GPIO_NUM_14   /* MINI-1 pin 13 */
/* Switch loop (PLAN.md C34 #5): normally-closed switches in series to GND, internal pull-up;
 * high = a switch open or the wire cut. PCB: IO11 (MINI-1 pin 21) -> R12 -> J2; devkits pick
 * their own GPIO (CONFIG_PANICOR_SWITCH_GPIO). */
#if defined(CONFIG_PANICOR_SWITCH_GPIO) && CONFIG_PANICOR_SWITCH_GPIO >= 0
#if defined(CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO) && CONFIG_PANICOR_DEVKIT_BNO_RST_GPIO == CONFIG_PANICOR_SWITCH_GPIO
#error "CONFIG_PANICOR_SWITCH_GPIO is the BNO085 NRST GPIO"
#endif
#define BOARD_HAS_SWITCH        1
#define BOARD_SWITCH            ((gpio_num_t)CONFIG_PANICOR_SWITCH_GPIO)
#endif

#endif
