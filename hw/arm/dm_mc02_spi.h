/* Reusable STM32H7 SPI data path with board-independent targets. */
#ifndef HW_ARM_DM_MC02_SPI_H
#define HW_ARM_DM_MC02_SPI_H

#include "exec/memory.h"
#include "hw/arm/dm_mc02_dma.h"
#include "hw/arm/dm_mc02_spi_target.h"
#include "hw/arm/dm_digital.h"
#include "hw/irq.h"
#include "migration/vmstate.h"
#include "qemu/timer.h"

#define DM_MC02_SPI_MAX_TARGETS 4

typedef struct DmMc02SpiDmaChannel {
    DmMc02Dma *dma;
    const DmMc02Dmamux *dmamux;
    unsigned stream;
    uint32_t request_id;
    hwaddr peripheral_addr;
} DmMc02SpiDmaChannel;

typedef struct DmMc02Spi {
    MemoryRegion iomem;
    DmMc02SpiTarget targets[DM_MC02_SPI_MAX_TARGETS];
    uint32_t selected_mask;
    uint32_t cr1;
    uint32_t cr2;
    uint32_t cfg1;
    uint32_t cfg2;
    uint32_t ier;
    qemu_irq irq;
    uint32_t transfer_remaining;
    uint8_t rx;
    bool rx_valid;
    /* Synchronous direct-P2M DMA reservation.  RXDR remains observable
     * until the destination memory write commits. */
    bool rx_dma_reserved;
    uint8_t rx_dma_reserved_value;
    bool eot;
    /* Absolute virtual deadline for the deferred TX-DMA continuation.
     * Zero means that no SPI-owned TX continuation is armed. */
    uint64_t dma_tx_next_ns;
    DmMc02SpiDmaChannel dma_tx;
    DmMc02SpiDmaChannel dma_rx;
    QEMUTimer *dma_tx_timer;
    bool dma_request_active;
    bool dma_endpoint_enabled;
    unsigned dma_batch_limit;
    DmMc02DmaEndpoint tx_endpoint;
    DmMc02DmaEndpoint rx_endpoint;
    /* Optional clocked master transmitter. The legacy SSI target path keeps
     * its synchronous contract when wire_timer is absent. */
    QEMUTimer *wire_timer;
    uint64_t kernel_hz;
    uint64_t wire_origin_ns;
    uint64_t wire_next_ns;
    uint64_t wire_available_ns;
    /* Instance capabilities, configured before timing and retained on reset. */
    unsigned tx_fifo_bytes;
    unsigned max_frame_bits;
    uint32_t tx_fifo[16];
    unsigned tx_head;
    unsigned tx_count;
    uint32_t shift_value;
    /* Next MOSI transition (or frame end), relative to a half-cycle origin. */
    unsigned shift_bit;
    unsigned shift_origin_half;
    bool shifting;
    bool mosi_level;
    bool tx_complete;
    uint32_t timed_rx;
    DmDigitalOutput *mosi;
    void *mosi_opaque;
} DmMc02Spi;

/* Set after state_init and before enable_timing. Defaults preserve SPI1/2/3:
 * 16-byte FIFO and 4..32-bit frames; SPI4/5/6 use 8 bytes and 4..16 bits. */
void dm_mc02_spi_set_capabilities(DmMc02Spi *spi, unsigned fifo_bytes,
                                   unsigned max_frame_bits);
/* The GPIO mux may attach/detach its MOSI consumer independently of timing. */
void dm_mc02_spi_enable_timing(DmMc02Spi *spi);
void dm_mc02_spi_set_clock_hz(DmMc02Spi *spi, uint64_t hz);
void dm_mc02_spi_set_mosi(DmMc02Spi *spi, DmDigitalOutput *output, void *opaque);
/* Deliver pending MOSI bits through timestamp_ns before its pad changes. */
void dm_mc02_spi_sync_mosi(DmMc02Spi *spi, uint64_t timestamp_ns);

void dm_mc02_spi_state_init(DmMc02Spi *spi);
void dm_mc02_spi_init(DmMc02Spi *spi, Object *owner, const char *name,
                      bool dma_timer);
void dm_mc02_spi_cleanup(DmMc02Spi *spi);
void dm_mc02_spi_reset(DmMc02Spi *spi);
void dm_mc02_spi_set_irq(DmMc02Spi *spi, qemu_irq irq);

void dm_mc02_spi_set_dma_channels(DmMc02Spi *spi,
                                  const DmMc02SpiDmaChannel *tx,
                                  const DmMc02SpiDmaChannel *rx);
void dm_mc02_spi_set_target(DmMc02Spi *spi, unsigned index,
                            const DmMc02SpiTarget *target);
void dm_mc02_spi_select_mask(DmMc02Spi *spi, uint32_t selected_mask);
void dm_mc02_spi_set_dma_endpoint(DmMc02Spi *spi, bool enabled);

/* Retry a pending RXDR result after the board observes the configured RX DMA
 * stream becoming enabled.  This is a one-beat data-path hook; the DMA stream
 * still owns arbitration, addresses and status. */
bool dm_mc02_spi_dma_stream_matches(const DmMc02Spi *spi,
                                     const DmMc02Dma *dma,
                                     uint32_t request_id, hwaddr addr,
                                     bool tx);
void dm_mc02_spi_dma_rx_stream_enabled(DmMc02Spi *spi);
void dm_mc02_spi_dma_tx_stream_enabled(DmMc02Spi *spi);

/* Restore a GPIO-derived selection snapshot without invoking target select
 * callbacks.  Board composition must use this only after all target state
 * and framer state has been restored. */
void dm_mc02_spi_restore_selected_mask(DmMc02Spi *spi,
                                       uint32_t selected_mask);

/* Rebuild the IRQ level and optional TX-DMA timer after restore.  Target,
 * DMA and GPIO-selection wiring remain caller-owned runtime state. */
void dm_mc02_spi_sync_runtime(DmMc02Spi *spi);

/* Component-only state contract; machine-level migration is not registered. */
bool dm_mc02_spi_state_valid(const DmMc02Spi *state);
const VMStateDescription *dm_mc02_spi_vmstate(void);

/* Raw component description for an enclosing composition.  It has the same
 * data fields as dm_mc02_spi_vmstate(), but deliberately has no post-load;
 * the enclosing composition must check dm_mc02_spi_state_valid() before
 * activating runtime continuations. */
const VMStateDescription *dm_mc02_spi_vmstate_raw(void);
extern const VMStateDescription vmstate_dm_mc02_spi_raw;

#endif
