/*
 * Pin assignment, identical for the devkit wiring (docs/sensor-wiring.md) and the PCB
 * (hardware/panicor.kicad_sch). ESP32-S3-WROOM-1-N8: no PSRAM, all IOs free.
 *
 * Avoided: strapping pins IO0, IO3, IO45, IO46; USB IO19/IO20; UART0 IO43/IO44 (test pads).
 * The BNO085 and ATECC608B use module pins on the edge facing them (bottom row and the
 * lower side pins), see hardware/README.md. IO47/IO48 are 3.3 V on the N8 module.
 */
#pragma once

#include "driver/gpio.h"

/* BNO085 on SPI2 (FSPI) IO_MUX pins: no GPIO matrix delay. SPI mode 3, max 3 MHz. */
#define BOARD_BNO_SPI_HOST      SPI2_HOST
#define BOARD_BNO_SCK           GPIO_NUM_12   /* FSPICLK  -> BNO pin 19 H_SCL/SCK      */
#define BOARD_BNO_MOSI          GPIO_NUM_11   /* FSPID    -> BNO pin 17 SA0/H_MOSI     */
#define BOARD_BNO_MISO          GPIO_NUM_13   /* FSPIQ    <- BNO pin 20 H_SDA/H_MISO   */
#define BOARD_BNO_CS            GPIO_NUM_10   /* FSPICS0  -> BNO pin 18 H_CSN          */
#define BOARD_BNO_INT           GPIO_NUM_14   /* <- BNO pin 14 H_INTN (active low)     */
#define BOARD_BNO_RST           GPIO_NUM_21   /* -> BNO pin 11 NRST (active low)       */
#define BOARD_BNO_WAKE          GPIO_NUM_47   /* -> BNO pin 6 PS0/WAKE (high at reset) */
#define BOARD_BNO_BOOTN         GPIO_NUM_48   /* -> BNO pin 4 BOOTN (10k pull-up)      */
#define BOARD_BNO_SPI_HZ        (3 * 1000 * 1000)

/* ATECC608B on I2C0. Pins also set in sdkconfig (CONFIG_ATCA_I2C_SDA_PIN / _SCL_PIN). */
#define BOARD_SE_SDA            GPIO_NUM_17
#define BOARD_SE_SCL            GPIO_NUM_18

#define BOARD_LED               GPIO_NUM_38   /* active high, 1 kOhm */
#define BOARD_TAMPER            GPIO_NUM_39   /* optional switch to GND, internal pull-up */
