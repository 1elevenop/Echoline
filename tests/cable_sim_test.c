/*
 * Long-run simulation of one cable using the driver's own CableCore.h.
 *
 * Models, as closely as practical, what happens in Windows:
 *   - Each stream runs the sample's UpdatePosition math (ms-truncated with
 *     carry-forward) from a shared QPC, driven by its own 1 ms timer DPC that
 *     only updates/notifies once per 10 ms period (TimerNotifyRT), with jitter
 *     and occasional late DPCs, plus random GetPosition calls.
 *   - Render "audio engine": 2-packet DMA buffer; after each render
 *     notification (and a random processing delay) it refills up to
 *     (packet(pos) + 2) packets ahead. Every frame carries its own index.
 *   - Capture "audio engine": after each capture notification (and a random
 *     delay) it reads the completed packets out of the capture DMA buffer.
 *   - Render pause/resume and capture pause/resume mid-run.
 *
 * Pass = no lost, repeated or stale frames; silence only while render is paused;
 * driver latency exactly SafetyFrames; underrun/skip counters zero.
 *
 * Build (VS x64 tools prompt, in tests\):
 *   cl /nologo /W4 /WX /O2 /I..\driver\Source\Inc cable_sim_test.c
 */
#include <stdio.h>
#include <stdlib.h>
#include "CableCore.h"

#define QPC_FREQ        10000000LL      /* 10 MHz, 1 tick = 100 ns */
/* Format under test (command line: minutes rate frameBytes). frameBytes >= 4: each frame's first   */
/* 4 bytes carry its index. The ring is scaled like the driver's (ECHOLINE_CHUNK_COUNT_FOR_RATE).     */
static unsigned RATE = 48000u, FB = 4u;
#define MAX_RATE        192000u
#define MAX_FB          32u             /* 8 ch x 32-bit */
#define PERIOD_MS       10u
/* Engine packet (period) in frames. Default 10 ms; M7 runs small ones (e.g. 128 or 144).     */
static unsigned g_packetFrames = 0;   /* 0 = RATE * PERIOD_MS / 1000 */
#define PACKET_FRAMES   (g_packetFrames ? g_packetFrames : RATE * PERIOD_MS / 1000u)
/* Position math: 0 = the sample's (ms-truncated, notifications every whole ms interval);       */
/* 1 = M7 (100 ns resolution with carry; a notification when the position crosses a packet end). */
static int g_hnsMath = 0;
/* Timer DPC period in QPC ticks (100 ns). The sample uses 1 ms. */
static long long g_dpcPeriod = 10000;
#define PACKETS         2u
#define DMA_BYTES       (PACKET_FRAMES * PACKETS * FB)
#define MAX_DMA_BYTES   (MAX_RATE * PERIOD_MS / 1000u * PACKETS * MAX_FB * 2u)
#define CHUNK_FRAMES    64u
#define CHUNK_COUNT     (1024u * ((RATE + 47999u) / 48000u > 2u ? 4u : (RATE + 47999u) / 48000u))
#define MAX_CHUNK_COUNT 4096u
#define MS              10000LL         /* QPC ticks per ms */
#define SEC             QPC_FREQ

/* ---------------- deterministic PRNG ---------------- */
static unsigned long long g_rng = 0x9E3779B97F4A7C15ULL;
static unsigned long long rnd(void) { g_rng ^= g_rng << 13; g_rng ^= g_rng >> 7; g_rng ^= g_rng << 17; return g_rng; }
static long long rnd_range(long long lo, long long hi) { return lo + (long long)(rnd() % (unsigned long long)(hi - lo + 1)); }
static int chance(unsigned per_million) { return (rnd() % 1000000ULL) < per_million; }

/* ---------------- stream model (mirrors minwavertstream.cpp) ---------------- */
typedef struct
{
    int                capture;
    int                running;
    unsigned char      dma[MAX_DMA_BYTES];
    unsigned long long linear;              /* m_ullLinearPosition (bytes) */
    long long          dmaTsHns;            /* m_ullDmaTimeStamp */
    long long          carryHns;            /* m_hnsElapsedTimeCarryForward */
    unsigned long long frameCarry;          /* m_frameDisplacementCarryForward (ms math: rate*ms % 1000; hns math: rate*hns % 1e7) */
    long long          lastDpcHns;          /* m_ullLastDPCTimeStamp */
    long long          dpcCarryHns;         /* m_hnsDPCTimeCarryForward */
    long long          nextDpc;             /* qpc of next timer DPC */
    /* engine side */
    unsigned long long gridBaseFrames;      /* linear frames at the last RUN (notification grid origin) */
    unsigned long long notifyCount;         /* notifications since the last RUN */
    int                enginePending;
    long long          engineAt;
    unsigned long long engineTargetFrames;
} STREAM;

typedef struct
{
    /* scenario knobs */
    const char* name;
    long long   durationQpc;
    long long   dpcJitterMaxQpc;            /* added to each 1 ms DPC */
    unsigned    lateDpcPerMillion;          /* chance per DPC of a late DPC */
    long long   lateDpcMaxQpc;
    unsigned    getPosPerMillion;           /* chance per DPC of an extra GetPosition */
    long long   engineDelayMaxQpc;          /* engine processing delay after notify */
    unsigned    safetyFrames;
    int         strict;                     /* assert zero loss */
} SCENARIO;

static CABLE_CORE g_core;
static unsigned char g_ringData[MAX_FB * CHUNK_FRAMES * MAX_CHUNK_COUNT];
static unsigned long long g_ringTags[MAX_CHUNK_COUNT];
static STREAM g_render, g_capture;

/* render engine bookkeeping */
static unsigned long long g_renderWrittenFrames;  /* render linear frames written by "engine" */

/* capture verification */
static unsigned long long g_captureReadFrames;    /* capture linear frames consumed by "engine" */
static unsigned long long g_framesChecked, g_zeroFrames, g_zeroRuns, g_jumps, g_latencyBad;
static unsigned long long g_longestZeroRun, g_curZeroRun;
static unsigned int       g_prevValue;
static long long          g_latencyMin = 1LL << 60, g_latencyMax = -(1LL << 60);
static unsigned long long g_earlyNotify, g_earlyNotifyMaxFrames;

static long long hns_of(long long qpc) { return qpc; } /* QPC_FREQ == 10 MHz -> ticks are 100 ns */

static unsigned int rd32(const unsigned char* p) { return (unsigned)p[0] | ((unsigned)p[1] << 8) | ((unsigned)p[2] << 16) | ((unsigned)p[3] << 24); }
static void wr32(unsigned char* p, unsigned v) { p[0] = (unsigned char)v; p[1] = (unsigned char)(v >> 8); p[2] = (unsigned char)(v >> 16); p[3] = (unsigned char)(v >> 24); }

/* Render engine writes render linear frames up to target (value = frame index + 1). */
static void render_engine_fill(unsigned long long targetFrames)
{
    while (g_renderWrittenFrames < targetFrames)
    {
        unsigned long long f = g_renderWrittenFrames++;
        wr32(g_render.dma + (f * FB) % DMA_BYTES, (unsigned)(f + 1));
    }
}

/* Capture engine reads capture linear frames up to target and verifies them. */
static void capture_engine_read(unsigned long long targetFrames)
{
    while (g_captureReadFrames < targetFrames)
    {
        unsigned long long q = g_captureReadFrames++;
        unsigned v = rd32(g_capture.dma + (q * FB) % DMA_BYTES);
        g_framesChecked++;

        if (v == 0)
        {
            g_zeroFrames++;
            if (g_curZeroRun++ == 0) g_zeroRuns++;
            if (g_curZeroRun > g_longestZeroRun) g_longestZeroRun = g_curZeroRun;
            g_prevValue = 0;
            continue;
        }
        g_curZeroRun = 0;

        if (g_prevValue != 0 && v != g_prevValue + 1) g_jumps++;
        g_prevValue = v;

        /* driver latency in frames: cable frame where capture got it minus cable frame where render played it */
        {
            long long cf = g_core.CaptureFrameOffset + (long long)q + (long long)g_core.SafetyFrames;
            long long rf = g_core.RenderFrameOffset + (long long)(v - 1);
            long long lat = cf - rf;
            if (lat < g_latencyMin) g_latencyMin = lat;
            if (lat > g_latencyMax) g_latencyMax = lat;
            if (lat != (long long)g_core.SafetyFrames) g_latencyBad++;
        }
    }
}

/* minwavertstream.cpp UpdatePosition */
static void update_position(STREAM* s, long long qpc)
{
    long long hnsNow = hns_of(qpc);
    unsigned long long ms = (unsigned long long)((hnsNow - s->dmaTsHns + s->carryHns) / 10000);
    unsigned long long bytes;

    if (g_hnsMath)
    {
        /* M7: whole frames from the exact elapsed time, the sub-frame remainder carried. */
        unsigned long long u = (unsigned long long)RATE * (unsigned long long)(hnsNow - s->dmaTsHns) + s->frameCarry;
        bytes = u / 10000000ULL * FB;
        s->frameCarry = u % 10000000ULL;
        if (s->capture) CableCore_OnCaptureAdvance(&g_core, s, qpc, s->dma, DMA_BYTES, s->linear, (unsigned)bytes);
        else            CableCore_OnRenderAdvance(&g_core, s, qpc);
        s->linear += bytes;
        s->dmaTsHns = hnsNow;
        return;
    }

    s->carryHns = (hnsNow - s->dmaTsHns + s->carryHns) % 10000;
    /* M6: the driver advances in whole frames (rate * ms / 1000, remainder carried), so the */
    /* position stays frame-aligned at rates like 44.1 kHz where 1 ms is not whole frames.   */
    bytes = ((unsigned long long)RATE * ms + s->frameCarry) / 1000 * FB;
    s->frameCarry = ((unsigned long long)RATE * ms + s->frameCarry) % 1000;

    if (s->capture)
        CableCore_OnCaptureAdvance(&g_core, s, qpc, s->dma, DMA_BYTES, s->linear, (unsigned)bytes);
    else
        CableCore_OnRenderAdvance(&g_core, s, qpc);

    s->linear += bytes;
    s->dmaTsHns = hnsNow;
}

static void engine_run_pending(STREAM* s)
{
    if (!s->enginePending) return;
    s->enginePending = 0;
    if (s->capture) capture_engine_read(s->engineTargetFrames);
    else            render_engine_fill(s->engineTargetFrames);
}

/* Event-driven engine works per packet: notification n means packet n completed. */
static void engine_schedule(STREAM* s, long long qpc, const SCENARIO* sc)
{
    engine_run_pending(s);
    s->notifyCount++;
    s->enginePending = 1;
    s->engineAt = qpc + rnd_range(0, sc->engineDelayMaxQpc);
    if (s->capture)
        s->engineTargetFrames = s->gridBaseFrames + s->notifyCount * PACKET_FRAMES;              /* completed packets */
    else
        s->engineTargetFrames = s->gridBaseFrames + (s->notifyCount + PACKETS) * PACKET_FRAMES;  /* refill ahead */

    /* A notification before the position reached the packet end would make the
       capture engine read frames the driver has not produced yet. */
    if (s->linear / FB < s->gridBaseFrames + s->notifyCount * PACKET_FRAMES)
    {
        unsigned long long shortBy = s->gridBaseFrames + s->notifyCount * PACKET_FRAMES - s->linear / FB;
        g_earlyNotify++;
        if (shortBy > g_earlyNotifyMaxFrames) g_earlyNotifyMaxFrames = shortBy;
    }
}

static long long next_dpc_after(long long qpc, const SCENARIO* sc)
{
    long long t = qpc + g_dpcPeriod + rnd_range(0, sc->dpcJitterMaxQpc);
    if (chance(sc->lateDpcPerMillion)) t += rnd_range(0, sc->lateDpcMaxQpc);
    return t;
}

/* SetState(RUN) */
static void stream_run(STREAM* s, long long qpc, const SCENARIO* sc)
{
    /* SetState(RUN): like the sample, keep the DPC carry and packet numbering across pause */
    s->dmaTsHns = s->lastDpcHns = hns_of(qpc);
    if (s->capture)
    {
        if (CableCore_RegisterCapture(&g_core, s, s->linear, qpc) != CABLE_CORE_OK) { printf("register capture failed\n"); exit(2); }
    }
    else
    {
        /* engine primes the buffer before RUN */
        render_engine_fill((s->notifyCount + PACKETS) * PACKET_FRAMES);
        if (CableCore_RegisterRender(&g_core, s, s->dma, DMA_BYTES, s->linear, qpc) != CABLE_CORE_OK) { printf("register render failed\n"); exit(2); }
    }
    s->running = 1;
    s->nextDpc = next_dpc_after(qpc, sc);
}

/* SetState(PAUSE) from RUN */
static void stream_pause(STREAM* s, long long qpc)
{
    /* sample: Run -> Pause saves time since the last notification */
    s->dpcCarryHns = hns_of(qpc) - s->lastDpcHns + s->dpcCarryHns;
    engine_run_pending(s);
    update_position(s, qpc);            /* GetPositions() while still RUN */
    if (s->capture) capture_engine_read(s->linear / FB);
    CableCore_Unregister(&g_core, s);
    s->running = 0;
}

/* TimerNotifyRT */
static void stream_dpc(STREAM* s, long long qpc, const SCENARIO* sc)
{
    if (g_hnsMath)
    {
        /* M7: every tick updates the position; each packet end it crossed is one notification. */
        update_position(s, qpc);
        while (s->linear / FB >= s->gridBaseFrames + (s->notifyCount + 1) * PACKET_FRAMES)
            engine_schedule(s, qpc, sc);
        s->nextDpc = next_dpc_after(qpc, sc);
        return;
    }
    long long hnsNow = hns_of(qpc);
    long long elapsedMs = (hnsNow - s->lastDpcHns + s->dpcCarryHns) / 10000;

    if (elapsedMs >= (long long)PERIOD_MS)
    {
        s->dpcCarryHns = hnsNow - s->lastDpcHns + s->dpcCarryHns - (long long)PERIOD_MS * 10000;
        s->lastDpcHns = hnsNow;
        update_position(s, qpc);
        engine_schedule(s, qpc, sc);    /* notification event -> engine wakes */
    }
    else if (chance(sc->getPosPerMillion))
    {
        update_position(s, qpc);        /* engine/app polling GetPosition */
    }
    s->nextDpc = next_dpc_after(qpc, sc);
}

static int run(const SCENARIO* sc)
{
    long long t = 0;
    long long renderStart   = SEC / 10;
    long long captureStart  = SEC / 10 + SEC / 4 + 137 * MS / 10;  /* mid-playback, odd phase */
    long long renderPauseAt = sc->durationQpc / 3, renderResumeAt = renderPauseAt + 2 * SEC + SEC / 2;
    long long capPauseAt    = 2 * sc->durationQpc / 3, capResumeAt = capPauseAt + SEC;
    int renderStarted = 0, captureStarted = 0, rPaused = 0, rResumed = 0, cPaused = 0, cResumed = 0;
    unsigned long long expectedGap;
    int fail = 0;

    memset(&g_render, 0, sizeof(g_render));
    memset(&g_capture, 0, sizeof(g_capture));
    g_capture.capture = 1;
    g_renderWrittenFrames = g_captureReadFrames = 0;
    g_framesChecked = g_zeroFrames = g_zeroRuns = g_jumps = g_latencyBad = 0;
    g_longestZeroRun = g_curZeroRun = 0; g_prevValue = 0;
    g_earlyNotify = g_earlyNotifyMaxFrames = 0;
    g_latencyMin = 1LL << 60; g_latencyMax = -(1LL << 60);

    if (CableCore_Init(&g_core, g_ringData, g_ringTags, CHUNK_FRAMES, CHUNK_COUNT, RATE, FB, sc->safetyFrames, 0, QPC_FREQ) != CABLE_CORE_OK)
    { printf("init failed\n"); return 1; }

    while (t < sc->durationQpc)
    {
        /* next event time */
        long long next = sc->durationQpc;
        if (!renderStarted && renderStart < next) next = renderStart;
        if (!captureStarted && captureStart < next) next = captureStart;
        if (!rPaused && renderPauseAt < next) next = renderPauseAt;
        if (rPaused && !rResumed && renderResumeAt < next) next = renderResumeAt;
        if (!cPaused && capPauseAt < next) next = capPauseAt;
        if (cPaused && !cResumed && capResumeAt < next) next = capResumeAt;
        if (g_render.running && g_render.nextDpc < next) next = g_render.nextDpc;
        if (g_capture.running && g_capture.nextDpc < next) next = g_capture.nextDpc;
        if (g_render.enginePending && g_render.engineAt < next) next = g_render.engineAt;
        if (g_capture.enginePending && g_capture.engineAt < next) next = g_capture.engineAt;
        t = next;
        if (t >= sc->durationQpc) break;

        if (!renderStarted && t == renderStart)      { stream_run(&g_render, t, sc); renderStarted = 1; continue; }
        if (!captureStarted && t == captureStart)    { stream_run(&g_capture, t, sc); captureStarted = 1; continue; }
        if (!rPaused && t == renderPauseAt)          { stream_pause(&g_render, t); rPaused = 1; continue; }
        if (rPaused && !rResumed && t == renderResumeAt) { stream_run(&g_render, t, sc); rResumed = 1; continue; }
        if (!cPaused && t == capPauseAt)             { stream_pause(&g_capture, t); cPaused = 1; continue; }
        if (cPaused && !cResumed && t == capResumeAt){ stream_run(&g_capture, t, sc); cResumed = 1; continue; }
        if (g_render.enginePending && t == g_render.engineAt)   { engine_run_pending(&g_render); continue; }
        if (g_capture.enginePending && t == g_capture.engineAt) { engine_run_pending(&g_capture); continue; }
        if (g_render.running && t == g_render.nextDpc)   { stream_dpc(&g_render, t, sc); continue; }
        if (g_capture.running && t == g_capture.nextDpc) { stream_dpc(&g_capture, t, sc); continue; }
    }

    expectedGap = (unsigned long long)((renderResumeAt - renderPauseAt) * RATE / QPC_FREQ);

    printf("[%s] %.0f s simulated, %llu frames checked\n", sc->name, (double)sc->durationQpc / QPC_FREQ, g_framesChecked);
    printf("    jumps(lost/repeated/stale)=%llu  zeroRuns=%llu longestZeroRun=%llu (render pause ~%llu)\n",
           g_jumps, g_zeroRuns, g_longestZeroRun, expectedGap);
    printf("    notifications before packet end=%llu (max short by %llu frames)\n", g_earlyNotify, g_earlyNotifyMaxFrames);
    printf("    latency frames min=%lld max=%lld (expected %u) bad=%llu  underrun=%llu skipped=%llu\n",
           g_latencyMin, g_latencyMax, sc->safetyFrames, g_latencyBad, g_core.UnderrunFrames, g_core.RenderSkippedFrames);

    if (sc->strict)
    {
        /* one value jump is expected: capture pause (render kept playing meanwhile) */
        if (g_jumps != 1)                       { printf("    FAIL: expected exactly 1 jump (capture resume)\n"); fail = 1; }
        if (g_zeroRuns != 1)                    { printf("    FAIL: silence outside the render pause\n"); fail = 1; }
        if (g_longestZeroRun + 2 * PACKET_FRAMES < expectedGap || g_longestZeroRun > expectedGap + 2 * PACKET_FRAMES)
                                                { printf("    FAIL: silence length does not match render pause\n"); fail = 1; }
        if (g_latencyBad != 0)                  { printf("    FAIL: latency not constant\n"); fail = 1; }
        if (g_core.UnderrunFrames != 0)         { printf("    FAIL: underrun\n"); fail = 1; }
        if (g_core.RenderSkippedFrames != 0)    { printf("    FAIL: render frames skipped\n"); fail = 1; }
        if (g_framesChecked < (unsigned long long)((sc->durationQpc / QPC_FREQ) - 3) * RATE)
                                                { printf("    FAIL: capture delivered too few frames\n"); fail = 1; }
        printf("    %s\n", fail ? "FAILED" : "PASS");
    }
    else
    {
        printf("    (informational, not asserted)\n");
    }
    return fail;
}

int main(int argc, char** argv)
{
    int fail = 0;
    long long minutes = (argc > 1) ? atoll(argv[1]) : 60;
    int safeOverride = -1;
    if (argc > 2) RATE = (unsigned)atoi(argv[2]);
    if (argc > 3) FB = (unsigned)atoi(argv[3]);
    /* M7: [hnsMath 0|1] [packetFrames] [dpcPeriodUs] [safetyFrames] */
    if (argc > 4) g_hnsMath = atoi(argv[4]);
    if (argc > 5) g_packetFrames = (unsigned)atoi(argv[5]);
    if (argc > 6) g_dpcPeriod = atoll(argv[6]) * 10;
    if (argc > 7) safeOverride = atoi(argv[7]);
    if (RATE < 8000 || RATE > MAX_RATE || FB < 4 || FB > MAX_FB) { printf("usage: cable_sim_test [minutes] [rate <= %u] [frameBytes 4..%u]\n", MAX_RATE, MAX_FB); return 2; }
    if (g_packetFrames > MAX_RATE * PERIOD_MS / 1000u) { printf("packet too large\n"); return 2; }
    printf("rate %u Hz, %u bytes/frame, ring %u chunks of %u frames; %s math, packet %u frames (%.2f ms), DPC every %lld us\n",
           RATE, FB, CHUNK_COUNT, CHUNK_FRAMES, g_hnsMath ? "100 ns" : "ms", PACKET_FRAMES, PACKET_FRAMES * 1000.0 / RATE, g_dpcPeriod / 10);

    /* Driver default safety margin: 1 ms (rounded up) + 1 frame (ECHOLINE_MIN_SAFETY_FRAMES(rate)). */
    /* ms mode: the sample's math needs 1 ms + 1 frame. 100 ns mode (the driver since M7): 2 frames. */
    const unsigned SAFE = safeOverride >= 0 ? (unsigned)safeOverride : (g_hnsMath ? 2u : (RATE + 999) / 1000 + 1);
    /* Strict scenarios keep (late DPC + engine delay) below one period: a healthy engine. */
    SCENARIO normal = { "normal jitter",  minutes * 60 * SEC,     5 * MS / 10, 200,  3 * MS, 50000,  2 * MS, SAFE, 1 };
    SCENARIO heavy  = { "heavy jitter",   minutes * 60 * SEC / 2, 2 * MS,      2000, 5 * MS, 200000, 3 * MS, SAFE, 1 };
    SCENARIO bigsaf = { "safety 5 ms",    10 * 60 * SEC,          1 * MS,      500,  5 * MS, 100000, 3 * MS, RATE / 200, 1 };
    /* Informational: why the margin exists, and what an overloaded engine looks like. */
    SCENARIO zero   = { "safety 0 (unsafe)", 10 * 60 * SEC,       5 * MS / 10, 200,  3 * MS, 50000,  2 * MS, 0,    0 };
    SCENARIO starve = { "engine starved (DPC stalls 30 ms)", 10 * 60 * SEC, 1 * MS, 300, 30 * MS, 50000, 3 * MS, SAFE, 0 };

    /* The strict scenarios assume a healthy engine: late DPC + engine delay well below one period
       (5 ms of 10). With smaller packets (M7) the same proportion is kept: timing jitter scales
       with the period. An engine slower than its own period glitches on any driver (see the
       "engine starved" scenario). */
    {
        double scale = PACKET_FRAMES * 1000.0 / RATE / 10.0;
        if (scale < 1.0)
        {
            SCENARIO* strict[] = { &normal, &heavy, &bigsaf };
            int k;
            for (k = 0; k < 3; k++)
            {
                strict[k]->dpcJitterMaxQpc   = (long long)(strict[k]->dpcJitterMaxQpc * scale);
                strict[k]->lateDpcMaxQpc     = (long long)(strict[k]->lateDpcMaxQpc * scale);
                strict[k]->engineDelayMaxQpc = (long long)(strict[k]->engineDelayMaxQpc * scale);
            }
            printf("timing jitter scaled to the %.2f ms period (x%.2f)\n", PACKET_FRAMES * 1000.0 / RATE, scale);
        }
    }

    fail |= run(&normal);
    fail |= run(&heavy);
    fail |= run(&bigsaf);
    run(&zero);
    run(&starve);

    printf(fail ? "SIMULATION FAILED\n" : "ALL STRICT SCENARIOS PASSED\n");
    return fail;
}
