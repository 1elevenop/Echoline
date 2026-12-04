/* User-mode unit tests for driver/Source/Inc/CableRingCore.h.
   Build (VS x64 tools prompt): cl /nologo /W4 /WX /I..\driver\Source\Inc ring_test.c */
#include <stdio.h>
#include <stdlib.h>
#include "CableRingCore.h"

#define FB 4u
#define CF 64u
#define CC 1024u
#define RING_FRAMES ((long long)CF * CC)

static int g_fail = 0;
#define CHECK(c) do { if (!(c)) { printf("FAIL %s:%d: %s\n", __FILE__, __LINE__, #c); g_fail++; } } while (0)

static unsigned char sample_byte(long long frame, unsigned b) { return (unsigned char)((frame * 7 + b * 13 + 1) & 0xFF); }

static void fill(unsigned char* p, long long frame, unsigned long long frames)
{
    unsigned long long i; unsigned b;
    for (i = 0; i < frames; i++) for (b = 0; b < FB; b++) p[i * FB + b] = sample_byte(frame + (long long)i, b);
}

static int matches(const unsigned char* p, long long frame, unsigned long long frames)
{
    unsigned long long i; unsigned b;
    for (i = 0; i < frames; i++) for (b = 0; b < FB; b++) if (p[i * FB + b] != sample_byte(frame + (long long)i, b)) return 0;
    return 1;
}

static int is_zero(const unsigned char* p, size_t n) { size_t i; for (i = 0; i < n; i++) if (p[i]) return 0; return 1; }

int main(void)
{
    static unsigned char data[FB * CF * CC];
    static unsigned long long tags[CC];
    static unsigned char buf[FB * 200000];
    CABLE_RING r;
    long long f;

    CHECK(CableRing_Init(&r, data, tags, FB, CF, CC) == 0);
    CHECK(CableRing_Init(&r, data, tags, FB, 48, CC) != 0); /* non power of two rejected */
    CHECK(CableRing_Init(&r, data, tags, FB, CF, CC) == 0);

    /* 1. empty ring reads silence */
    memset(buf, 0xAA, FB * 500);
    CHECK(CableRing_Read(&r, 1000, buf, 500) == 0);
    CHECK(is_zero(buf, FB * 500));

    /* 2. streaming writes with odd sizes, read back identical (lock-step) */
    f = 12345;
    {
        long long rd = f; unsigned sizes[] = { 1, 63, 64, 65, 480, 7, 1000, 2 }; int i;
        for (i = 0; i < 400; i++) {
            unsigned n = sizes[i % 8];
            fill(buf, f, n); CableRing_Write(&r, f, buf, n); f += n;
            /* capture reads exactly up to what render pushed */
            {
                unsigned long long m = (unsigned long long)(f - rd);
                memset(buf, 0, FB * m);
                CHECK(CableRing_Read(&r, rd, buf, m) == m);
                CHECK(matches(buf, rd, m));
                rd = f;
            }
        }
    }

    /* 3. frames ahead of the writer read as silence, partial chunk tail is silent
          (the return value counts frames from tagged chunks, so it may include the
          zeroed tail of the writer's current chunk; content is what matters) */
    memset(buf, 0xAA, FB * 100);
    (void)CableRing_Read(&r, f, buf, 100);
    CHECK(is_zero(buf, FB * 100));

    /* 4. data older than one ring lap is never returned (no stale replay) */
    {
        long long old = f - 10;
        long long jump = f + RING_FRAMES * 3 + 5;
        fill(buf, jump, 128); CableRing_Write(&r, jump, buf, 128);
        memset(buf, 0xAA, FB * 10);
        CHECK(CableRing_Read(&r, old, buf, 10) == 10); /* still valid: different slots */
        CHECK(matches(buf, old, 10));
        /* same slot as 'jump', older lap */
        memset(buf, 0xAA, FB * 64);
        CHECK(CableRing_Read(&r, jump - RING_FRAMES, buf, 64) == 0);
        CHECK(is_zero(buf, FB * 64));
        f = jump + 128;
    }

    /* 5. negative frames: writes skipped, reads silent */
    fill(buf, -32, 64); CableRing_Write(&r, -32, buf, 64);
    memset(buf, 0xAA, FB * 64);
    CHECK(CableRing_Read(&r, -32, buf, 64) == 32);
    CHECK(is_zero(buf, FB * 32));
    CHECK(matches(buf + FB * 32, 0, 32));

    /* 6. render stops: silence afterwards, no Reset needed */
    CableRing_Clear(&r);
    fill(buf, 5000, 300); CableRing_Write(&r, 5000, buf, 300);
    memset(buf, 0xAA, FB * 600);
    CHECK(CableRing_Read(&r, 5000, buf, 600) >= 300);
    CHECK(matches(buf, 5000, 300));
    CHECK(is_zero(buf + FB * 300, FB * 300));

    /* 7. clock: exact, monotonic, no overflow over 30 days at 10 MHz */
    {
        long long freq = 10000000, epoch = 123456789;
        CHECK(CableClock_FramesAt(epoch, epoch, freq, 48000) == 0);
        CHECK(CableClock_FramesAt(epoch + freq, epoch, freq, 48000) == 48000);
        CHECK(CableClock_FramesAt(epoch + freq / 2, epoch, freq, 48000) == 24000);
        CHECK(CableClock_FramesAt(epoch + freq * 86400LL * 30, epoch, freq, 48000) == 48000LL * 86400 * 30);
        CHECK(CableClock_FramesAt(epoch + freq * 86400LL * 30 + 2083, epoch, freq, 48000) == 48000LL * 86400 * 30 + 9);
        {
            long long prev = -1, t; int mono = 1;
            for (t = 0; t < freq; t += 977) { long long v = CableClock_FramesAt(epoch + t, epoch, freq, 48000); if (v < prev) mono = 0; prev = v; }
            CHECK(mono);
        }
    }

    printf(g_fail ? "%d FAILED\n" : "all ring tests passed\n", g_fail);
    return g_fail ? 1 : 0;
}
