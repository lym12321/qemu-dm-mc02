/* Reusable STM32H7 SPI data path with board-independent target callbacks. */
#include "qemu/osdep.h"
#include "hw/arm/dm_mc02_spi.h"
#include "qemu/timer.h"

#define SPI_CR1              0x00
#define SPI_CR2              0x04
#define SPI_CFG1             0x08
#define SPI_CFG2             0x0c
#define SPI_IER              0x10
#define SPI_SR               0x14
#define SPI_IFCR             0x18
#define SPI_TXDR             0x20
#define SPI_RXDR             0x30
#define SPI_SR_RXP           (1u << 0)
#define SPI_SR_TXP           (1u << 1)
#define SPI_SR_DXP           (1u << 2)
#define SPI_SR_EOT           (1u << 3)
#define SPI_IER_MASK         0x7ffu
#define SPI_IFCR_EOTC        (1u << 3)
#define SPI_CR1_SPE          (1u << 0)
#define SPI_CR1_CSTART       (1u << 9)
#define SPI_CR2_TSIZE_MASK   0xffffu
#define SPI_CFG1_RXDMAEN     (1u << 14)
#define SPI_CFG1_TXDMAEN     (1u << 15)
#define DM_MC02_SPI_DMA_BATCH_MAX 32

static uint32_t dm_mc02_spi_status(const DmMc02Spi *s)
{
    return SPI_SR_TXP | (s->rx_valid ? SPI_SR_RXP | SPI_SR_DXP : 0) |
           (s->eot ? SPI_SR_EOT : 0);
}

static void dm_mc02_spi_update_irq(DmMc02Spi *s)
{
    qemu_set_irq(s->irq, (s->cr1 & SPI_CR1_SPE) &&
                 (s->ier & dm_mc02_spi_status(s)));
}

void dm_mc02_spi_set_irq(DmMc02Spi *spi, qemu_irq irq)
{
    spi->irq = irq;
    dm_mc02_spi_update_irq(spi);
}

static bool dm_mc02_spi_tx_enabled(const DmMc02Spi *s)
{
    return (s->cr1 & (SPI_CR1_SPE | SPI_CR1_CSTART)) ==
               (SPI_CR1_SPE | SPI_CR1_CSTART) &&
           (s->cfg1 & SPI_CFG1_TXDMAEN);
}

static DmMc02SpiTarget *dm_mc02_spi_selected_target(DmMc02Spi *s)
{
    uint32_t mask = s->selected_mask;

    if (!mask || (mask & (mask - 1))) {
        return NULL;
    }
    for (unsigned i = 0; i < DM_MC02_SPI_MAX_TARGETS; ++i) {
        if (mask == (UINT32_C(1) << i)) {
            return &s->targets[i];
        }
    }
    return NULL;
}

static bool dm_mc02_spi_dma_request(DmMc02Spi *s,
                                    const DmMc02SpiDmaChannel *channel)
{
    bool was_active;
    bool moved;
    const DmMc02DmaEndpoint *endpoint = NULL;
    uint64_t timestamp_ns = qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL);

    if (!channel || !channel->dma || !channel->dmamux) {
        return false;
    }
    if (s->dma_endpoint_enabled) {
        endpoint = channel == &s->dma_tx ? &s->tx_endpoint :
                   channel == &s->dma_rx ? &s->rx_endpoint : NULL;
        if (!endpoint) {
            return false;
        }
    }
    was_active = s->dma_request_active;
    s->dma_request_active = true;
    if (endpoint) {
        moved = dm_mc02_dma_request_endpoint(
            channel->dma, channel->dmamux, channel->request_id,
            channel->peripheral_addr, endpoint, timestamp_ns);
    } else {
        moved = dm_mc02_dma_request(channel->dma, channel->dmamux,
                                    channel->request_id,
                                    channel->peripheral_addr);
    }
    s->dma_request_active = was_active;
    return moved;
}

static bool dm_mc02_spi_dma_tx_pending(const DmMc02Spi *s)
{
    return s->dma_tx.dma &&
           dm_mc02_dma_has_pending_request(s->dma_tx.dma,
                                           s->dma_tx.dmamux,
                                           s->dma_tx.request_id,
                                           s->dma_tx.peripheral_addr);
}

static void dm_mc02_spi_schedule_tx(DmMc02Spi *s)
{
    uint64_t now;

    if (!dm_mc02_spi_tx_enabled(s) || !dm_mc02_spi_dma_tx_pending(s)) {
        s->dma_tx_next_ns = 0;
        if (s->dma_tx_timer) {
            timer_del(s->dma_tx_timer);
        }
        return;
    }
    now = qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL);
    s->dma_tx_next_ns = now < INT64_MAX ? now + 1 : INT64_MAX;
    if (s->dma_tx_timer) {
        timer_mod(s->dma_tx_timer, s->dma_tx_next_ns);
    }
}

static void dm_mc02_spi_dma_tx_tick(void *opaque)
{
    DmMc02Spi *s = opaque;
    unsigned batch;

    /* The callback owns the current deadline.  A new one is recorded only
     * if the DMA stream still has work after this bounded batch. */
    s->dma_tx_next_ns = 0;

    for (batch = 0; batch < MIN(DM_MC02_SPI_DMA_BATCH_MAX,
                                s->dma_batch_limit ? s->dma_batch_limit : 1);
         ++batch) {
        if (!dm_mc02_spi_tx_enabled(s) ||
            !dm_mc02_spi_dma_request(s, &s->dma_tx)) {
            return;
        }
        if (!dm_mc02_spi_dma_tx_pending(s)) {
            break;
        }
    }
    dm_mc02_spi_schedule_tx(s);
}

static void dm_mc02_spi_process_tx_byte(DmMc02Spi *s, uint8_t value,
                                         uint64_t timestamp_ns)
{
    DmMc02SpiTarget *target = dm_mc02_spi_selected_target(s);

    s->rx = target && target->transfer ?
            target->transfer(target->opaque, value, timestamp_ns) : 0;
    s->rx_valid = true;
    if (s->transfer_remaining) {
        s->transfer_remaining--;
    }
    if (!s->transfer_remaining &&
        (s->cr2 & SPI_CR2_TSIZE_MASK)) {
        s->eot = true;
        s->cr1 &= ~SPI_CR1_CSTART;
    }
    /* A completed SPI data frame is the peripheral-side RX event. */
    dm_mc02_spi_dma_rx_stream_enabled(s);
    dm_mc02_spi_update_irq(s);
}

static bool dm_mc02_spi_dma_endpoint_write(void *opaque, const uint8_t *data,
                                            unsigned size,
                                            uint64_t timestamp_ns)
{
    DmMc02Spi *s = opaque;

    if (!s || !data || size != 1) {
        return false;
    }
    dm_mc02_spi_process_tx_byte(s, data[0], timestamp_ns);
    return true;
}

static bool dm_mc02_spi_dma_endpoint_read(void *opaque, uint8_t *data,
                                           unsigned size,
                                           uint64_t timestamp_ns)
{
    DmMc02Spi *s = opaque;

    (void)timestamp_ns;
    if (!s || !data || size != 1) {
        return false;
    }
    data[0] = s->rx_valid ? s->rx : 0;
    s->rx_valid = false;
    dm_mc02_spi_update_irq(s);
    return true;
}

static DmMc02DmaEndpointResult dm_mc02_spi_dma_endpoint_read_prepare(
    void *opaque, uint8_t *data, unsigned size, uint64_t timestamp_ns)
{
    DmMc02Spi *s = opaque;

    (void)timestamp_ns;
    if (!s || !data || size != 1 || !s->rx_valid || s->rx_dma_reserved) {
        return DM_MC02_DMA_ENDPOINT_ERROR;
    }
    s->rx_dma_reserved = true;
    s->rx_dma_reserved_value = s->rx;
    data[0] = s->rx_dma_reserved_value;
    return DM_MC02_DMA_ENDPOINT_ACCEPTED;
}

static void dm_mc02_spi_dma_endpoint_read_commit(void *opaque)
{
    DmMc02Spi *s = opaque;

    if (!s || !s->rx_dma_reserved) {
        return;
    }
    /* SPI RXDR is a single pending result.  The callback is synchronous, so
     * no producer can replace it between prepare and commit. */
    if (s->rx_valid && s->rx == s->rx_dma_reserved_value) {
        s->rx_valid = false;
    }
    s->rx_dma_reserved = false;
    dm_mc02_spi_update_irq(s);
}

static void dm_mc02_spi_dma_endpoint_read_abort(void *opaque)
{
    DmMc02Spi *s = opaque;

    if (s) {
        /* prepare never consumes RXDR; abort only releases the reservation. */
        s->rx_dma_reserved = false;
    }
}

static uint64_t dm_mc02_spi_read(void *opaque, hwaddr offset, unsigned size)
{
    DmMc02Spi *s = opaque;

    switch (offset) {
    case SPI_CR1:
        return s->cr1;
    case SPI_CR2:
        return s->cr2;
    case SPI_CFG1:
        return s->cfg1;
    case SPI_CFG2:
        return s->cfg2;
    case SPI_IER:
        return s->ier;
    case SPI_SR:
        return dm_mc02_spi_status(s);
    case SPI_RXDR:
        if (s->rx_valid) {
            uint8_t value = s->rx;

            /* A synchronous DMA reservation owns the pending result until
             * the destination write commits.  Do not let a re-entrant CPU
             * read consume it. */
            if (!s->rx_dma_reserved) {
                s->rx_valid = false;
                dm_mc02_spi_update_irq(s);
            }
            return value;
        }
        return 0;
    default:
        (void)size;
        return 0;
    }
}

static void dm_mc02_spi_write(void *opaque, hwaddr offset, uint64_t value,
                               unsigned size)
{
    DmMc02Spi *s = opaque;

    switch (offset) {
    case SPI_CR1:
        if (!(value & SPI_CR1_SPE)) {
            value &= ~SPI_CR1_CSTART;
            s->eot = false;
            s->transfer_remaining = 0;
            s->rx_valid = false;
            s->rx_dma_reserved = false;
        } else if ((value & SPI_CR1_CSTART) && !(s->cr1 & SPI_CR1_CSTART)) {
            /* HAL arms both streams before starting the master clock. */
            s->eot = false;
            s->transfer_remaining = s->cr2 & SPI_CR2_TSIZE_MASK;
        }
        s->cr1 = value;
        dm_mc02_spi_schedule_tx(s);
        dm_mc02_spi_update_irq(s);
        break;
    case SPI_CR2:
        s->cr2 = value;
        break;
    case SPI_CFG1:
        s->cfg1 = value;
        dm_mc02_spi_schedule_tx(s);
        dm_mc02_spi_dma_rx_stream_enabled(s);
        break;
    case SPI_CFG2:
        s->cfg2 = value;
        break;
    case SPI_IER:
        /* RX DMA completion can enable EOTIE after the last clock edge. */
        s->ier = value & SPI_IER_MASK;
        dm_mc02_spi_update_irq(s);
        break;
    case SPI_TXDR:
        if ((s->cr1 & (SPI_CR1_SPE | SPI_CR1_CSTART)) !=
            (SPI_CR1_SPE | SPI_CR1_CSTART)) {
            break;
        }
        /* The wire device sees one byte per data frame, in little-endian
         * order for this byte-sized setup. */
        {
            unsigned count = s->transfer_remaining ?
                             MIN((uint32_t)size, s->transfer_remaining) : 1;

            for (unsigned i = 0; i < count; ++i) {
                dm_mc02_spi_process_tx_byte(
                    s, (value >> (i * 8)) & 0xff,
                    qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL));
            }
        }
        break;
    case SPI_IFCR:
        if (value & SPI_IFCR_EOTC) {
            s->eot = false;
            dm_mc02_spi_update_irq(s);
        }
        break;
    default:
        (void)size;
        break;
    }
}

static const MemoryRegionOps dm_mc02_spi_ops = {
    .read = dm_mc02_spi_read,
    .write = dm_mc02_spi_write,
    .endianness = DEVICE_LITTLE_ENDIAN,
    .valid.min_access_size = 1,
    .valid.max_access_size = 4,
};

void dm_mc02_spi_state_init(DmMc02Spi *spi)
{
    memset(spi, 0, sizeof(*spi));
    spi->dma_endpoint_enabled = true;
    spi->dma_batch_limit = DM_MC02_SPI_DMA_BATCH_MAX;
    spi->tx_endpoint.write = dm_mc02_spi_dma_endpoint_write;
    spi->tx_endpoint.opaque = spi;
    spi->rx_endpoint.read = dm_mc02_spi_dma_endpoint_read;
    spi->rx_endpoint.read_prepare =
        dm_mc02_spi_dma_endpoint_read_prepare;
    spi->rx_endpoint.read_commit = dm_mc02_spi_dma_endpoint_read_commit;
    spi->rx_endpoint.read_abort = dm_mc02_spi_dma_endpoint_read_abort;
    spi->rx_endpoint.opaque = spi;
}

void dm_mc02_spi_init(DmMc02Spi *spi, Object *owner, const char *name,
                      bool dma_timer)
{
    memory_region_init_io(&spi->iomem, owner, &dm_mc02_spi_ops, spi, name,
                          0x400);
    if (dma_timer) {
        spi->dma_tx_timer = timer_new_ns(QEMU_CLOCK_VIRTUAL,
                                         dm_mc02_spi_dma_tx_tick, spi);
    }
}

void dm_mc02_spi_cleanup(DmMc02Spi *spi)
{
    if (!spi) {
        return;
    }
    timer_free(spi->dma_tx_timer);
    spi->dma_tx_timer = NULL;
}

void dm_mc02_spi_reset(DmMc02Spi *spi)
{
    if (!spi) {
        return;
    }
    dm_mc02_spi_select_mask(spi, 0);
    spi->cr1 = 0;
    spi->cr2 = 0;
    spi->cfg1 = 0;
    spi->cfg2 = 0;
    spi->ier = 0;
    spi->transfer_remaining = 0;
    spi->selected_mask = 0;
    spi->rx = 0;
    spi->rx_valid = false;
    spi->rx_dma_reserved = false;
    spi->rx_dma_reserved_value = 0;
    spi->eot = false;
    dm_mc02_spi_update_irq(spi);
    spi->dma_tx_next_ns = 0;
    spi->dma_request_active = false;
    if (spi->dma_tx_timer) {
        timer_del(spi->dma_tx_timer);
    }
}

void dm_mc02_spi_sync_runtime(DmMc02Spi *spi)
{
    uint64_t now;

    if (!spi) {
        return;
    }

    /* Recursive request protection is an execution-local guard, not guest
     * state.  Never let a snapshot restore leave the peripheral wedged. */
    spi->dma_request_active = false;
    dm_mc02_spi_update_irq(spi);
    if (!spi->dma_tx_timer) {
        return;
    }

    timer_del(spi->dma_tx_timer);
    if (!spi->dma_tx_next_ns) {
        return;
    }

    now = qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL);
    if (spi->dma_tx_next_ns < now) {
        spi->dma_tx_next_ns = now;
    }
    timer_mod(spi->dma_tx_timer, spi->dma_tx_next_ns);
}

void dm_mc02_spi_set_dma_channels(DmMc02Spi *spi,
                                  const DmMc02SpiDmaChannel *tx,
                                  const DmMc02SpiDmaChannel *rx)
{
    if (!spi) {
        return;
    }
    spi->dma_tx = tx ? *tx : (DmMc02SpiDmaChannel) { 0 };
    spi->dma_rx = rx ? *rx : (DmMc02SpiDmaChannel) { 0 };
}

void dm_mc02_spi_set_target(DmMc02Spi *spi, unsigned index,
                            const DmMc02SpiTarget *target)
{
    if (!spi || index >= DM_MC02_SPI_MAX_TARGETS) {
        return;
    }
    spi->targets[index] = target ? *target : (DmMc02SpiTarget) { 0 };
}

void dm_mc02_spi_select_mask(DmMc02Spi *spi, uint32_t selected_mask)
{
    if (!spi || spi->selected_mask == selected_mask) {
        return;
    }
    spi->selected_mask = selected_mask;
    spi->rx_valid = false;
    spi->rx_dma_reserved = false;
    dm_mc02_spi_update_irq(spi);
    for (unsigned i = 0; i < DM_MC02_SPI_MAX_TARGETS; ++i) {
        DmMc02SpiTarget *target = &spi->targets[i];

        if (target->select) {
            target->select(target->opaque,
                           (selected_mask & (UINT32_C(1) << i)) != 0,
                           selected_mask);
        }
    }
}

void dm_mc02_spi_restore_selected_mask(DmMc02Spi *spi,
                                       uint32_t selected_mask)
{
    if (spi) {
        /* This is intentionally not expressed through
         * dm_mc02_spi_select_mask(): restoring a snapshot must not call a
         * BMI088 target's transaction-reset callback while its framer state
         * is still being loaded. */
        spi->selected_mask = selected_mask;
    }
}

void dm_mc02_spi_set_dma_endpoint(DmMc02Spi *spi, bool enabled)
{
    if (spi) {
        spi->dma_endpoint_enabled = enabled;
    }
}

void dm_mc02_spi_dma_rx_stream_enabled(DmMc02Spi *spi)
{
    if (spi && spi->rx_valid && (spi->cfg1 & SPI_CFG1_RXDMAEN)) {
        dm_mc02_spi_dma_request(spi, &spi->dma_rx);
    }
}

bool dm_mc02_spi_dma_stream_matches(const DmMc02Spi *spi,
                                     const DmMc02Dma *dma,
                                     uint32_t request_id, hwaddr addr,
                                     bool tx)
{
    const DmMc02SpiDmaChannel *channel;

    if (!spi) {
        return false;
    }
    channel = tx ? &spi->dma_tx : &spi->dma_rx;
    return dma && dma->dmamux && channel->dmamux == dma->dmamux &&
           channel->request_id == request_id &&
           channel->peripheral_addr == addr;
}

void dm_mc02_spi_dma_tx_stream_enabled(DmMc02Spi *spi)
{
    dm_mc02_spi_schedule_tx(spi);
}
