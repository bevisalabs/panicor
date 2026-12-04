#include "usj.h"

#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>

#include "esp_heap_caps.h"

#include "esp_attr.h"
#include "esp_check.h"
#include "esp_intr_alloc.h"
#include "esp_private/periph_ctrl.h"
#include "freertos/task.h"
#include "hal/usb_serial_jtag_ll.h"
#include "soc/interrupts.h"

static const char *TAG = "usj";

#define EP_SIZE 64 /* USB full-speed bulk endpoint */

/* Single-producer single-consumer byte ring in DRAM. ESP-IDF's stream buffers are not usable
 * from an IRAM handler: xStreamBufferSendFromISR calls xStreamBufferSpacesAvailable, which
 * lies in flash (seen as a crash under ESP-TEE). Indices only grow; the fill is head - tail. */
typedef struct {
    uint8_t *buf;
    size_t size;
    atomic_size_t head; /* written by the producer */
    atomic_size_t tail; /* written by the consumer */
} ring_t;

static DRAM_ATTR ring_t s_rx, s_tx;
static DRAM_ATTR TaskHandle_t s_reader, s_writer; /* waiting tasks, set before they wait */
static intr_handle_t s_intr;

static inline size_t IRAM_ATTR ring_fill(ring_t *r)
{
    return atomic_load(&r->head) - atomic_load(&r->tail);
}

static size_t IRAM_ATTR ring_put(ring_t *r, const uint8_t *p, size_t n)
{
    size_t head = atomic_load(&r->head), room = r->size - (head - atomic_load(&r->tail));
    n = n < room ? n : room;
    for (size_t i = 0; i < n; i++) {
        r->buf[(head + i) % r->size] = p[i];
    }
    atomic_store(&r->head, head + n);
    return n;
}

static size_t IRAM_ATTR ring_get(ring_t *r, uint8_t *p, size_t n)
{
    size_t tail = atomic_load(&r->tail), fill = atomic_load(&r->head) - tail;
    n = n < fill ? n : fill;
    for (size_t i = 0; i < n; i++) {
        p[i] = r->buf[(tail + i) % r->size];
    }
    atomic_store(&r->tail, tail + n);
    return n;
}

static void IRAM_ATTR wake(TaskHandle_t t, BaseType_t *woken)
{
    if (t != NULL) {
        vTaskNotifyGiveFromISR(t, woken);
    }
}

static void IRAM_ATTR isr(void *arg)
{
    (void)arg;
    BaseType_t woken = pdFALSE;
    uint32_t st = usb_serial_jtag_ll_get_intsts_mask();
    uint8_t buf[EP_SIZE];

    if (st & USB_SERIAL_JTAG_INTR_SERIAL_IN_EMPTY) {
        usb_serial_jtag_ll_clr_intsts_mask(USB_SERIAL_JTAG_INTR_SERIAL_IN_EMPTY);
        if (usb_serial_jtag_ll_txfifo_writable()) {
            /* Peek, send what the FIFO takes, consume only that. */
            size_t tail = atomic_load(&s_tx.tail), n = ring_fill(&s_tx);
            n = n < EP_SIZE ? n : EP_SIZE;
            if (n > 0) {
                for (size_t i = 0; i < n; i++) {
                    buf[i] = s_tx.buf[(tail + i) % s_tx.size];
                }
                uint32_t sent = usb_serial_jtag_ll_write_txfifo(buf, (uint32_t)n);
                usb_serial_jtag_ll_txfifo_flush();
                atomic_store(&s_tx.tail, tail + sent);
                wake(s_writer, &woken);
            } else {
                /* A full last packet needs a zero-length packet to end the transfer. */
                usb_serial_jtag_ll_txfifo_flush();
                usb_serial_jtag_ll_disable_intr_mask(USB_SERIAL_JTAG_INTR_SERIAL_IN_EMPTY);
                if (ring_fill(&s_tx) > 0) { /* queued meanwhile */
                    usb_serial_jtag_ll_ena_intr_mask(USB_SERIAL_JTAG_INTR_SERIAL_IN_EMPTY);
                }
            }
        }
    }

    if (st & USB_SERIAL_JTAG_INTR_SERIAL_OUT_RECV_PKT) {
        usb_serial_jtag_ll_clr_intsts_mask(USB_SERIAL_JTAG_INTR_SERIAL_OUT_RECV_PKT);
        bool got = false;
        while (usb_serial_jtag_ll_rxfifo_data_available()) {
            if (s_rx.size - ring_fill(&s_rx) < EP_SIZE) {
                /* Leave the rest in the FIFO: the hardware NAKs the host until usj_read()
                 * has made room and re-armed the interrupt. */
                usb_serial_jtag_ll_disable_intr_mask(USB_SERIAL_JTAG_INTR_SERIAL_OUT_RECV_PKT);
                break;
            }
            uint32_t n = usb_serial_jtag_ll_read_rxfifo(buf, EP_SIZE);
            if (n == 0) {
                break;
            }
            ring_put(&s_rx, buf, n);
            got = true;
        }
        if (got) {
            wake(s_reader, &woken);
        }
    }
    if (woken) {
        portYIELD_FROM_ISR();
    }
}

static esp_err_t ring_init(ring_t *r, size_t size)
{
    r->buf = heap_caps_malloc(size, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT); /* DRAM */
    r->size = size;
    atomic_store(&r->head, 0);
    atomic_store(&r->tail, 0);
    return r->buf ? ESP_OK : ESP_ERR_NO_MEM;
}

esp_err_t usj_init(size_t rx_size, size_t tx_size)
{
    ESP_RETURN_ON_FALSE(rx_size >= 4 * EP_SIZE && tx_size >= 2 * EP_SIZE, ESP_ERR_INVALID_ARG, TAG, "sizes");
    ESP_RETURN_ON_ERROR(ring_init(&s_rx, rx_size), TAG, "rx buffer");
    ESP_RETURN_ON_ERROR(ring_init(&s_tx, tx_size), TAG, "tx buffer");
    PERIPH_RCC_ATOMIC() {
        usb_serial_jtag_ll_enable_bus_clock(true);
    }
#if USB_SERIAL_JTAG_LL_EXT_PHY_SUPPORTED
    usb_serial_jtag_ll_phy_enable_external(false);
    usb_serial_jtag_ll_phy_enable_pad(true);
#else
    usb_serial_jtag_ll_phy_set_defaults();
#endif
    /* As ESP-IDF's driver: the status bits stay (data already in the FIFO is read at once);
     * transmit interrupts only while there is something to send. */
    usb_serial_jtag_ll_ena_intr_mask(USB_SERIAL_JTAG_INTR_SERIAL_OUT_RECV_PKT);
    return esp_intr_alloc(ETS_USB_SERIAL_JTAG_INTR_SOURCE, ESP_INTR_FLAG_IRAM, isr, NULL, &s_intr);
}

size_t usj_read(void *buf, size_t len, TickType_t wait)
{
    s_reader = xTaskGetCurrentTaskHandle();
    TickType_t start = xTaskGetTickCount();
    size_t n;
    while ((n = ring_get(&s_rx, buf, len)) == 0) {
        TickType_t gone = xTaskGetTickCount() - start;
        if (gone >= wait) {
            break;
        }
        ulTaskNotifyTake(pdTRUE, wait - gone);
    }
    /* Room again: let the handler take what the hardware held back. */
    usb_serial_jtag_ll_ena_intr_mask(USB_SERIAL_JTAG_INTR_SERIAL_OUT_RECV_PKT);
    return n;
}

size_t usj_write(const void *buf, size_t len, TickType_t wait)
{
    s_writer = xTaskGetCurrentTaskHandle();
    const uint8_t *p = buf;
    TickType_t start = xTaskGetTickCount();
    size_t done = 0;
    for (;;) {
        done += ring_put(&s_tx, p + done, len - done);
        if (done > 0) {
            usb_serial_jtag_ll_ena_intr_mask(USB_SERIAL_JTAG_INTR_SERIAL_IN_EMPTY);
        }
        TickType_t gone = xTaskGetTickCount() - start;
        if (done == len || gone >= wait) {
            return done;
        }
        ulTaskNotifyTake(pdTRUE, wait - gone);
    }
}
