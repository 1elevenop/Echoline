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
    driver adds no buffering beyond the safety margin (default 2 frames, CableFormat.h).

    Lock order: stream m_PositionSpinLock -> CCable::m_Lock. The cable never
    calls back into a stream.

--*/

#ifndef _ECHOLINE_CABLE_H_
#define _ECHOLINE_CABLE_H_

#include "CableCore.h"

#include "CableFormat.h"

//
// Per-cable configuration, from the devnode's "Device Parameters" key (one root devnode
// per cable). Missing or invalid values fall back to the defaults (CableFormat.h).
//   CableName      REG_SZ     1..63 chars                  default "CABLE"
//   SampleRate     REG_DWORD  44100, 48000, 96000, 192000  default 48000
//   BitsPerSample  REG_DWORD  16, 24 (in 32), 32 (float)   default 16
//   Channels       REG_DWORD  1, 2, 4, 6, 8                default 2
//   SafetyFrames   REG_DWORD  2 frames .. 500 ms           default 2 frames
// An unsupported format combination falls back to 48 kHz / 16-bit / stereo as a whole.
//
#define ECHOLINE_MAX_NAME_CHARS           63
#define ECHOLINE_DEFAULT_NAME             L"CABLE"

#define ECHOLINE_POOLTAG                  'lbaC'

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
        _In_ ULONG SafetyFrames,
        _In_ ULONG ChunkCount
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

    // Level meter (CableCore_SetMeter / _TakePeaks), under the lock.
    _IRQL_requires_max_(DISPATCH_LEVEL)
    VOID SetMeter(_In_ ULONG Channels, _In_ ULONG SampleBytes);
    _IRQL_requires_max_(DISPATCH_LEVEL)
    ULONG TakePeaks(_Out_writes_(CABLE_CORE_MAX_METER_CHANNELS) PULONG Peaks);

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

#endif // _ECHOLINE_CABLE_H_
