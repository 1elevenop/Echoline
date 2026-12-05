/*++

Module Name:

    vcableprops.h

Abstract:

    Custom KS property set of the Virtual Audio Cable. Shared by the driver and
    user-mode tools (vcable_test, later the vcable manager). With <ks.h> the GUID
    is a DEFINE_GUIDSTRUCT; without it (user mode) a DEFINE_GUID, so include
    <initguid.h> in exactly one source file.

    KSPROPSETID_VCable / KSPROPERTY_VCABLE_COUNTERS (GET, on every wave filter of
    the cable) returns VCABLE_COUNTERS: the cable's diagnostic counters. They only
    ever grow while the cable device exists, so a tool reads them before and after
    a run and compares.

--*/

#ifndef _VCABLE_PROPS_H_
#define _VCABLE_PROPS_H_

// {9C3C8DBC-DE97-4999-942E-2BFC60CF5A66}
#define STATIC_KSPROPSETID_VCable \
    0x9c3c8dbcL, 0xde97, 0x4999, 0x94, 0x2e, 0x2b, 0xfc, 0x60, 0xcf, 0x5a, 0x66
#ifdef DEFINE_GUIDSTRUCT
DEFINE_GUIDSTRUCT("9C3C8DBC-DE97-4999-942E-2BFC60CF5A66", KSPROPSETID_VCable);
#define KSPROPSETID_VCable DEFINE_GUIDNAMED(KSPROPSETID_VCable)
#else
DEFINE_GUID(KSPROPSETID_VCable, STATIC_KSPROPSETID_VCable);
#endif

typedef enum
{
    KSPROPERTY_VCABLE_COUNTERS = 1      // GET: VCABLE_COUNTERS
} KSPROPERTY_VCABLE;

#define VCABLE_COUNTERS_VERSION 1

typedef struct _VCABLE_COUNTERS
{
    ULONG       Size;                   // sizeof(VCABLE_COUNTERS) filled by the driver
    ULONG       Version;                // VCABLE_COUNTERS_VERSION
    ULONGLONG   UnderrunFrames;         // capture read frames render had not provided yet
    ULONGLONG   RenderSkippedFrames;    // render frames dropped: cable not advanced in time
    ULONGLONG   BusyRejects;            // 2nd render/capture stream refused (plays/records nothing)
    ULONG       DetachedStreams;        // streams detached by a format mismatch (silence)
    ULONG       Reserved;
} VCABLE_COUNTERS, *PVCABLE_COUNTERS;

#endif // _VCABLE_PROPS_H_
