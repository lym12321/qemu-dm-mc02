/* Unit tests link without the Windows block driver that provides ftruncate. */
#ifndef DM_VMSTATE_FILE_H
#define DM_VMSTATE_FILE_H

static inline void dm_test_truncate(int fd, int64_t length)
{
#ifdef _WIN32
    g_assert_cmpint(_chsize_s(fd, length), ==, 0);
#else
    g_assert_cmpint(ftruncate(fd, length), ==, 0);
#endif
}

#endif
