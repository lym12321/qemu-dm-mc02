/* Runtime-sync stub for the isolated UART VMState contract test. */
#include "qemu/osdep.h"
#include "hw/arm/dm_mc02_uart.h"

#ifdef _WIN32
int qemu_ftruncate64(int fd, int64_t length)
{
    int error = _chsize_s(fd, length);

    if (error) {
        errno = error;
        return -1;
    }
    return 0;
}
#endif

unsigned dm_mc02_uart_sync_calls;

void dm_mc02_uart_sync_runtime(DmMc02Uart *state)
{
    (void)state;
    dm_mc02_uart_sync_calls++;
}
