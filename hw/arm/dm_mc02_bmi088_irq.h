/* DRDY pin projection shared by the chip and standalone VMState loader. */
#ifndef HW_ARM_DM_MC02_BMI088_IRQ_H
#define HW_ARM_DM_MC02_BMI088_IRQ_H

#include "hw/arm/dm_mc02_bmi088.h"

/* Two local output bits per die, in pin order. */
static inline unsigned bmi088_drdy_mask(const DmMc02Bmi088 *bmi)
{
    const uint8_t *r = bmi->regs;

    if (bmi->accel) {
        return ((r[0x53] & 8) && (r[0x58] & 0x04) ? 1 : 0) |
               ((r[0x54] & 8) && (r[0x58] & 0x40) ? 2 : 0);
    }
    if (!(r[0x15] & 0x80)) {
        return 0;
    }
    return (r[0x18] & 1) | ((r[0x18] & 0x80) >> 6);
}

static inline void bmi088_sync_irq(DmMc02Bmi088 *bmi, bool force)
{
    const uint8_t *r = bmi->regs;
    unsigned active = 0;
    unsigned levels;
    unsigned changed;

    if (!bmi->irq) {
        return;
    }
    if ((bmi->accel ? r[0x1d] & r[0x03] : r[0x0a]) & 0x80) {
        active = bmi088_drdy_mask(bmi);
    }
    /* Invert active-low outputs. Open drains assume an external pull-up.
     * Disabled accel drivers have no high-Z representation on a bool line. */
    if (bmi->accel) {
        levels = active ^ (((r[0x53] & 0x0a) == 8 ? 1 : 0) |
                           ((r[0x54] & 0x0a) == 8 ? 2 : 0));
    } else {
        levels = active ^ ((r[0x16] & 1 ? 0 : 1) | (r[0x16] & 4 ? 0 : 2));
    }
    changed = force ? 3 : levels ^ bmi->irq_levels;
    bmi->irq_levels = levels;
    for (unsigned i = 0; i < 2; i++) {
        if (changed & (1u << i)) {
            bmi->irq(bmi->irq_opaque, (bmi->accel ? 1 : 3) + i,
                     (levels & (1u << i)) != 0);
        }
    }
}

#endif
