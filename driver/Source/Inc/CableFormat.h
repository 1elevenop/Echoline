/*++

Module Name:

    CableFormat.h

Abstract:

    The audio formats a cable can have (M6), and the values derived from them.
    Pure C with no kernel calls, so tests/ring_test.c can check it in user mode.

    A cable has exactly one format, used by both of its endpoints; the driver never
    converts. Configured per cable in Device Parameters (see cable.h):
      SampleRate     44100, 48000, 96000, 192000
      BitsPerSample  16 = 16-bit PCM
                     24 = 24-bit PCM in a 32-bit container (wValidBitsPerSample 24),
                          the layout WASAPI exclusive mode and most apps use
                     32 = 32-bit IEEE float (the pin also lists a PCM data range so that
                          Windows' endpoint builder asks for a format at all; the answer and
                          every format check stay float-only, see BuildCableFormatTables)
      Channels       1 (mono), 2 (stereo), 4 (quad), 6 (5.1), 8 (7.1)

--*/

#ifndef _ECHOLINE_CABLEFORMAT_H_
#define _ECHOLINE_CABLEFORMAT_H_

#define ECHOLINE_DEFAULT_RATE             48000u
#define ECHOLINE_DEFAULT_BITS             16u
#define ECHOLINE_DEFAULT_CHANNELS         2u
#define ECHOLINE_MAX_RATE                 192000u
#define ECHOLINE_MAX_CHANNELS             8u
#define ECHOLINE_MAX_BLOCK_ALIGN          (ECHOLINE_MAX_CHANNELS * 4u)

// Speaker masks (ksmedia.h KSAUDIO_SPEAKER_*), repeated here so this header needs no kernel headers.
#define ECHOLINE_MASK_MONO                0x00000004u     // front center
#define ECHOLINE_MASK_STEREO              0x00000003u     // front left, front right
#define ECHOLINE_MASK_QUAD                0x00000033u     // FL FR BL BR
#define ECHOLINE_MASK_5POINT1             0x0000003Fu     // FL FR FC LFE BL BR
#define ECHOLINE_MASK_7POINT1             0x0000063Fu     // 5.1 + SL SR (KSAUDIO_SPEAKER_7POINT1_SURROUND)

typedef struct _ECHOLINE_FORMAT
{
    unsigned int    SampleRate;
    unsigned int    Channels;
    unsigned int    ConfigBits;         // the configured value: 16, 24 or 32 (float)
    unsigned int    ContainerBits;      // wBitsPerSample: 16 or 32
    unsigned int    ValidBits;          // wValidBitsPerSample: 16, 24 or 32
    int             IsFloat;            // 1 = IEEE float, 0 = PCM
    unsigned int    ChannelMask;
    unsigned int    BlockAlign;         // bytes per frame
    unsigned int    AvgBytesPerSec;
} ECHOLINE_FORMAT;

static __inline unsigned int EcholineFormat_ChannelMask(unsigned int Channels)
{
    switch (Channels)
    {
    case 1:  return ECHOLINE_MASK_MONO;
    case 2:  return ECHOLINE_MASK_STEREO;
    case 4:  return ECHOLINE_MASK_QUAD;
    case 6:  return ECHOLINE_MASK_5POINT1;
    case 8:  return ECHOLINE_MASK_7POINT1;
    default: return 0;
    }
}

// Fills *F for a supported (rate, bits, channels). Returns 0 on success, -1 if unsupported
// (*F is then the default 48 kHz / 16-bit / stereo format).
static __inline int EcholineFormat_Make(unsigned int Rate, unsigned int Bits, unsigned int Channels, ECHOLINE_FORMAT* F)
{
    int ok = (Rate == 44100u || Rate == 48000u || Rate == 96000u || Rate == 192000u) &&
             (Bits == 16u || Bits == 24u || Bits == 32u) &&
             EcholineFormat_ChannelMask(Channels) != 0;
    if (!ok)
    {
        Rate = ECHOLINE_DEFAULT_RATE; Bits = ECHOLINE_DEFAULT_BITS; Channels = ECHOLINE_DEFAULT_CHANNELS;
    }
    F->SampleRate     = Rate;
    F->Channels       = Channels;
    F->ConfigBits     = Bits;
    F->ContainerBits  = (Bits == 16u) ? 16u : 32u;
    F->ValidBits      = Bits;
    F->IsFloat        = (Bits == 32u);
    F->ChannelMask    = EcholineFormat_ChannelMask(Channels);
    F->BlockAlign     = Channels * F->ContainerBits / 8u;
    F->AvgBytesPerSec = Rate * F->BlockAlign;
    return ok ? 0 : -1;
}

//
// Safety margin between render and capture, in frames. M7: 2 frames at every rate.
// The stream position is floor(elapsed time x rate) at 100 ns resolution (UpdatePosition), so it
// is at most one frame ahead of the cable clock; with less margin the capture side would read
// frames render has not produced yet. tests/cable_sim_test.c (100 ns mode) passes with 1 frame at
// 44.1, 48, 96 and 192 kHz and packets down to 96 frames; 2 keeps one spare.
// (Before M7 the sample's ms-truncated math needed 1 ms + 1 frame: 49 frames at 48 kHz.)
//
static __inline unsigned int EcholineFormat_MinSafetyFrames(unsigned int Rate) { (void)Rate; return 2u; }

// Largest margin accepted: 500 ms. The ring (~1.37 s at every rate) must hold the margin plus
// the audio engine's own buffering.
static __inline unsigned int EcholineFormat_MaxSafetyFrames(unsigned int Rate) { return Rate / 2u; }

//
// Ring geometry: chunks of 64 frames; the chunk count grows with the rate so the ring always
// holds ~1.37 s (65536 frames at 48 kHz, 262144 at 192 kHz). Must be a power of two.
// Memory per cable = chunks * 64 * BlockAlign: 256 KB at 48 kHz stereo 16-bit, 8 MB at
// 192 kHz 7.1 float.
//
#define ECHOLINE_CHUNK_FRAMES             64u
static __inline unsigned int EcholineFormat_ChunkCount(unsigned int Rate)
{
    return Rate <= 48000u ? 1024u : (Rate <= 96000u ? 2048u : 4096u);
}

#endif // _ECHOLINE_CABLEFORMAT_H_
