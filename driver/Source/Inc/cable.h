/*++

Module Name:

    cable.h

Abstract:

    CCable: one virtual audio cable = one render (Input) stream feeding one
    capture (Output) stream through a time-indexed ring.

    Both streams are mapped onto ONE cable clock (QPC-derived frame count), so
    they can never drift apart. Every position update of either stream calls
    into the cable under a single spinlock; a capture update first pulls the
    render DMA buffer up to "now", then fills the capture DMA buffer from the
    ring. Render and capture therefore move in lock-step and the driver adds no
    buffering beyond the configured safety margin (default 0 frames).

    Lock order: stream m_PositionSpinLock -> CCable::m_Lock. The cable never
    calls back into a stream.

--*/

#ifndef _VCABLE_CABLE_H_
#define _VCABLE_CABLE_H_

#include "CableRingCore.h"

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

#define VCABLE_DEFAULT_SAFETY_FRAMES    0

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
    ULONGLONG GetUnderrunFrames() const     { return m_UnderrunFrames; }
    ULONGLONG GetRenderSkippedFrames() const { return m_RenderSkippedFrames; }

private:
    LONGLONG CableFrameAt(_In_ LARGE_INTEGER Qpc) const
    {
        return CableClock_FramesAt(Qpc.QuadPart, m_EpochQpc, m_QpcFrequency, m_SampleRate);
    }

    VOID PushRenderLocked(_In_ LONGLONG TargetFrame);

    KSPIN_LOCK      m_Lock;
    CABLE_RING      m_Ring;
    PVOID           m_RingMemory;

    ULONG           m_SampleRate;
    ULONG           m_BlockAlign;
    ULONG           m_SafetyFrames;
    LONGLONG        m_EpochQpc;
    LONGLONG        m_QpcFrequency;

    // Render (cable Input) state. Cable frame f lives at render linear byte
    // (f - m_RenderFrameOffset) * m_BlockAlign.
    PVOID           m_RenderOwner;
    PBYTE           m_RenderDma;
    ULONG           m_RenderDmaSize;
    LONGLONG        m_RenderFrameOffset;
    LONGLONG        m_RenderPushedUpTo;     // first cable frame not yet copied into the ring

    // Capture (cable Output) state. Capture linear byte p holds cable frame
    // m_CaptureFrameOffset + p / m_BlockAlign.
    PVOID           m_CaptureOwner;
    LONGLONG        m_CaptureFrameOffset;

    ULONGLONG       m_UnderrunFrames;       // capture asked for frames render had not provided yet
    ULONGLONG       m_RenderSkippedFrames;  // render frames dropped because nobody advanced the cable in time
};

typedef CCable* PCCABLE;

#endif // _VCABLE_CABLE_H_
