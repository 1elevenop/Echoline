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

    LARGE_INTEGER freq;
    LARGE_INTEGER now = KeQueryPerformanceCounter(&freq);

    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    int result = CableCore_Init(&m_Core,
                                mem + tagBytes,
                                (unsigned long long*)mem,
                                VCABLE_CHUNK_FRAMES,
                                VCABLE_CHUNK_COUNT,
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
        ExFreePoolWithTag(mem, VCABLE_POOLTAG);
    }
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
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    int result = CableCore_RegisterRender(&m_Core, Owner, DmaBuffer, DmaBufferSize, LinearBytes, Qpc.QuadPart);
    KeReleaseSpinLock(&m_Lock, irql);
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
    return CableCoreToNtStatus(result);
}

//=============================================================================
_Use_decl_annotations_
VOID CCable::Unregister(PVOID Owner)
{
    KIRQL irql;
    KeAcquireSpinLock(&m_Lock, &irql);
    CableCore_Unregister(&m_Core, Owner);
    KeReleaseSpinLock(&m_Lock, irql);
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
