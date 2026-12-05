/*++

Module Name:

    echolinenames.h

Abstract:

    Endpoint names. Windows shows an audio endpoint as "<pin name> (<device name>)":
      - <pin name> comes from the topology bridge pin's Name GUID, looked up under
        HKLM\SYSTEM\CurrentControlSet\Control\MediaCategories\{guid}\Name. Every cable
        uses the same two GUIDs, so this part is "Input" / "Output" for all cables.
      - <device name> is the devnode FriendlyName, which the driver sets to the cable's
        CableName (common.cpp, ReadCableConfig).
    So a cable named "Second" shows as "Input (Second)" and "Output (Second)".
    The driver writes the two MediaCategories entries in DriverEntry (adapter.cpp).

--*/

#ifndef _ECHOLINE_NAMES_H_
#define _ECHOLINE_NAMES_H_

// {03870c73-9f73-49a1-a6b4-9065305c5d79}  render endpoint (what apps play into)
DEFINE_GUID(ECHOLINE_PIN_NAME_INPUT,
    0x03870c73, 0x9f73, 0x49a1, 0xa6, 0xb4, 0x90, 0x65, 0x30, 0x5c, 0x5d, 0x79);
#define ECHOLINE_PIN_NAME_INPUT_KEY   L"{03870c73-9f73-49a1-a6b4-9065305c5d79}"
#define ECHOLINE_PIN_NAME_INPUT_TEXT  L"Input"

// {6a015310-1cfb-44ba-ab13-bfef9ac67a7e}  capture endpoint (what apps record from)
DEFINE_GUID(ECHOLINE_PIN_NAME_OUTPUT,
    0x6a015310, 0x1cfb, 0x44ba, 0xab, 0x13, 0xbf, 0xef, 0x9a, 0xc6, 0x7a, 0x7e);
#define ECHOLINE_PIN_NAME_OUTPUT_KEY  L"{6a015310-1cfb-44ba-ab13-bfef9ac67a7e}"
#define ECHOLINE_PIN_NAME_OUTPUT_TEXT L"Output"

#endif // _ECHOLINE_NAMES_H_
