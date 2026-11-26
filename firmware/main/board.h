/*
 * Pin assignment. One header for the PCB (hardware/gen/design.py), the devkit wiring
 * (docs/sensor-wiring.md) and the firmware.
 *
 * ESP32-H2 (production, PCB with ESP32-H2-MINI-1, devkit with ESP32-H2FH4S):
 *   Avoided: strapping GPIO8, GPIO9, GPIO25; JTAG GPIO2/GPIO3; USB-Serial-JTAG GPIO26 (D-) /
 *   GPIO27 (D+); UART0 GPIO23 (RX) / GPIO24 (TX), console and test pads; GPIO15-GPIO21
 *   (in-package flash). GPIO13/GPIO14 (XTAL_32K) are free: no 32 kHz crystal is fitted.
 *   The BNO085 signals are assigned so that the module pin order (MINI-1 pins 16-24) matches
 *   the BNO085 pad order: routable on two layers without crossings. SPI therefore goes
 *   through the GPIO matrix (only MOSI/MISO are IO_MUX pins), which is fine at 3 MHz.
 *
 * ESP32-C6 (fallback, devkit only): see the second block. VERIFY against the board.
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

#else /* ESP32-H2 */

#define BOARD_BNO_SCK           GPIO_NUM_12   /* MINI-1 pin 16 -> BNO pin 19 H_SCL/SCK         */
#define BOARD_BNO_MOSI          GPIO_NUM_5    /* MINI-1 pin 19 -> BNO pin 17 SA0/H_MOSI        */
#define BOARD_BNO_MISO          GPIO_NUM_0    /* MINI-1 pin 9  <- BNO pin 20 H_SDA/H_MISO      */
#define BOARD_BNO_CS            GPIO_NUM_4    /* MINI-1 pin 18 -> BNO pin 18 H_CSN             */
#define BOARD_BNO_INT           GPIO_NUM_10   /* MINI-1 pin 20 <- BNO pin 14 H_INTN (active low) */
#define BOARD_BNO_RST           GPIO_NUM_11   /* MINI-1 pin 21 -> BNO pin 11 NRST (active low) */
#define BOARD_BNO_WAKE          GPIO_NUM_22   /* MINI-1 pin 24 -> BNO pin 6 PS0/WAKE (high at reset) */
#define BOARD_BNO_BOOTN         GPIO_NUM_NC   /* BNO pin 4 BOOTN only pulled up (no BNO firmware update) */
#define BOARD_LED               GPIO_NUM_1    /* MINI-1 pin 10, active high, 1 kOhm */
/* Tamper mesh (hardware/gen/gen_pcb.py add_mesh): one meander line on In2.Cu under the module
 * and the BNO085, surrounded by a GND fill. Drive a random pattern on OUT and read it back on
 * IN: a cut line (open) or contact with GND (short) changes the read-back. */
#define BOARD_HAS_MESH          1
#define BOARD_MESH_OUT          GPIO_NUM_13   /* MINI-1 pin 12 */
#define BOARD_MESH_IN           GPIO_NUM_14   /* MINI-1 pin 13 */

#endif
