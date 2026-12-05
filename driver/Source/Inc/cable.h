/*++

Module Name:

    cable.h

Abstract:

    CCable: one virtual audio cable = one render (Input) stream feeding one
    capture (Output) stream through a time-indexed ring.

    All synchronisation logic lives in CableCore.h (plain C, unit-tested and
    simulated in user mode). CCable only adds what the kernel needs:
    non-paged ring memory, the QPC epoch, and a spinlock around every call.

    Both streams are mapped onto ONE cable clock, so they never drift apart.
    A capture update first pulls the render DMA buffer up to "now", then fills
    the capture DMA buffer, so render and capture move in lock-step and the
    driver adds no buffering beyond the safety margin (default 0 frames).

    Lock order: stream m_PositionSpinLock -> CCable::m_Lock. The cable never
    calls back into a stream.

--*/

#ifndef _VCABLE_CABLE_H_
#define _VCABLE_CABLE_H_

#include "CableCore.h"

//
// v1 locked format. Both endpoint wave tables must match these values.
//
#define VCABLE_SAMPLE_RATE              48000
#define VCABLE_BITS_PER_SAMPLE          16
#define VCABLE_CHANNELS                 2
#define VCABLE_BLOCK_ALIGN              (VCABLE_CHANNELS * VCABLE_BITS_PER_SAMPLE / 8)
#define VCABLE_AVG_BYTES_PER_SEC        (VCABLE_SAMPLE_RATE * VCABLE_BLOCK_ALIGN)

//
// Ring geometry: 1024 chunks x 64 frames = 65536 frames (~1.37 s at 48 kHz).
// Latency does not depend on ring size; this is history/headroom only.
//
#define VCABLE_CHUNK_FRAMES             64
#define VCABLE_CHUNK_COUNT              1024

//
// Safety margin between render and capture, in frames. Must be at least
// 1 ms + 1 frame: the stream position math (ms-truncated, with a sub-ms carry
// that survives pause/run) can report a position up to that far ahead of the
// cable clock. With 0 the capture side reads frames render has not produced
// yet (proven by tests/cable_sim_test.c). 49 frames = ~1.02 ms at 48 kHz.
//
#define VCABLE_DEFAULT_SAFETY_FRAMES    (VCABLE_SAMPLE_RATE / 1000 + 1)

// Largest SafetyFrames accepted from the registry: 500 ms. Above that the cable is useless
// as a cable, and the ring (~1.37 s) must hold the margin plus the engine's buffering.
#define VCABLE_MAX_SAFETY_FRAMES        (VCABLE_SAMPLE_RATE / 2)

//
// Per-cable configuration, from the devnode's "Device Parameters" key (one root devnode
// per cable). Missing or invalid values fall back to the defaults. The format values are
// checked against the v1 locked format; other formats arrive in M6.
//   CableName      REG_SZ     1..63 chars       default "CABLE"
//   SampleRate     REG_DWORD  48000 only (v1)
//   BitsPerSample  REG_DWORD  16 only (v1)
//   Channels       REG_DWORD  2 only (v1)
//   SafetyFrames   REG_DWORD  49 .. 24000       default 49 (1 ms + 1 frame)
//
#define VCABLE_MAX_NAME_CHARS           63
#define VCABLE_DEFAULT_NAME             L"CABLE"

#define VCABLE_POOLTAG                  'lbaC'

class CCable
{
public:
    CCable();
    ~CCable();

    _IRQL_requires_max_(PASSIVE_LEVEL)
    NTSTATUS Initialize
    (
        _In_ ULONG SampleRate,
        _In_ ULONG BlockAlign,
        _In_ ULONG SafetyFrames
    );

    _IRQL_requires_max_(PASSIVE_LEVEL)
    VOID Cleanup();

    BOOLEAN IsInitialized() const { return m_RingMemory != NULL; }

    BOOLEAN FormatMatches(_In_ ULONG SampleRate, _In_ ULONG BlockAlign) const
    {
        return SampleRate == m_SampleRate && BlockAlign == m_BlockAlign;
    }

    // Called when a render stream enters KSSTATE_RUN.
    _IRQL_requires_max_(DISPATCH_LEVEL)
    NTSTATUS RegisterRender
    (
        _In_ PVOID          Owner,
        _In_ PBYTE          DmaBuffer,
        _In_ ULONG          DmaBufferSize,
        _In_ ULONGLONG      LinearBytes,
        _In_ LARGE_INTEGER  Qpc
    );

    // Called when a capture stream enters KSSTATE_RUN.
    _IRQL_requires_max_(DISPATCH_LEVEL)
    NTSTATUS RegisterCapture
    (
        _In_ PVOID          Owner,
        _In_ ULONGLONG      LinearBytes,
        _In_ LARGE_INTEGER  Qpc
    );

    // Called when a stream leaves KSSTATE_RUN or is destroyed. Safe to call twice.
    _IRQL_requires_max_(DISPATCH_LEVEL)
    VOID Unregister(_In_ PVOID Owner);

    // Render position update: copy render DMA -> ring up to the cable frame at Qpc.
    _IRQL_requires_max_(DISPATCH_LEVEL)
    VOID OnRenderAdvance(_In_ PVOID Owner, _In_ LARGE_INTEGER Qpc);

    // Capture position update: pull render up to Qpc, then fill Bytes of the
    // capture DMA buffer starting at linear byte LinearBytes. Always fills the
    // region (zeros if this stream is not the registered capture stream).
    _IRQL_requires_max_(DISPATCH_LEVEL)
    VOID OnCaptureAdvance
    (
        _In_ PVOID                          Owner,
        _In_ LARGE_INTEGER                  Qpc,
        _Inout_updates_bytes_(DmaBufferSize) PBYTE DmaBuffer,
        _In_ ULONG                          DmaBufferSize,
        _In_ ULONGLONG                      LinearBytes,
        _In_ ULONG                          Bytes
    );

    // Diagnostics (read without the lock; values are monotonic counters).
    ULONGLONG GetUnderrunFrames() const      { return m_Core.UnderrunFrames; }
    ULONGLONG GetRenderSkippedFrames() const { return m_Core.RenderSkippedFrames; }
    ULONGLONG GetBusyRejects() const         { return m_Core.BusyRejects; }       // 2nd stream refused
    LONG      GetDetachedStreams() const     { return m_DetachedStreams; }         // format mismatch

    // A stream whose format does not match the cable stays detached (records silence or
    // discards what it plays). Counted so it is never silent without a trace.
    VOID NoteDetachedStream()                { InterlockedIncrement(&m_DetachedStreams); }

private:
    _IRQL_requires_max_(DISPATCH_LEVEL)
    VOID TraceRegister(_In_ PCSTR Side, _In_ PVOID Owner, _In_ int Result);   // WPP, cable.cpp

    KSPIN_LOCK      m_Lock;
    CABLE_CORE      m_Core;         // guarded by m_Lock
    PVOID           m_RingMemory;
    ULONG           m_SampleRate;
    ULONG           m_BlockAlign;
    volatile LONG   m_DetachedStreams = 0;
};

typedef CCable* PCCABLE;

#endif // _VCABLE_CABLE_H_
