/*++

Module Name:

    cable.cpp

Abstract:

    CCable (see cable.h): kernel wrapper around CableCore.h. Adds non-paged ring
    memory, the QPC epoch and a spinlock. Everything except Initialize and
    Cleanup runs at DISPATCH_LEVEL, so this file is entirely non-paged.

--*/

#include "definitions.h"
#include "cable.h"
#include "trace.h"
#include "cable.tmh"

#pragma code_seg()

static NTSTATUS CableCoreToNtStatus(int Result)
{
    switch (Result)
    {
    case CABLE_CORE_OK:         return STATUS_SUCCESS;
    case CABLE_CORE_EBUSY:      return STATUS_DEVICE_BUSY;
    case CABLE_CORE_ENOTREADY:  return STATUS_DEVICE_NOT_READY;
    default:                    return STATUS_INVALID_PARAMETER;
    }
}

//=============================================================================
CCable::CCable()
    : m_RingMemory(NULL),
      m_SampleRate(0),
      m_BlockAlign(0)
{
    KeInitializeSpinLock(&m_Lock);
    RtlZeroMemory(&m_Core, sizeof(m_Core));
}

//=============================================================================
CCable::~CCable()
{
    Cleanup();
}

//=============================================================================
_Use_decl_annotations_
NTSTATUS CCable::Initialize
(
    ULONG SampleRate,
    ULONG BlockAlign,
    ULONG SafetyFrames,
    ULONG ChunkCount
)
{
    if (m_RingMemory != NULL)
    {
        return STATUS_SUCCESS;
    }
    if (SampleRate == 0 || BlockAlign == 0)
    {
        return STATUS_INVALID_PARAMETER;
    }

    const size_t tagBytes  = CableRing_TagBytes(ChunkCount);
    const size_t dataBytes = CableRing_DataBytes(BlockAlign, ECHOLINE_CHUNK_FRAMES, ChunkCount);

    // Tags first (8-byte aligned), audio data after.
    PUCHAR mem = (PUCHAR)ExAllocatePool2(POOL_FLAG_NON_PAGED, tagBytes + dataBytes, ECHOLINE_POOLTAG);
    if (mem == NULL)
    {
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    LARGE_INTEGER freq;
    LARGE_INTEGER now = KeQueryPerformanceCounter(&freq);

    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    int result = CableCore_Init(&m_Core,
                                mem + tagBytes,
                                (unsigned long long*)mem,
                                ECHOLINE_CHUNK_FRAMES,
                                ChunkCount,
                                SampleRate,
                                BlockAlign,
                                SafetyFrames,
                                now.QuadPart,
                                freq.QuadPart);
    if (result == CABLE_CORE_OK)
    {
        m_RingMemory = mem;
        m_SampleRate = SampleRate;
        m_BlockAlign = BlockAlign;
    }
    KeReleaseSpinLock(&m_Lock, irql);

    if (result != CABLE_CORE_OK)
    {
        ExFreePoolWithTag(mem, ECHOLINE_POOLTAG);
    }
    TraceEvents(result == CABLE_CORE_OK ? TRACE_LEVEL_INFORMATION : TRACE_LEVEL_ERROR, TRACE_CABLE,
                "Cable ring init: %lu Hz, %lu B/frame, safety %lu frames, %lu chunks -> %!STATUS!",
                SampleRate, BlockAlign, SafetyFrames, ChunkCount, CableCoreToNtStatus(result));
    return CableCoreToNtStatus(result);
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::Cleanup()
{
    PVOID mem;
    KIRQL irql;

    KeAcquireSpinLock(&m_Lock, &irql);
    mem = m_RingMemory;
    m_RingMemory = NULL;
    CableCore_Detach(&m_Core);
    KeReleaseSpinLock(&m_Lock, irql);

    if (mem != NULL)
    {
        ExFreePoolWithTag(mem, ECHOLINE_POOLTAG);
        TraceEvents(TRACE_LEVEL_INFORMATION, TRACE_CABLE, "Cable ring freed");
    }
}

//=============================================================================
_Use_decl_annotations_
NTSTATUS CCable::RegisterRender
(
    PVOID           Owner,
    PBYTE           DmaBuffer,
    ULONG           DmaBufferSize,
    ULONGLONG       LinearBytes,
    LARGE_INTEGER   Qpc
)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    int result = CableCore_RegisterRender(&m_Core, Owner, DmaBuffer, DmaBufferSize, LinearBytes, Qpc.QuadPart);
    KeReleaseSpinLock(&m_Lock, irql);
    TraceRegister("render", Owner, result);
    return CableCoreToNtStatus(result);
}

//=============================================================================
_Use_decl_annotations_
NTSTATUS CCable::RegisterCapture
(
    PVOID           Owner,
    ULONGLONG       LinearBytes,
    LARGE_INTEGER   Qpc
)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    int result = CableCore_RegisterCapture(&m_Core, Owner, LinearBytes, Qpc.QuadPart);
    KeReleaseSpinLock(&m_Lock, irql);
    TraceRegister("capture", Owner, result);
    return CableCoreToNtStatus(result);
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::Unregister(PVOID Owner)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    const BOOLEAN wasRegistered = Owner != NULL && (m_Core.RenderOwner == Owner || m_Core.CaptureOwner == Owner);
    CableCore_Unregister(&m_Core, Owner);
    KeReleaseSpinLock(&m_Lock, irql);
    if (!wasRegistered)
    {
        return;     // Unregister is called on every exit from RUN and again on teardown
    }
    TraceEvents(TRACE_LEVEL_INFORMATION, TRACE_CABLE,
                "Stream %p unregistered; totals: underrun %I64u, render skipped %I64u, refused %I64u, detached %ld",
                Owner, m_Core.UnderrunFrames, m_Core.RenderSkippedFrames, m_Core.BusyRejects, m_DetachedStreams);
}

//=============================================================================
// Register outcome plus the glitch totals so far; a refused stream is a WARNING.
// Counters are read without the lock: monotonic 64-bit values, at worst one update old.
_Use_decl_annotations_
VOID CCable::TraceRegister(PCSTR Side, PVOID Owner, int Result)
{
    TraceEvents(Result == CABLE_CORE_OK ? TRACE_LEVEL_INFORMATION : TRACE_LEVEL_WARNING, TRACE_CABLE,
                "Stream %p register %s -> %!STATUS!; totals: underrun %I64u, render skipped %I64u, refused %I64u, detached %ld",
                Owner, Side, CableCoreToNtStatus(Result),
                m_Core.UnderrunFrames, m_Core.RenderSkippedFrames, m_Core.BusyRejects, m_DetachedStreams);
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::OnRenderAdvance(PVOID Owner, LARGE_INTEGER Qpc)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    CableCore_OnRenderAdvance(&m_Core, Owner, Qpc.QuadPart);
    KeReleaseSpinLock(&m_Lock, irql);
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::OnCaptureAdvance
(
    PVOID           Owner,
    LARGE_INTEGER   Qpc,
    PBYTE           DmaBuffer,
    ULONG           DmaBufferSize,
    ULONGLONG       LinearBytes,
    ULONG           Bytes
)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    CableCore_OnCaptureAdvance(&m_Core, Owner, Qpc.QuadPart, DmaBuffer, DmaBufferSize, LinearBytes, Bytes);
    KeReleaseSpinLock(&m_Lock, irql);
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::SetMeter(ULONG Channels, ULONG SampleBytes)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    CableCore_SetMeter(&m_Core, Channels, SampleBytes);
    KeReleaseSpinLock(&m_Lock, irql);
}

//=============================================================================
_Use_decl_annotations_
ULONG CCable::TakePeaks(PULONG Peaks)
{
    KIRQL irql;
    unsigned int tmp[CABLE_CORE_MAX_METER_CHANNELS];
    KeAcquireSpinLock(&m_Lock, &irql);
    ULONG channels = CableCore_TakePeaks(&m_Core, tmp);
    KeReleaseSpinLock(&m_Lock, irql);
    for (ULONG i = 0; i < CABLE_CORE_MAX_METER_CHANNELS; i++)
    {
        Peaks[i] = tmp[i];
    }
    return channels;
}
