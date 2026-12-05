/*++

Module Name:

    echolineprops.h

Abstract:

    Custom KS property set of the Virtual Audio Cable. Shared by the driver and
    user-mode tools (echoline_test, later the echoline manager). With <ks.h> the GUID
    is a DEFINE_GUIDSTRUCT; without it (user mode) a DEFINE_GUID, so include
    <initguid.h> in exactly one source file.

    KSPROPSETID_Echoline / KSPROPERTY_ECHOLINE_COUNTERS (GET, on every wave filter of
    the cable) returns ECHOLINE_COUNTERS: the cable's diagnostic counters. They only
    ever grow while the cable device exists, so a tool reads them before and after
    a run and compares.

    KSPROPERTY_ECHOLINE_LEVELS (GET) returns ECHOLINE_LEVELS: the peak |sample| per channel of the
    audio played into the cable since the previous LEVELS read (any reader resets it), on a
    16-bit scale. The manager polls it ~20 times a second for its level meters.

--*/

#ifndef _ECHOLINE_PROPS_H_
#define _ECHOLINE_PROPS_H_

// {9C3C8DBC-DE97-4999-942E-2BFC60CF5A66}
#define STATIC_KSPROPSETID_Echoline \
    0x9c3c8dbcL, 0xde97, 0x4999, 0x94, 0x2e, 0x2b, 0xfc, 0x60, 0xcf, 0x5a, 0x66
#ifdef DEFINE_GUIDSTRUCT
DEFINE_GUIDSTRUCT("9C3C8DBC-DE97-4999-942E-2BFC60CF5A66", KSPROPSETID_Echoline);
#define KSPROPSETID_Echoline DEFINE_GUIDNAMED(KSPROPSETID_Echoline)
#else
DEFINE_GUID(KSPROPSETID_Echoline, STATIC_KSPROPSETID_Echoline);
#endif

typedef enum
{
    KSPROPERTY_ECHOLINE_COUNTERS = 1,     // GET: ECHOLINE_COUNTERS
    KSPROPERTY_ECHOLINE_LEVELS   = 2      // GET: ECHOLINE_LEVELS
} KSPROPERTY_ECHOLINE;

#define ECHOLINE_COUNTERS_VERSION 1

typedef struct _ECHOLINE_COUNTERS
{
    ULONG       Size;                   // sizeof(ECHOLINE_COUNTERS) filled by the driver
    ULONG       Version;                // ECHOLINE_COUNTERS_VERSION
    ULONGLONG   UnderrunFrames;         // capture read frames render had not provided yet
    ULONGLONG   RenderSkippedFrames;    // render frames dropped: cable not advanced in time
    ULONGLONG   BusyRejects;            // 2nd render/capture stream refused (plays/records nothing)
    ULONG       DetachedStreams;        // streams detached by a format mismatch (silence)
    ULONG       Reserved;
} ECHOLINE_COUNTERS, *PECHOLINE_COUNTERS;

#define ECHOLINE_LEVELS_VERSION   1
#define ECHOLINE_LEVELS_CHANNELS  8

typedef struct _ECHOLINE_LEVELS
{
    ULONG       Size;                   // sizeof(ECHOLINE_LEVELS) filled by the driver
    ULONG       Version;                // ECHOLINE_LEVELS_VERSION
    ULONG       Channels;               // channels in use (the cable's format); 0 = no meter
    ULONG       Peak[ECHOLINE_LEVELS_CHANNELS];   // 0 (silence) .. 32768 (full scale)
} ECHOLINE_LEVELS, *PECHOLINE_LEVELS;

#endif // _ECHOLINE_PROPS_H_
