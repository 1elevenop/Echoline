/*++

Module Name:

    CableRingCore.h

Abstract:

    Time-indexed, chunk-tagged ring buffer used by a virtual audio cable.

    Frames are addressed by their absolute cable frame number (a 64-bit count
    derived from the cable's single QPC clock), not by a FIFO read/write cursor.
    The ring is split into fixed-size chunks. Each chunk slot remembers which
    absolute chunk last wrote it ("tag"). A read of a chunk whose tag does not
    match returns zeros, so:
      - nothing played            -> silence
      - data older than the ring  -> silence (never stale audio)
      - no Reset() is ever needed

    This header is plain C with no kernel calls so it can be compiled in user
    mode for unit tests. Callers provide all memory and all locking.

--*/

#ifndef _ECHOLINE_CABLE_RING_CORE_H_
#define _ECHOLINE_CABLE_RING_CORE_H_

#include <string.h>     // memcpy, memset (available to kernel and user mode)

#ifdef __cplusplus
extern "C" {
#endif

typedef struct _CABLE_RING
{
    unsigned char*      Data;           // ChunkCount * ChunkFrames * FrameBytes bytes
    unsigned long long* Tags;           // ChunkCount entries, tag = absoluteChunk + 1, 0 = empty
    unsigned int        FrameBytes;     // bytes per frame (nBlockAlign)
    unsigned int        ChunkFrames;    // frames per chunk, power of two
    unsigned int        ChunkCount;     // chunks in ring, power of two
} CABLE_RING;

static __inline int CableRing_IsPow2(unsigned int v)
{
    return v != 0 && (v & (v - 1)) == 0;
}

static __inline size_t CableRing_DataBytes(unsigned int FrameBytes, unsigned int ChunkFrames, unsigned int ChunkCount)
{
    return (size_t)FrameBytes * ChunkFrames * ChunkCount;
}

static __inline size_t CableRing_TagBytes(unsigned int ChunkCount)
{
    return sizeof(unsigned long long) * ChunkCount;
}

//
// Returns 0 on success, -1 on invalid parameters.
//
static __inline int CableRing_Init(
    CABLE_RING*         Ring,
    unsigned char*      Data,
    unsigned long long* Tags,
    unsigned int        FrameBytes,
    unsigned int        ChunkFrames,
    unsigned int        ChunkCount)
{
    if (Ring == 0 || Data == 0 || Tags == 0 || FrameBytes == 0 ||
        !CableRing_IsPow2(ChunkFrames) || !CableRing_IsPow2(ChunkCount))
    {
        return -1;
    }
    Ring->Data        = Data;
    Ring->Tags        = Tags;
    Ring->FrameBytes  = FrameBytes;
    Ring->ChunkFrames = ChunkFrames;
    Ring->ChunkCount  = ChunkCount;
    memset(Tags, 0, CableRing_TagBytes(ChunkCount));
    return 0;
}

static __inline void CableRing_Clear(CABLE_RING* Ring)
{
    memset(Ring->Tags, 0, CableRing_TagBytes(Ring->ChunkCount));
}

//
// Write Frames frames starting at absolute frame Frame.
// Negative frames are skipped. Writing into a chunk that holds an older
// absolute chunk zeroes it first, so unwritten parts of a chunk read as silence.
//
static __inline void CableRing_Write(
    CABLE_RING*          Ring,
    long long            Frame,
    const unsigned char* Src,
    unsigned long long   Frames)
{
    const unsigned int fb = Ring->FrameBytes;
    const unsigned int cf = Ring->ChunkFrames;

    while (Frames > 0)
    {
        unsigned long long n;

        if (Frame < 0)
        {
            n = (unsigned long long)(-Frame);
            if (n > Frames) n = Frames;
            Frame  += (long long)n;
            Src    += n * fb;
            Frames -= n;
            continue;
        }

        {
            unsigned long long chunk   = (unsigned long long)Frame / cf;
            unsigned int       inChunk = (unsigned int)((unsigned long long)Frame & (cf - 1));
            unsigned int       slot    = (unsigned int)(chunk & (Ring->ChunkCount - 1));
            unsigned char*     base    = Ring->Data + (size_t)slot * cf * fb;

            if (Ring->Tags[slot] != chunk + 1)
            {
                memset(base, 0, (size_t)cf * fb);
                Ring->Tags[slot] = chunk + 1;
            }

            n = cf - inChunk;
            if (n > Frames) n = Frames;
            memcpy(base + (size_t)inChunk * fb, Src, (size_t)n * fb);
        }

        Frame  += (long long)n;
        Src    += n * fb;
        Frames -= n;
    }
}

//
// Read Frames frames starting at absolute frame Frame into Dst.
// Frames that were never written (or were overwritten by a newer lap) read as zeros.
// Returns the number of frames that came from valid chunks.
//
static __inline unsigned long long CableRing_Read(
    const CABLE_RING*  Ring,
    long long          Frame,
    unsigned char*     Dst,
    unsigned long long Frames)
{
    const unsigned int fb = Ring->FrameBytes;
    const unsigned int cf = Ring->ChunkFrames;
    unsigned long long valid = 0;

    while (Frames > 0)
    {
        unsigned long long n;

        if (Frame < 0)
        {
            n = (unsigned long long)(-Frame);
            if (n > Frames) n = Frames;
            memset(Dst, 0, (size_t)n * fb);
        }
        else
        {
            unsigned long long chunk   = (unsigned long long)Frame / cf;
            unsigned int       inChunk = (unsigned int)((unsigned long long)Frame & (cf - 1));
            unsigned int       slot    = (unsigned int)(chunk & (Ring->ChunkCount - 1));
            const unsigned char* base  = Ring->Data + (size_t)slot * cf * fb;

            n = cf - inChunk;
            if (n > Frames) n = Frames;

            if (Ring->Tags[slot] == chunk + 1)
            {
                memcpy(Dst, base + (size_t)inChunk * fb, (size_t)n * fb);
                valid += n;
            }
            else
            {
                memset(Dst, 0, (size_t)n * fb);
            }
        }

        Frame  += (long long)n;
        Dst    += n * fb;
        Frames -= n;
    }
    return valid;
}

//
// Frames elapsed on a clock of ClockFreq ticks/s since Epoch, at SampleRate.
// Split into whole seconds + remainder so it never overflows 64 bits
// (a naive delta * rate overflows after ~5 hours at 10 MHz / 48 kHz).
//
static __inline long long CableClock_FramesAt(
    long long Now,
    long long Epoch,
    long long ClockFreq,
    unsigned int SampleRate)
{
    long long delta = Now - Epoch;
    long long sign  = 1;
    long long whole, rem;

    if (ClockFreq <= 0) return 0;
    if (delta < 0) { sign = -1; delta = -delta; }

    whole = delta / ClockFreq;
    rem   = delta % ClockFreq;
    return sign * (whole * (long long)SampleRate + (rem * (long long)SampleRate) / ClockFreq);
}

#ifdef __cplusplus
}
#endif

#endif // _ECHOLINE_CABLE_RING_CORE_H_
