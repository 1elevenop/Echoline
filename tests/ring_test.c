/* User-mode unit tests for driver/Source/Inc/CableRingCore.h.
   Build (VS x64 tools prompt): cl /nologo /W4 /WX /I..\driver\Source\Inc ring_test.c */
#include <stdio.h>
#include <stdlib.h>
#include "CableRingCore.h"
#include "CableFormat.h"
#include "CableCore.h"

/* Every frame size and ring size a cable can have (CableFormat.h) is tested. */
static unsigned FB = 4u, CC = 1024u;
#define CF 64u
#define MAX_FB 32u
#define MAX_CC 4096u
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

static void ring_tests(void)
{
    static unsigned char data[MAX_FB * CF * MAX_CC];
    static unsigned long long tags[MAX_CC];
    static unsigned char buf[MAX_FB * 200000];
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
}

int main(void)
{
    static const unsigned frameSizes[] = { 2, 4, 8, 12, 16, 24, 32 };   /* 16-bit and 24-in-32, 1..8 ch */
    static const unsigned chunkCounts[] = { 1024, 2048, 4096 };
    unsigned a, b;
    for (a = 0; a < sizeof(frameSizes) / sizeof(frameSizes[0]); a++)
        for (b = 0; b < sizeof(chunkCounts) / sizeof(chunkCounts[0]); b++)
        {
            int before = g_fail;
            FB = frameSizes[a]; CC = chunkCounts[b];
            ring_tests();
            if (g_fail != before) printf("  ^ with %u bytes/frame, %u chunks\n", FB, CC);
        }

    /* 8. formats (CableFormat.h) */
    {
        ECHOLINE_FORMAT fm;
        CHECK(EcholineFormat_Make(48000, 16, 2, &fm) == 0 && fm.BlockAlign == 4 && fm.ContainerBits == 16 && fm.ChannelMask == 3);
        CHECK(EcholineFormat_Make(192000, 24, 8, &fm) == 0 && fm.BlockAlign == 32 && fm.ValidBits == 24 && fm.ChannelMask == 0x63F);
        CHECK(EcholineFormat_Make(44100, 16, 1, &fm) == 0 && fm.BlockAlign == 2 && fm.AvgBytesPerSec == 88200);
        CHECK(EcholineFormat_Make(22050, 16, 2, &fm) != 0 && fm.SampleRate == 48000 && fm.BlockAlign == 4);  /* falls back as a whole */
        CHECK(EcholineFormat_Make(48000, 32, 2, &fm) == 0 && fm.IsFloat && fm.BlockAlign == 8 && fm.ValidBits == 32);   /* float (M6) */
        CHECK(EcholineFormat_Make(48000, 16, 3, &fm) != 0);
        CHECK(EcholineFormat_MinSafetyFrames(48000) == 2 && EcholineFormat_MinSafetyFrames(44100) == 2);   /* M7 */
        CHECK(EcholineFormat_MinSafetyFrames(192000) == 2 && EcholineFormat_MaxSafetyFrames(48000) == 24000);
        CHECK(EcholineFormat_ChunkCount(44100) == 1024 && EcholineFormat_ChunkCount(96000) == 2048 && EcholineFormat_ChunkCount(192000) == 4096);
        /* the ring holds at least 1.3 s, more than the 500 ms maximum margin, at every rate */
        CHECK((long long)EcholineFormat_ChunkCount(192000) * ECHOLINE_CHUNK_FRAMES >= 192000LL * 13 / 10);
    }

    /* 9. level meter (CableCore_Meter): peak per channel, 16-bit and 24-in-32, reset on take */
    {
        static CABLE_CORE c;
        unsigned int pk[CABLE_CORE_MAX_METER_CHANNELS];
        short s16[6] = { 100, -200, -32768, 50, 7, -7 };            /* 3 frames of stereo */
        int s32[4] = { 1000 << 16, -(2000 << 16), 0x7FFF0000, 0 };   /* 2 frames of stereo, 24-in-32 */
        memset(&c, 0, sizeof(c));
        c.BlockAlign = 4; CableCore_SetMeter(&c, 2, 2);
        CableCore_Meter(&c, (const unsigned char*)s16, 3);
        CHECK(CableCore_TakePeaks(&c, pk) == 2 && pk[0] == 32768 && pk[1] == 200);
        CHECK(CableCore_TakePeaks(&c, pk) == 2 && pk[0] == 0 && pk[1] == 0);
        c.BlockAlign = 8; CableCore_SetMeter(&c, 2, 4);
        CableCore_Meter(&c, (const unsigned char*)s32, 2);
        CHECK(CableCore_TakePeaks(&c, pk) == 2 && pk[0] == 32767 && pk[1] == 2000);
        CableCore_SetMeter(&c, 3, 4);                                 /* BlockAlign mismatch: off */
        CHECK(c.MeterChannels == 0);
    }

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
        CHECK(CableClock_FramesAt(epoch + freq, epoch, freq, 44100) == 44100);
        CHECK(CableClock_FramesAt(epoch + freq * 86400LL * 30, epoch, freq, 192000) == 192000LL * 86400 * 30);
    }

    printf(g_fail ? "%d FAILED\n" : "all ring tests passed\n", g_fail);
    return g_fail ? 1 : 0;
}
