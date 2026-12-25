/* Component-only VMState contract for the board-independent SPI data path. */
#include "qemu/osdep.h"
#include "hw/arm/dm_mc02_spi.h"
#include "migration/vmstate.h"

/* Preserve the v1 field layout embedded in the BMI088 link. */
static int dm_mc02_spi_pre_load(void *opaque)
{
    DmMc02Spi *state = opaque;

    state->ier = 0;
    return 0;
}

static bool dm_mc02_spi_ier_needed(void *opaque)
{
    const DmMc02Spi *state = opaque;

    return state->ier != 0;
}

static const VMStateDescription vmstate_dm_mc02_spi_ier = {
    .name = "dm-mc02-spi-raw/ier",
    .version_id = 1,
    .minimum_version_id = 1,
    .needed = dm_mc02_spi_ier_needed,
    .fields = (VMStateField[]) {
        VMSTATE_UINT32(ier, DmMc02Spi),
        VMSTATE_END_OF_LIST()
    },
};

static const VMStateDescription *dm_mc02_spi_subsections[] = {
    &vmstate_dm_mc02_spi_ier,
    NULL
};

bool dm_mc02_spi_state_valid(const DmMc02Spi *state)
{
    return state->transfer_remaining <= UINT16_MAX &&
           state->dma_tx_next_ns <= INT64_MAX;
}

static int dm_mc02_spi_post_load(void *opaque, int version_id)
{
    DmMc02Spi *state = opaque;

    if (version_id != 1 || !dm_mc02_spi_state_valid(state)) {
        return -EINVAL;
    }

    /* Targets, DMA channels, GPIO selection, timer objects and endpoint
     * callbacks are destination-owned runtime wiring.  Rebuild only the
     * IRQ level and scheduler after all serialized fields have passed checks. */
    dm_mc02_spi_sync_runtime(state);
    return 0;
}

static const VMStateField vmstate_dm_mc02_spi_fields[] = {
    VMSTATE_UINT32(cr1, DmMc02Spi),
    VMSTATE_UINT32(cr2, DmMc02Spi),
    VMSTATE_UINT32(cfg1, DmMc02Spi),
    VMSTATE_UINT32(cfg2, DmMc02Spi),
    VMSTATE_UINT32(transfer_remaining, DmMc02Spi),
    VMSTATE_UINT8(rx, DmMc02Spi),
    VMSTATE_BOOL(rx_valid, DmMc02Spi),
    VMSTATE_BOOL(eot, DmMc02Spi),
    VMSTATE_UINT64(dma_tx_next_ns, DmMc02Spi),
    VMSTATE_END_OF_LIST()
};

const VMStateDescription vmstate_dm_mc02_spi_raw = {
    .name = "dm-mc02-spi-raw",
    .version_id = 1,
    .minimum_version_id = 1,
    .pre_load = dm_mc02_spi_pre_load,
    .subsections = dm_mc02_spi_subsections,
    .fields = vmstate_dm_mc02_spi_fields,
};

static const VMStateDescription vmstate_dm_mc02_spi = {
    .name = "dm-mc02-spi",
    .version_id = 1,
    .minimum_version_id = 1,
    .pre_load = dm_mc02_spi_pre_load,
    .subsections = dm_mc02_spi_subsections,
    .post_load = dm_mc02_spi_post_load,
    .fields = vmstate_dm_mc02_spi_fields,
};

const VMStateDescription *dm_mc02_spi_vmstate(void)
{
    return &vmstate_dm_mc02_spi;
}

const VMStateDescription *dm_mc02_spi_vmstate_raw(void)
{
    return &vmstate_dm_mc02_spi_raw;
}
