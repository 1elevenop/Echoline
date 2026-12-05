/*++

Module Name:

    CableCore.h

Abstract:

    Lock-step synchronisation logic of one virtual audio cable, in plain C so
    the exact same code runs in the driver (wrapped by CCable, which adds the
    spinlock and memory management) and in user-mode simulation tests.

    Model:
      * One cable clock: cable frame = frames elapsed since EpochQpc at SampleRate.
      * Render stream: cable frame f lives at render linear byte
        (f - RenderFrameOffset) * BlockAlign of its DMA buffer.
      * Capture stream: capture linear byte p receives cable frame
        CaptureFrameOffset + p / BlockAlign (offset includes SafetyFrames).
      * Every capture update first copies render audio up to "now" into the ring
        (CableCore_PushRender), then reads the ring. Render and capture
        therefore move in lock-step on the same clock.

    No function here blocks, allocates or calls the OS. Callers serialise all
    calls on one CABLE_CORE (the driver holds CCable::m_Lock).

--*/

#ifndef _ECHOLINE_CABLE_CORE_H_
#define _ECHOLINE_CABLE_CORE_H_

#include "CableRingCore.h"

#ifdef __cplusplus
extern "C" {
#endif

#define CABLE_CORE_OK        0
#define CABLE_CORE_EINVAL   (-1)
#define CABLE_CORE_EBUSY    (-2)
#define CABLE_CORE_ENOTREADY (-3)

#define CABLE_CORE_MAX_METER_CHANNELS 8

typedef struct _CABLE_CORE
{
    CABLE_RING          Ring;
    int                 Ready;              // ring memory attached

    unsigned int        SampleRate;
    unsigned int        BlockAlign;
    unsigned int        SafetyFrames;
    long long           EpochQpc;
    long long           QpcFrequency;

    const void*         RenderOwner;
    unsigned char*      RenderDma;
    unsigned int        RenderDmaSize;
    long long           RenderFrameOffset;
    long long           RenderPushedUpTo;   // first cable frame not yet copied into the ring

    const void*         CaptureOwner;
    long long           CaptureFrameOffset;

    unsigned long long  UnderrunFrames;      // capture read frames render had not provided yet
    unsigned long long  RenderSkippedFrames; // render frames dropped: cable not advanced in time
    unsigned long long  BusyRejects;         // 2nd render/capture stream refused (it plays/records nothing)

    // Level meter: peak |sample| per channel of the audio entering the cable since the last
    // CableCore_TakePeaks, on a 16-bit scale (0..32768). Set up by CableCore_SetMeter.
    unsigned int        MeterChannels;      // 0 = metering off
    unsigned int        MeterSampleBytes;   // 2 = 16-bit PCM, 4 = 32-bit container (24-bit PCM)
    unsigned int        Peak[CABLE_CORE_MAX_METER_CHANNELS];
} CABLE_CORE;

static __inline long long CableCore_FrameAt(const CABLE_CORE* C, long long Qpc)
{
    return CableClock_FramesAt(Qpc, C->EpochQpc, C->QpcFrequency, C->SampleRate);
}

//
// Attach ring memory (Tags: ChunkCount entries, Data: CableRing_DataBytes(...)).
//
static __inline int CableCore_Init(
    CABLE_CORE*         C,
    unsigned char*      Data,
    unsigned long long* Tags,
    unsigned int        ChunkFrames,
    unsigned int        ChunkCount,
    unsigned int        SampleRate,
    unsigned int        BlockAlign,
    unsigned int        SafetyFrames,
    long long           EpochQpc,
    long long           QpcFrequency)
{
    memset(C, 0, sizeof(*C));
    if (SampleRate == 0 || BlockAlign == 0 || QpcFrequency <= 0)
    {
        return CABLE_CORE_EINVAL;
    }
    if (CableRing_Init(&C->Ring, Data, Tags, BlockAlign, ChunkFrames, ChunkCount) != 0)
    {
        return CABLE_CORE_EINVAL;
    }
    C->SampleRate   = SampleRate;
    C->BlockAlign   = BlockAlign;
    C->SafetyFrames = SafetyFrames;
    C->EpochQpc     = EpochQpc;
    C->QpcFrequency = QpcFrequency;
    C->Ready        = 1;
    return CABLE_CORE_OK;
}

// Turns on the level meter for interleaved PCM with SampleBytes (2 or 4) per sample.
// Call after CableCore_Init; anything else (or BlockAlign mismatch) leaves it off.
static __inline void CableCore_SetMeter(CABLE_CORE* C, unsigned int Channels, unsigned int SampleBytes)
{
    C->MeterChannels = 0;
    if (Channels >= 1 && Channels <= CABLE_CORE_MAX_METER_CHANNELS && (SampleBytes == 2 || SampleBytes == 4) &&
        C->BlockAlign == Channels * SampleBytes)
    {
        C->MeterSampleBytes = SampleBytes;
        C->MeterChannels    = Channels;
    }
}

// Updates the peaks from Frames interleaved frames (whole frames, BlockAlign bytes each).
static __inline void CableCore_Meter(CABLE_CORE* C, const unsigned char* P, unsigned long long Frames)
{
    unsigned long long f;
    unsigned int ch, chs = C->MeterChannels;
    if (chs == 0)
    {
        return;
    }
    for (f = 0; f < Frames; f++)
    {
        for (ch = 0; ch < chs; ch++)
        {
            int v;
            unsigned int a;
            if (C->MeterSampleBytes == 2)
            {
                v = (short)(P[0] | (P[1] << 8));
            }
            else
            {
                v = (short)(P[2] | (P[3] << 8));          // top 16 bits of the 32-bit container
            }
            a = (unsigned int)(v < 0 ? -v : v);
            if (a > C->Peak[ch]) C->Peak[ch] = a;
            P += C->MeterSampleBytes;
        }
    }
}

// Copies the peaks to Out (CABLE_CORE_MAX_METER_CHANNELS entries) and resets them.
// Returns the number of metered channels (0 = metering off).
static __inline unsigned int CableCore_TakePeaks(CABLE_CORE* C, unsigned int* Out)
{
    unsigned int ch;
    for (ch = 0; ch < CABLE_CORE_MAX_METER_CHANNELS; ch++)
    {
        Out[ch] = C->Peak[ch];
        C->Peak[ch] = 0;
    }
    return C->MeterChannels;
}

static __inline void CableCore_Detach(CABLE_CORE* C)
{
    memset(C, 0, sizeof(*C));
}

static __inline int CableCore_RegisterRender(
    CABLE_CORE*     C,
    const void*     Owner,
    unsigned char*  Dma,
    unsigned int    DmaSize,
    unsigned long long LinearBytes,
    long long       Qpc)
{
    long long f0;

    if (Owner == 0 || Dma == 0 || C->BlockAlign == 0 ||
        DmaSize < C->BlockAlign || (DmaSize % C->BlockAlign) != 0)
    {
        return CABLE_CORE_EINVAL;
    }
    if (!C->Ready)
    {
        return CABLE_CORE_ENOTREADY;
    }
    if (C->RenderOwner != 0 && C->RenderOwner != Owner)
    {
        C->BusyRejects++;
        return CABLE_CORE_EBUSY;
    }

    f0 = CableCore_FrameAt(C, Qpc);
    C->RenderOwner       = Owner;
    C->RenderDma         = Dma;
    C->RenderDmaSize     = DmaSize;
    C->RenderFrameOffset = f0 - (long long)(LinearBytes / C->BlockAlign);
    C->RenderPushedUpTo  = f0;
    return CABLE_CORE_OK;
}

static __inline int CableCore_RegisterCapture(
    CABLE_CORE*        C,
    const void*        Owner,
    unsigned long long LinearBytes,
    long long          Qpc)
{
    if (Owner == 0 || C->BlockAlign == 0)
    {
        return CABLE_CORE_EINVAL;
    }
    if (!C->Ready)
    {
        return CABLE_CORE_ENOTREADY;
    }
    if (C->CaptureOwner != 0 && C->CaptureOwner != Owner)
    {
        C->BusyRejects++;
        return CABLE_CORE_EBUSY;
    }

    C->CaptureOwner       = Owner;
    C->CaptureFrameOffset = CableCore_FrameAt(C, Qpc)
                          - (long long)(LinearBytes / C->BlockAlign)
                          - (long long)C->SafetyFrames;
    return CABLE_CORE_OK;
}

static __inline void CableCore_Unregister(CABLE_CORE* C, const void* Owner)
{
    if (Owner == 0)
    {
        return;
    }
    if (C->RenderOwner == Owner)
    {
        C->RenderOwner   = 0;
        C->RenderDma     = 0;
        C->RenderDmaSize = 0;
    }
    if (C->CaptureOwner == Owner)
    {
        C->CaptureOwner = 0;
    }
}

//
// Copy render DMA audio for cable frames [RenderPushedUpTo, TargetFrame) into the ring.
//
static __inline void CableCore_PushRender(CABLE_CORE* C, long long TargetFrame)
{
    unsigned int ba;
    long long    dmaFrames, maxSpan, from;

    if (C->RenderOwner == 0 || !C->Ready || TargetFrame <= C->RenderPushedUpTo)
    {
        return;
    }

    ba        = C->BlockAlign;
    dmaFrames = (long long)(C->RenderDmaSize / ba);
    from      = C->RenderPushedUpTo;

    // Frames older than one whole render buffer have certainly been overwritten
    // by the audio engine. This only triggers if nothing advanced the cable for
    // longer than a buffer; normally the render stream advances it at every
    // notification, before the engine refills the packet that just played.
    maxSpan = dmaFrames > 0 ? dmaFrames : 1;
    if (TargetFrame - from > maxSpan)
    {
        C->RenderSkippedFrames += (unsigned long long)(TargetFrame - maxSpan - from);
        from = TargetFrame - maxSpan;
    }

    while (from < TargetFrame)
    {
        long long    renderFrame = from - C->RenderFrameOffset;
        unsigned int dmaOffset;
        long long    untilWrap, n;

        if (renderFrame < 0)
        {
            from = C->RenderFrameOffset;    // before this render stream started
            continue;
        }

        dmaOffset = (unsigned int)(((unsigned long long)renderFrame * ba) % C->RenderDmaSize);
        untilWrap = (long long)((C->RenderDmaSize - dmaOffset) / ba);
        n         = TargetFrame - from;
        if (n > untilWrap)
        {
            n = untilWrap;
        }

        CableRing_Write(&C->Ring, from, C->RenderDma + dmaOffset, (unsigned long long)n);
        CableCore_Meter(C, C->RenderDma + dmaOffset, (unsigned long long)n);
        from += n;
    }

    C->RenderPushedUpTo = TargetFrame;
}

static __inline void CableCore_OnRenderAdvance(CABLE_CORE* C, const void* Owner, long long Qpc)
{
    if (Owner != 0 && Owner == C->RenderOwner)
    {
        CableCore_PushRender(C, CableCore_FrameAt(C, Qpc));
    }
}

static __inline void CableCore_ZeroDma(unsigned char* Dma, unsigned int DmaSize, unsigned int Offset, unsigned int Bytes)
{
    while (Bytes > 0)
    {
        unsigned int run = DmaSize - Offset;
        if (run > Bytes) run = Bytes;
        memset(Dma + Offset, 0, run);
        Offset = (Offset + run) % DmaSize;
        Bytes -= run;
    }
}

//
// Fill Bytes of the capture DMA buffer starting at capture linear byte LinearBytes.
// Always fills the region: cable audio if Owner is the registered capture stream,
// otherwise silence.
//
static __inline void CableCore_OnCaptureAdvance(
    CABLE_CORE*        C,
    const void*        Owner,
    long long          Qpc,
    unsigned char*     Dma,
    unsigned int       DmaSize,
    unsigned long long LinearBytes,
    unsigned int       Bytes)
{
    unsigned int ba = C->BlockAlign;
    unsigned int dmaOffset, frames, tail;
    long long    frame;

    if (Dma == 0 || DmaSize == 0 || Bytes == 0)
    {
        return;
    }
    if (Bytes > DmaSize)
    {
        // More than a whole buffer elapsed: only the newest DmaSize bytes can
        // still be read by the audio engine, so fill exactly those.
        unsigned int skip = Bytes - DmaSize;
        LinearBytes += skip;
        Bytes       -= skip;
    }

    dmaOffset = (unsigned int)(LinearBytes % DmaSize);

    if (Owner == 0 || Owner != C->CaptureOwner || !C->Ready || ba == 0 || (DmaSize % ba) != 0)
    {
        CableCore_ZeroDma(Dma, DmaSize, dmaOffset, Bytes);
        return;
    }

    // Lock-step: the ring must hold render audio up to "now" before reading.
    CableCore_PushRender(C, CableCore_FrameAt(C, Qpc));

    frame  = C->CaptureFrameOffset + (long long)(LinearBytes / ba);
    frames = Bytes / ba;
    tail   = Bytes % ba;

    while (frames > 0)
    {
        unsigned int n = (DmaSize - dmaOffset) / ba;
        if (n > frames) n = frames;

        CableRing_Read(&C->Ring, frame, Dma + dmaOffset, n);

        if (C->RenderOwner != 0 && frame + (long long)n > C->RenderPushedUpTo)
        {
            long long firstMissing = frame > C->RenderPushedUpTo ? frame : C->RenderPushedUpTo;
            C->UnderrunFrames += (unsigned long long)(frame + (long long)n - firstMissing);
        }

        frame     += n;
        frames    -= n;
        dmaOffset  = (dmaOffset + n * ba) % DmaSize;
    }

    if (tail > 0)
    {
        CableCore_ZeroDma(Dma, DmaSize, dmaOffset, tail);   // never split a frame
    }
}

#ifdef __cplusplus
}
#endif

#endif // _ECHOLINE_CABLE_CORE_H_
