/*++

Module Name:

    cable.cpp

Abstract:

    Implementation of CCable (see cable.h). Everything except Initialize and
    Cleanup runs at DISPATCH_LEVEL, so this file is entirely non-paged.

--*/

#include "definitions.h"
#include "cable.h"

#pragma code_seg()

//=============================================================================
CCable::CCable()
    : m_RingMemory(NULL),
      m_SampleRate(0),
      m_BlockAlign(0),
      m_SafetyFrames(0),
      m_EpochQpc(0),
      m_QpcFrequency(0),
      m_RenderOwner(NULL),
      m_RenderDma(NULL),
      m_RenderDmaSize(0),
      m_RenderFrameOffset(0),
      m_RenderPushedUpTo(0),
      m_CaptureOwner(NULL),
      m_CaptureFrameOffset(0),
      m_UnderrunFrames(0),
      m_RenderSkippedFrames(0)
{
    KeInitializeSpinLock(&m_Lock);
    RtlZeroMemory(&m_Ring, sizeof(m_Ring));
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
    ULONG SafetyFrames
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

    const size_t tagBytes  = CableRing_TagBytes(VCABLE_CHUNK_COUNT);
    const size_t dataBytes = CableRing_DataBytes(BlockAlign, VCABLE_CHUNK_FRAMES, VCABLE_CHUNK_COUNT);

    // Tags first (8-byte aligned), audio data after.
    PUCHAR mem = (PUCHAR)ExAllocatePool2(POOL_FLAG_NON_PAGED, tagBytes + dataBytes, VCABLE_POOLTAG);
    if (mem == NULL)
    {
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    if (CableRing_Init(&m_Ring,
                       mem + tagBytes,
                       (unsigned long long*)mem,
                       BlockAlign,
                       VCABLE_CHUNK_FRAMES,
                       VCABLE_CHUNK_COUNT) != 0)
    {
        ExFreePoolWithTag(mem, VCABLE_POOLTAG);
        return STATUS_INVALID_PARAMETER;
    }

    LARGE_INTEGER freq;
    LARGE_INTEGER now = KeQueryPerformanceCounter(&freq);

    m_SampleRate    = SampleRate;
    m_BlockAlign    = BlockAlign;
    m_SafetyFrames  = SafetyFrames;
    m_QpcFrequency  = freq.QuadPart;
    m_EpochQpc      = now.QuadPart;
    m_RingMemory    = mem;

    return STATUS_SUCCESS;
}

//=============================================================================
VOID CCable::Cleanup()
{
    PVOID mem;
    KIRQL irql;

    KeAcquireSpinLock(&m_Lock, &irql);
    mem = m_RingMemory;
    m_RingMemory    = NULL;
    m_RenderOwner   = NULL;
    m_RenderDma     = NULL;
    m_RenderDmaSize = 0;
    m_CaptureOwner  = NULL;
    RtlZeroMemory(&m_Ring, sizeof(m_Ring));
    KeReleaseSpinLock(&m_Lock, irql);

    if (mem != NULL)
    {
        ExFreePoolWithTag(mem, VCABLE_POOLTAG);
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
    NTSTATUS status = STATUS_SUCCESS;
    KIRQL irql;

    if (Owner == NULL || DmaBuffer == NULL ||
        DmaBufferSize < m_BlockAlign || m_BlockAlign == 0 ||
        (DmaBufferSize % m_BlockAlign) != 0)
    {
        return STATUS_INVALID_PARAMETER;
    }

    KeAcquireSpinLock(&m_Lock, &irql);

    if (m_RingMemory == NULL)
    {
        status = STATUS_DEVICE_NOT_READY;
    }
    else if (m_RenderOwner != NULL && m_RenderOwner != Owner)
    {
        status = STATUS_DEVICE_BUSY;
    }
    else
    {
        LONGLONG f0 = CableFrameAt(Qpc);

        m_RenderOwner       = Owner;
        m_RenderDma         = DmaBuffer;
        m_RenderDmaSize     = DmaBufferSize;
        m_RenderFrameOffset = f0 - (LONGLONG)(LinearBytes / m_BlockAlign);
        m_RenderPushedUpTo  = f0;
    }

    KeReleaseSpinLock(&m_Lock, irql);
    return status;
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
    NTSTATUS status = STATUS_SUCCESS;
    KIRQL irql;

    if (Owner == NULL || m_BlockAlign == 0)
    {
        return STATUS_INVALID_PARAMETER;
    }

    KeAcquireSpinLock(&m_Lock, &irql);

    if (m_RingMemory == NULL)
    {
        status = STATUS_DEVICE_NOT_READY;
    }
    else if (m_CaptureOwner != NULL && m_CaptureOwner != Owner)
    {
        status = STATUS_DEVICE_BUSY;
    }
    else
    {
        LONGLONG f0 = CableFrameAt(Qpc);

        m_CaptureOwner       = Owner;
        m_CaptureFrameOffset = f0 - (LONGLONG)(LinearBytes / m_BlockAlign) - (LONGLONG)m_SafetyFrames;
    }

    KeReleaseSpinLock(&m_Lock, irql);
    return status;
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::Unregister(PVOID Owner)
{
    KIRQL irql;

    if (Owner == NULL)
    {
        return;
    }

    KeAcquireSpinLock(&m_Lock, &irql);

    if (m_RenderOwner == Owner)
    {
        m_RenderOwner   = NULL;
        m_RenderDma     = NULL;
        m_RenderDmaSize = 0;
    }
    if (m_CaptureOwner == Owner)
    {
        m_CaptureOwner = NULL;
    }

    KeReleaseSpinLock(&m_Lock, irql);
}

//=============================================================================
// Copy render DMA bytes for cable frames [m_RenderPushedUpTo, TargetFrame)
// into the ring. Caller holds m_Lock.
//
VOID CCable::PushRenderLocked(LONGLONG TargetFrame)
{
    if (m_RenderOwner == NULL || m_RingMemory == NULL || TargetFrame <= m_RenderPushedUpTo)
    {
        return;
    }

    const ULONG    ba        = m_BlockAlign;
    const LONGLONG dmaFrames = (LONGLONG)(m_RenderDmaSize / ba);
    LONGLONG       from      = m_RenderPushedUpTo;

    // Only the most recent half of the render buffer is guaranteed to still hold
    // the audio for those frames; anything older may already be overwritten by
    // the audio engine. This only happens if nothing advanced the cable for a
    // long time (normally the render timer does it every period).
    const LONGLONG maxSpan = dmaFrames / 2 > 0 ? dmaFrames / 2 : 1;
    if (TargetFrame - from > maxSpan)
    {
        m_RenderSkippedFrames += (ULONGLONG)(TargetFrame - maxSpan - from);
        from = TargetFrame - maxSpan;
    }

    while (from < TargetFrame)
    {
        LONGLONG renderFrame = from - m_RenderFrameOffset;
        if (renderFrame < 0)
        {
            // Before this render stream started: nothing to copy.
            from = m_RenderFrameOffset;
            continue;
        }

        ULONG    dmaOffset  = (ULONG)(((ULONGLONG)renderFrame * ba) % m_RenderDmaSize);
        LONGLONG untilWrap  = (LONGLONG)((m_RenderDmaSize - dmaOffset) / ba);
        LONGLONG n          = TargetFrame - from;
        if (n > untilWrap)
        {
            n = untilWrap;
        }

        CableRing_Write(&m_Ring, from, m_RenderDma + dmaOffset, (unsigned long long)n);
        from += n;
    }

    m_RenderPushedUpTo = TargetFrame;
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::OnRenderAdvance(PVOID Owner, LARGE_INTEGER Qpc)
{
    KIRQL irql;

    KeAcquireSpinLock(&m_Lock, &irql);
    if (Owner != NULL && Owner == m_RenderOwner)
    {
        PushRenderLocked(CableFrameAt(Qpc));
    }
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

    if (DmaBuffer == NULL || DmaBufferSize == 0 || Bytes == 0)
    {
        return;
    }
    if (Bytes > DmaBufferSize)
    {
        // More than a whole buffer elapsed: only the newest DmaBufferSize bytes
        // can still be read by the audio engine, so fill exactly those.
        ULONG skip = Bytes - DmaBufferSize;
        LinearBytes += skip;
        Bytes       -= skip;
    }

    KeAcquireSpinLock(&m_Lock, &irql);

    const ULONG ba = m_BlockAlign;
    BOOLEAN active = (Owner != NULL && Owner == m_CaptureOwner && m_RingMemory != NULL &&
                      ba != 0 && (DmaBufferSize % ba) == 0);

    ULONG dmaOffset = (ULONG)(LinearBytes % DmaBufferSize);

    if (!active)
    {
        // Not the cable's capture stream (or misconfigured): deliver silence.
        while (Bytes > 0)
        {
            ULONG run = min(Bytes, DmaBufferSize - dmaOffset);
            RtlZeroMemory(DmaBuffer + dmaOffset, run);
            dmaOffset = (dmaOffset + run) % DmaBufferSize;
            Bytes -= run;
        }
        KeReleaseSpinLock(&m_Lock, irql);
        return;
    }

    // Lock-step: make sure the ring holds render audio up to "now" before reading.
    PushRenderLocked(CableFrameAt(Qpc));

    LONGLONG frame  = m_CaptureFrameOffset + (LONGLONG)(LinearBytes / ba);
    ULONG    frames = Bytes / ba;
    ULONG    tail   = Bytes % ba;

    while (frames > 0)
    {
        ULONG n = min(frames, (DmaBufferSize - dmaOffset) / ba);

        CableRing_Read(&m_Ring, frame, DmaBuffer + dmaOffset, n);

        if (m_RenderOwner != NULL && frame + (LONGLONG)n > m_RenderPushedUpTo)
        {
            LONGLONG firstMissing = frame > m_RenderPushedUpTo ? frame : m_RenderPushedUpTo;
            m_UnderrunFrames += (ULONGLONG)(frame + (LONGLONG)n - firstMissing);
        }

        frame     += n;
        frames    -= n;
        dmaOffset  = (dmaOffset + n * ba) % DmaBufferSize;
    }

    if (tail > 0)
    {
        // Never split a frame; a partial frame stays silent.
        while (tail > 0)
        {
            ULONG run = min(tail, DmaBufferSize - dmaOffset);
            RtlZeroMemory(DmaBuffer + dmaOffset, run);
            dmaOffset = (dmaOffset + run) % DmaBufferSize;
            tail -= run;
        }
    }

    KeReleaseSpinLock(&m_Lock, irql);
}
