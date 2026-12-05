/*++

Module Name:

    trace.h

Abstract:

    WPP software tracing for the Virtual Audio Cable driver.

    Provider GUID {57e62192-4086-4873-b2ae-9b602c0f6db6} (unique to this driver).
    Traced: driver load/unload, cable ring setup/teardown, stream register/unregister
    (with the glitch counters at that moment), refused and detached streams. Nothing
    is traced per timer tick or per position update.

    Capture in the VM:   tools\trace-in-vm.ps1   (logman + tracefmt with the PDB)

    Every .cpp that calls TraceEvents includes its generated "<file>.tmh" AFTER this
    header, and is listed with WppEnabled in Main.vcxproj.

--*/

#ifndef _ECHOLINE_TRACE_H_
#define _ECHOLINE_TRACE_H_

#define WPP_CONTROL_GUIDS                                                   \
    WPP_DEFINE_CONTROL_GUID(                                                \
        EcholineTraceGuid, (57e62192, 4086, 4873, b2ae, 9b602c0f6db6),        \
        WPP_DEFINE_BIT(TRACE_DRIVER)    /* 0x1: load, unload, PnP */        \
        WPP_DEFINE_BIT(TRACE_CABLE)     /* 0x2: ring, register, glitches */ \
        WPP_DEFINE_BIT(TRACE_STREAM)    /* 0x4: stream format, state */     \
        )

#define WPP_FLAG_LEVEL_LOGGER(flag, level)   WPP_LEVEL_LOGGER(flag)
#define WPP_FLAG_LEVEL_ENABLED(flag, level)  (WPP_LEVEL_ENABLED(flag) && WPP_CONTROL(WPP_BIT_ ## flag).Level >= (level))

#define WPP_LEVEL_FLAGS_LOGGER(lvl, flags)   WPP_LEVEL_LOGGER(flags)
#define WPP_LEVEL_FLAGS_ENABLED(lvl, flags)  (WPP_LEVEL_ENABLED(flags) && WPP_CONTROL(WPP_BIT_ ## flags).Level >= (lvl))

//
// This comment block is scanned by the WPP preprocessor (tracewpp).
//
// begin_wpp config
// FUNC TraceEvents(LEVEL, FLAGS, MSG, ...);
// end_wpp
//

#endif // _ECHOLINE_TRACE_H_
