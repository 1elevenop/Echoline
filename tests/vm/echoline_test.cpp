// echoline_test.exe - end-to-end loopback test for one Virtual Audio Cable.
//
// Runs INSIDE the test VM (user mode, WASAPI shared mode, like any app would).
//   1. Finds the cable's render endpoint (Input) and capture endpoint (Output).
//   2. Sets both endpoint volumes to 100 % / unmuted (restored afterwards).
//   3. Records 2 s while nothing plays          -> must be exact digital silence.
//   4. Plays a numbered test signal for N seconds while recording the other end.
//      Every frame is unique (hash of its index), so each captured frame tells
//      exactly which played frame it is: lost / repeated / corrupted frames and
//      silence gaps are counted precisely.
//   5. Records 1.5 s after playback stops       -> must be exact silence again.
//   6. Measures latency (play time of frame 0 -> capture time of frame 0).
//   7. Reads the driver's cable counters (custom KS property) before and after.
//      A stream the driver refused (2nd stream on one side) or detached (format
//      mismatch) plays/records only silence, so either counter going up = FAIL.
//
// Usage: echoline_test.exe [--seconds N] [--exclusive] [--device <instance id part>]
//                        [--render <name part>] [--capture <name part>] [--list]
//                        [--switch-default N]   (stress row 6.3: flip the default playback device
//                                                 between the cable and another device N times while
//                                                 playing, then run a 10 s loopback)
// Exit code: 0 = PASS, 1 = FAIL, 2 = could not run, 3 = --switch-default found no second device.
//
// Build (VS x64 tools prompt): cl /nologo /W4 /EHsc /O2 echoline_test.cpp

#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <initguid.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <endpointvolume.h>
#include <devicetopology.h>
#include <audiopolicy.h>
#include <functiondiscoverykeys_devpkey.h>
#include <mmsystem.h>
#include <ksmedia.h>                    // KSDATAFORMAT_SUBTYPE_PCM / _IEEE_FLOAT
#include <winioctl.h>
#include <setupapi.h>
#include <cfgmgr32.h>
#include "../../driver/Source/Inc/echolineprops.h"   // KSPROPSETID_Echoline, ECHOLINE_COUNTERS
#include <stdio.h>
#include <stdint.h>
#include <wchar.h>
#include <string>
#include <vector>
#include <unordered_map>
#include <algorithm>
#include <math.h>

#pragma comment(lib, "ole32.lib")
#pragma comment(lib, "winmm.lib")
#pragma comment(lib, "setupapi.lib")
#pragma comment(lib, "cfgmgr32.lib")
#pragma comment(lib, "advapi32.lib")

#include "../../driver/Source/Inc/CableFormat.h"   // ECHOLINE_FORMAT: the formats a cable can have
// Format of the cable under test, read from its Device Parameters (ReadCableFormat).
static ECHOLINE_FORMAT g_fmt;
#define RATE (g_fmt.SampleRate)
#define CH   ((UINT16)g_fmt.Channels)

#define CHECK_HR(expr, what) do { HRESULT _hr = (expr); if (FAILED(_hr)) { \
    fwprintf(stderr, L"ERROR: %s failed (0x%08lX)\n", what, (unsigned long)_hr); return false; } } while (0)

template <class T> static void SafeRelease(T*& p) { if (p) { p->Release(); p = nullptr; } }

// ---------------------------------------------------------------- test signal
static uint64_t SplitMix(uint64_t x)
{
    x += 0x9E3779B97F4A7C15ULL;
    x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9ULL;
    x = (x ^ (x >> 27)) * 0x94D049BB133111EBULL;
    return x ^ (x >> 31);
}
// Keep the test signal at about -12 dBFS (|s| <= 8191). A full-scale signal makes the
// Windows audio engine's output limiter engage (seen as -0.6 dB, 31-frame look-ahead,
// r = 0.979 on two different cables), which is engine behaviour, not the cable's.
static int16_t SafeSample(uint16_t v)
{
    int16_t s = (int16_t)((int)(v % 16383u) - 8191);
    if (s == 0) s = 1;               // never 0, so a real frame is never mistaken for silence
    return s;
}
// Sample k of frame n as a 16-bit value: random, about -12 dBFS, never 0.
static int16_t Sample16(uint64_t n, unsigned k) { return SafeSample((uint16_t)SplitMix(n * 8 + k)); }

// Frame n of the test signal in the cable's device format (16-bit PCM, 24-bit PCM in a 32-bit
// container, or 32-bit float). Every sample is non-zero, so a real frame never looks like silence.
static void DeviceFrame(uint64_t n, BYTE* dst)
{
    for (unsigned k = 0; k < CH; k++)
    {
        int16_t s = Sample16(n, k);
        if (g_fmt.IsFloat)                ((float*)dst)[k] = (float)s / 32768.0f;
        else if (g_fmt.ContainerBits == 32) ((int32_t*)dst)[k] = (int32_t)((uint32_t)(uint16_t)s << 16 | (uint32_t)(SplitMix(n * 8 + k) >> 40 & 0xFF00));
        else                              ((int16_t*)dst)[k] = s;
    }
}

// 64-bit key of one frame's device-format bytes; 0 means an all-zero (silent) frame.
static uint64_t FrameKey(const BYTE* p)
{
    uint64_t h = 1469598103934665603ULL; bool any = false;
    for (unsigned i = 0; i < g_fmt.BlockAlign; i++) { h = (h ^ p[i]) * 1099511628211ULL; any |= p[i] != 0; }
    return any ? (h | 1) : 0;
}
static uint64_t SeqKey(uint64_t n) { BYTE b[ECHOLINE_MAX_BLOCK_ALIGN]; DeviceFrame(n, b); return FrameKey(b); }

// Captured float sample -> 16-bit value. Exact for values that started as k/32768.
static int16_t FloatTo16(float x)
{
    double v = (double)x * 32768.0;
    v = v < 0 ? v - 0.5 : v + 0.5;           // round half away from zero
    if (v > 32767.0) v = 32767.0;
    if (v < -32768.0) v = -32768.0;
    return (int16_t)v;
}
// ---------------------------------------------------------------- devices
struct Endpoint
{
    IMMDevice* dev = nullptr;
    std::wstring name;
    std::wstring adapter;            // PnP instance ID of the cable device that owns this endpoint
};

static std::wstring DeviceName(IMMDevice* dev)
{
    std::wstring name = L"?";
    IPropertyStore* ps = nullptr;
    if (SUCCEEDED(dev->OpenPropertyStore(STGM_READ, &ps)))
    {
        PROPVARIANT v; PropVariantInit(&v);
        if (SUCCEEDED(ps->GetValue(PKEY_Device_FriendlyName, &v)) && v.vt == VT_LPWSTR) name = v.pwszVal;
        PropVariantClear(&v);
        ps->Release();
    }
    return name;
}

static bool ContainsI(const std::wstring& hay, const std::wstring& needle)
{
    if (needle.empty()) return true;
    std::wstring a = hay, b = needle;
    for (auto& c : a) c = towlower(c);
    for (auto& c : b) c = towlower(c);
    return a.find(b) != std::wstring::npos;
}

// PnP instance ID of the device (adapter) behind an endpoint, e.g. ROOT\MEDIA\0000.
// Endpoint -> its connector -> the KS filter it is wired to; that filter's device ID is an
// interface path like "\\?\root#media#0000#{guid}\wave". Empty if it cannot be read.
static std::wstring AdapterId(IMMDevice* dev)
{
    std::wstring id;
    IDeviceTopology* topo = nullptr; IConnector* conn = nullptr; IConnector* other = nullptr;
    IPart* part = nullptr; IDeviceTopology* filter = nullptr; LPWSTR raw = nullptr;
    if (SUCCEEDED(dev->Activate(__uuidof(IDeviceTopology), CLSCTX_ALL, nullptr, (void**)&topo)) &&
        SUCCEEDED(topo->GetConnector(0, &conn)) &&
        SUCCEEDED(conn->GetConnectedTo(&other)) &&
        SUCCEEDED(other->QueryInterface(__uuidof(IPart), (void**)&part)) &&
        SUCCEEDED(part->GetTopologyObject(&filter)) &&
        SUCCEEDED(filter->GetDeviceId(&raw)) && raw)
    {
        std::wstring s = raw;
        size_t a = s.find(L"\\\\?\\");
        if (a != std::wstring::npos)
        {
            a += 4;
            size_t b = s.find(L"#{", a);
            id = s.substr(a, b == std::wstring::npos ? std::wstring::npos : b - a);
            for (auto& c : id) c = (c == L'#') ? L'\\' : towupper(c);
        }
        CoTaskMemFree(raw);
    }
    SafeRelease(filter); SafeRelease(part); SafeRelease(other); SafeRelease(conn); SafeRelease(topo);
    return id;
}

// ---------------------------------------------------------------- driver counters
// KSCATEGORY_AUDIO (ksmedia.h), defined here so <ks.h> is not needed.
DEFINE_GUID(VCT_KSCATEGORY_AUDIO, 0x6994AD04L, 0x93EF, 0x11D0, 0xA3, 0xCC, 0x00, 0xA0, 0xC9, 0x22, 0x31, 0x96);
#ifndef IOCTL_KS_PROPERTY
#define IOCTL_KS_PROPERTY CTL_CODE(0x0000002f /*FILE_DEVICE_KS*/, 0x000, METHOD_NEITHER, FILE_ANY_ACCESS)
#endif

// One KSPROPERTY GET on an open KS filter handle.
static bool KsGetCounters(HANDLE h, ECHOLINE_COUNTERS& out)
{
    struct { GUID Set; ULONG Id; ULONG Flags; } prop = { KSPROPSETID_Echoline, KSPROPERTY_ECHOLINE_COUNTERS, 1 /*KSPROPERTY_TYPE_GET*/ };
    OVERLAPPED ov = {};
    ov.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!ov.hEvent) return false;
    DWORD got = 0;
    BOOL ok = DeviceIoControl(h, IOCTL_KS_PROPERTY, &prop, sizeof(prop), &out, sizeof(out), &got, &ov);
    if (!ok && GetLastError() == ERROR_IO_PENDING) ok = GetOverlappedResult(h, &ov, &got, TRUE);
    CloseHandle(ov.hEvent);
    return ok && got >= sizeof(out) && out.Version >= ECHOLINE_COUNTERS_VERSION;
}

// Counters of the cable device `adapter` (PnP instance ID from AdapterId). Tries each audio
// filter of that device; only its wave filters answer. False = driver too old or no access.
static bool ReadCableCounters(const std::wstring& adapter, ECHOLINE_COUNTERS& out)
{
    if (adapter.empty()) return false;
    HDEVINFO set = SetupDiGetClassDevsW(&VCT_KSCATEGORY_AUDIO, adapter.c_str(), nullptr, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
    if (set == INVALID_HANDLE_VALUE) return false;
    bool done = false;
    SP_DEVICE_INTERFACE_DATA ifd = {};
    ifd.cbSize = sizeof(ifd);
    for (DWORD i = 0; !done && SetupDiEnumDeviceInterfaces(set, nullptr, &VCT_KSCATEGORY_AUDIO, i, &ifd); i++)
    {
        DWORD need = 0;
        SetupDiGetDeviceInterfaceDetailW(set, &ifd, nullptr, 0, &need, nullptr);
        if (need < sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_W)) continue;
        std::vector<BYTE> buf(need);
        auto* det = reinterpret_cast<SP_DEVICE_INTERFACE_DETAIL_DATA_W*>(buf.data());
        det->cbSize = sizeof(*det);
        if (!SetupDiGetDeviceInterfaceDetailW(set, &ifd, det, need, nullptr, nullptr)) continue;
        HANDLE h = CreateFileW(det->DevicePath, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                               nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED, nullptr);
        if (h == INVALID_HANDLE_VALUE) continue;
        ECHOLINE_COUNTERS c = {};
        if (KsGetCounters(h, c)) { out = c; done = true; }
        CloseHandle(h);
    }
    SetupDiDestroyDeviceInfoList(set);
    return done;
}

// Counter changes during the test. fault = a stream played or recorded only silence.
struct CableDelta
{
    bool known = false;
    unsigned long long busy = 0, detached = 0, underrun = 0, skipped = 0;
    bool Fault() const { return busy != 0 || detached != 0; }
    void Print() const
    {
        if (!known)
        {
            wprintf(L"Driver cable counters         : not read (old driver or no access) - refused/detached streams NOT checked\n");
            return;
        }
        wprintf(L"Driver: streams refused (busy): %llu%s\n", busy,
                busy ? L"  FAIL - another stream already owned that side of the cable; this one got only silence" : L"");
        wprintf(L"Driver: streams detached      : %llu%s\n", detached,
                detached ? L"  FAIL - a stream's format did not match the cable's format; it got only silence" : L"");
        wprintf(L"Driver: capture underrun      : %llu frames (info)\n", underrun);
        wprintf(L"Driver: render frames skipped : %llu frames (info)\n", skipped);
    }
};

// True if the devnode with this instance ID is a Virtual Audio Cable (hardware ID ROOT\VirtualAudioCable).
// Endpoint names follow each cable's CableName, so the hardware ID is what identifies a cable.
static bool IsCableDevice(const std::wstring& instanceId)
{
    if (instanceId.empty()) return false;
    DEVINST dn = 0;
    if (CM_Locate_DevNodeW(&dn, (DEVINSTID_W)instanceId.c_str(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS) return false;
    wchar_t buf[512] = {}; ULONG len = sizeof(buf) - 2 * sizeof(wchar_t);
    if (CM_Get_DevNode_Registry_PropertyW(dn, CM_DRP_HARDWAREID, nullptr, buf, &len, 0) != CR_SUCCESS) return false;
    for (const wchar_t* p = buf; *p; p += wcslen(p) + 1)
        if (_wcsicmp(p, L"ROOT\\VirtualAudioCable") == 0) return true;
    return false;
}

// All active endpoints of one direction whose name contains `match`; with cableOnly, only
// endpoints that belong to a cable device.
static bool FindEndpoints(IMMDeviceEnumerator* en, EDataFlow flow, const std::wstring& match, std::vector<Endpoint>& out, bool list, bool cableOnly = true)
{
    IMMDeviceCollection* col = nullptr;
    CHECK_HR(en->EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE, &col), L"EnumAudioEndpoints");
    UINT n = 0; col->GetCount(&n);
    for (UINT i = 0; i < n; i++)
    {
        IMMDevice* d = nullptr;
        if (FAILED(col->Item(i, &d))) continue;
        std::wstring nm = DeviceName(d);
        std::wstring ad = AdapterId(d);
        if (list) wprintf(L"  %s: %s  [%s]\n", flow == eRender ? L"playback " : L"recording", nm.c_str(), ad.empty() ? L"?" : ad.c_str());
        if (ContainsI(nm, match) && (!cableOnly || IsCableDevice(ad))) { Endpoint e; e.dev = d; e.name = nm; e.adapter = ad; out.push_back(e); }
        else d->Release();
    }
    col->Release();
    return !out.empty();
}
static void ReleaseAll(std::vector<Endpoint>& v) { for (auto& e : v) SafeRelease(e.dev); v.clear(); }

// ---------------------------------------------------------------- volume (100 %, unmuted; restore later)
struct VolumeGuard
{
    IAudioEndpointVolume* vol = nullptr;
    float oldLevel = 1.0f;
    BOOL oldMute = FALSE;
    bool Set(IMMDevice* dev)
    {
        if (FAILED(dev->Activate(__uuidof(IAudioEndpointVolume), CLSCTX_ALL, nullptr, (void**)&vol))) return false;
        vol->GetMasterVolumeLevelScalar(&oldLevel);
        vol->GetMute(&oldMute);
        vol->SetMasterVolumeLevelScalar(1.0f, nullptr);
        vol->SetMute(FALSE, nullptr);
        return true;
    }
    ~VolumeGuard()
    {
        if (vol) { vol->SetMasterVolumeLevelScalar(oldLevel, nullptr); vol->SetMute(oldMute, nullptr); vol->Release(); }
    }
};

// ---------------------------------------------------------------- streams
struct Stream
{
    IAudioClient* client = nullptr;
    IAudioRenderClient* render = nullptr;
    IAudioCaptureClient* capture = nullptr;
    IAudioClock* clock = nullptr;
    UINT32 bufferFrames = 0;
    bool raw = false;                // exclusive mode: frames in the device format, no engine in between
    HANDLE event = nullptr;          // --period-ms: event-driven, one period per event
    ~Stream() { SafeRelease(render); SafeRelease(capture); SafeRelease(clock); SafeRelease(client); if (event) CloseHandle(event); }
};

// --exclusive: open both endpoints in WASAPI exclusive mode with the cable's own format
// (from its Device Parameters). The Windows mixer, its effects, limiter and float conversion are
// all bypassed, so whatever differs between played and recorded frames is the driver's.
static bool g_exclusive = false;
// --device <instance id part>: test only the cable whose device instance ID contains this
// (e.g. ROOT\MEDIA\0001), for machines with several cables.
static std::wstring g_deviceMatch;
static bool g_syncFormat = false;     // --sync-format (see SyncDeviceFormat)
// --period-ms X (with --exclusive): event-driven streams with an X ms device period, like a
// low-latency app. Without it the streams use 100/200 ms buffers and the default 10 ms period.
static double g_periodMs = 0;

static bool OpenExclusive(IMMDevice* dev, bool isRender, Stream& s)
{
    WAVEFORMATEXTENSIBLE wfx = {};
    wfx.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
    wfx.Format.nChannels = CH;
    wfx.Format.nSamplesPerSec = RATE;
    wfx.Format.wBitsPerSample = (WORD)g_fmt.ContainerBits;
    wfx.Format.nBlockAlign = (WORD)g_fmt.BlockAlign;
    wfx.Format.nAvgBytesPerSec = g_fmt.AvgBytesPerSec;
    wfx.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
    wfx.Samples.wValidBitsPerSample = (WORD)g_fmt.ValidBits;
    wfx.dwChannelMask = g_fmt.ChannelMask;
    wfx.SubFormat = g_fmt.IsFloat ? KSDATAFORMAT_SUBTYPE_IEEE_FLOAT : KSDATAFORMAT_SUBTYPE_PCM;
    WAVEFORMATEX& wf = wfx.Format;
    const bool ev = g_periodMs > 0;
    REFERENCE_TIME dur = ev ? (REFERENCE_TIME)(g_periodMs * 10000.0 + 0.5) : (isRender ? 1000000 : 2000000);
    if (ev)
    {
        REFERENCE_TIME def = 0, minimum = 0;
        if (SUCCEEDED(s.client->GetDevicePeriod(&def, &minimum)) && dur < minimum) dur = minimum;
    }
    const DWORD flags = ev ? AUDCLNT_STREAMFLAGS_EVENTCALLBACK : 0;
    HRESULT hr = s.client->Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, flags, dur, ev ? dur : 0, &wf, nullptr);
    if (hr == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED)
    {
        UINT32 n = 0;
        CHECK_HR(s.client->GetBufferSize(&n), L"GetBufferSize (align)");
        dur = (REFERENCE_TIME)(10000000.0 * n / RATE + 0.5);
        SafeRelease(s.client);
        CHECK_HR(dev->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, (void**)&s.client), L"Activate IAudioClient (align)");
        hr = s.client->Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, flags, dur, ev ? dur : 0, &wf, nullptr);
    }
    if (SUCCEEDED(hr) && ev)
    {
        s.event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        CHECK_HR(s.event ? s.client->SetEventHandle(s.event) : E_OUTOFMEMORY, L"SetEventHandle");
    }
    if (hr == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED)
        fwprintf(stderr, L"ERROR: exclusive mode is turned off for this device (mmsys.cpl > Properties > Advanced > "
                         L"\"Allow applications to take exclusive control\").\n");
    if (hr == AUDCLNT_E_DEVICE_IN_USE)
        fwprintf(stderr, L"ERROR: another program is using the device, so exclusive mode is not available.\n");
    CHECK_HR(hr, L"IAudioClient::Initialize (exclusive, the cable's format)");
    s.raw = true;
    return true;
}

static bool OpenStream(IMMDevice* dev, bool isRender, Stream& s)
{
    CHECK_HR(dev->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, (void**)&s.client), L"Activate IAudioClient");
    if (g_exclusive)
    {
        if (!OpenExclusive(dev, isRender, s)) return false;
        CHECK_HR(s.client->GetBufferSize(&s.bufferFrames), L"GetBufferSize");
        if (isRender) CHECK_HR(s.client->GetService(__uuidof(IAudioRenderClient), (void**)&s.render), L"GetService(render)");
        else          CHECK_HR(s.client->GetService(__uuidof(IAudioCaptureClient), (void**)&s.capture), L"GetService(capture)");
        CHECK_HR(s.client->GetService(__uuidof(IAudioClock), (void**)&s.clock), L"GetService(clock)");
        return true;
    }
    // Use the engine's own mix format (32-bit float). Asking for 16-bit PCM with
    // AUTOCONVERTPCM inserts a resampler filter even at 48 -> 48 kHz, which smooths and
    // delays the signal (seen as r=0.979, -0.6 dB, 31-frame lag on two different cables).
    // Float k/32768 values pass the engine's float <-> 16-bit device conversion exactly.
    WAVEFORMATEX* mix = nullptr;
    CHECK_HR(s.client->GetMixFormat(&mix), L"GetMixFormat");
    bool isFloat = mix->wFormatTag == WAVE_FORMAT_IEEE_FLOAT ||
                   (mix->wFormatTag == WAVE_FORMAT_EXTENSIBLE &&
                    ((WAVEFORMATEXTENSIBLE*)mix)->SubFormat.Data1 == WAVE_FORMAT_IEEE_FLOAT);
    if (g_fmt.ContainerBits != 16 || g_fmt.IsFloat)
    {
        fwprintf(stderr, L"ERROR: shared mode is only bit-exact for 16-bit cables; use --exclusive for %u-bit.\n", g_fmt.ConfigBits);
        CoTaskMemFree(mix);
        return false;
    }
    if (!isFloat || mix->wBitsPerSample != 32 || mix->nSamplesPerSec != RATE || mix->nChannels != CH)
    {
        fwprintf(stderr, L"ERROR: engine mix format is not %u Hz 32-bit float %u ch (%lu Hz, %u-bit, %u ch)\n",
                 RATE, (unsigned)CH, mix->nSamplesPerSec, mix->wBitsPerSample, mix->nChannels);
        CoTaskMemFree(mix);
        return false;
    }
    HRESULT hr;
    if (g_periodMs > 0)
    {
        // --period-ms in shared mode: a low-latency app (IAudioClient3) asking the audio engine
        // for a small engine period, event-driven.
        IAudioClient3* c3 = nullptr;
        CHECK_HR(s.client->QueryInterface(__uuidof(IAudioClient3), (void**)&c3), L"IAudioClient3");
        UINT32 def = 0, fund = 0, minP = 0, maxP = 0;
        hr = c3->GetSharedModeEnginePeriod(mix, &def, &fund, &minP, &maxP);
        if (SUCCEEDED(hr))
        {
            UINT32 want = (UINT32)(g_periodMs * RATE / 1000.0 + 0.5);
            if (fund) want = (want + fund / 2) / fund * fund;
            UINT32 period = want < minP ? minP : (want > maxP ? maxP : want);
            wprintf(L"%s shared engine period: %u frames (%.2f ms; min %u, default %u)\n",
                    isRender ? L"Playback " : L"Recording", period, period * 1000.0 / RATE, minP, def);
            hr = c3->InitializeSharedAudioStream(AUDCLNT_STREAMFLAGS_EVENTCALLBACK, period, mix, nullptr);
        }
        SafeRelease(c3);
        if (SUCCEEDED(hr))
        {
            s.event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
            if (!s.event) hr = E_OUTOFMEMORY;
            else hr = s.client->SetEventHandle(s.event);
        }
    }
    else
    {
        REFERENCE_TIME dur = isRender ? 1000000 : 2000000;   // 100 ms render buffer, 200 ms capture
        hr = s.client->Initialize(AUDCLNT_SHAREMODE_SHARED, 0, dur, 0, mix, nullptr);
    }
    CoTaskMemFree(mix);
    CHECK_HR(hr, L"IAudioClient::Initialize");
    CHECK_HR(s.client->GetBufferSize(&s.bufferFrames), L"GetBufferSize");
    if (isRender) CHECK_HR(s.client->GetService(__uuidof(IAudioRenderClient), (void**)&s.render), L"GetService(render)");
    else          CHECK_HR(s.client->GetService(__uuidof(IAudioCaptureClient), (void**)&s.capture), L"GetService(capture)");
    CHECK_HR(s.client->GetService(__uuidof(IAudioClock), (void**)&s.clock), L"GetService(clock)");
    return true;
}

// ---------------------------------------------------------------- capture bookkeeping
struct Packet { size_t firstIndex; UINT64 qpc100ns; };

struct Capture
{
    std::vector<uint64_t> frames;         // FrameKey of each captured frame
    std::vector<BYTE> head;               // device-format bytes of the first frames, for Diagnose (shared mode: all frames)
    std::vector<Packet> packets;
    unsigned discontinuities = 0;
    unsigned packetsSeen = 0;

    bool Drain(Stream& s)
    {
        for (;;)
        {
            UINT32 next = 0;
            CHECK_HR(s.capture->GetNextPacketSize(&next), L"GetNextPacketSize");
            if (next == 0) return true;
            BYTE* data = nullptr; UINT32 n = 0; DWORD fl = 0; UINT64 devPos = 0, qpc = 0;
            CHECK_HR(s.capture->GetBuffer(&data, &n, &fl, &devPos, &qpc), L"Capture GetBuffer");
            if ((fl & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY) && packetsSeen > 0) discontinuities++;
            packetsSeen++;
            packets.push_back({ frames.size(), qpc });
            const float* src = (const float*)data;
            BYTE fb[ECHOLINE_MAX_BLOCK_ALIGN];
            for (UINT32 i = 0; i < n; i++)
            {
                const BYTE* p = fb;
                if (fl & AUDCLNT_BUFFERFLAGS_SILENT) memset(fb, 0, g_fmt.BlockAlign);
                else if (s.raw) p = data + (size_t)i * g_fmt.BlockAlign;
                else for (unsigned k = 0; k < CH; k++) ((int16_t*)fb)[k] = FloatTo16(src[(size_t)i * CH + k]);   // shared: 16-bit cables only
                frames.push_back(FrameKey(p));
                if (!s.raw || head.size() < (size_t)8 * RATE * g_fmt.BlockAlign) head.insert(head.end(), p, p + g_fmt.BlockAlign);
            }
            CHECK_HR(s.capture->ReleaseBuffer(n), L"Capture ReleaseBuffer");
        }
    }
    double FrameTime100ns(size_t idx) const   // capture time of frame idx (from packet QPC)
    {
        for (size_t p = packets.size(); p-- > 0;)
            if (packets[p].firstIndex <= idx) return (double)packets[p].qpc100ns + (double)(idx - packets[p].firstIndex) * 1e7 / RATE;
        return 0;
    }
};

// ---------------------------------------------------------------- diagnostics
static void PrintFormat(const wchar_t* label, const WAVEFORMATEX* w)
{
    if (!w) { wprintf(L"  %-28s: unknown\n", label); return; }
    const wchar_t* kind = L"PCM";
    if (w->wFormatTag == WAVE_FORMAT_IEEE_FLOAT) kind = L"float";
    if (w->wFormatTag == WAVE_FORMAT_EXTENSIBLE && w->cbSize >= 22)
    {
        const WAVEFORMATEXTENSIBLE* x = (const WAVEFORMATEXTENSIBLE*)w;
        if (x->SubFormat.Data1 == WAVE_FORMAT_IEEE_FLOAT) kind = L"float";
    }
    wprintf(L"  %-28s: %lu Hz, %u-bit %s, %u ch\n", label, w->nSamplesPerSec, w->wBitsPerSample, kind, w->nChannels);
}

static void PrintDeviceFormats(IMMDevice* dev, const wchar_t* side)
{
    std::wstring l1 = std::wstring(side) + L" device format";
    std::wstring l2 = std::wstring(side) + L" engine mix format";
    IPropertyStore* ps = nullptr;
    if (SUCCEEDED(dev->OpenPropertyStore(STGM_READ, &ps)))
    {
        PROPVARIANT v; PropVariantInit(&v);
        if (SUCCEEDED(ps->GetValue(PKEY_AudioEngine_DeviceFormat, &v)) && v.vt == VT_BLOB)
            PrintFormat(l1.c_str(), (const WAVEFORMATEX*)v.blob.pBlobData);
        else PrintFormat(l1.c_str(), nullptr);
        PropVariantClear(&v);
        ps->Release();
    }
    IAudioClient* ac = nullptr;
    if (SUCCEEDED(dev->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, (void**)&ac)))
    {
        WAVEFORMATEX* mix = nullptr;
        if (SUCCEEDED(ac->GetMixFormat(&mix))) { PrintFormat(l2.c_str(), mix); CoTaskMemFree(mix); }
        ac->Release();
    }
}

// Lists other programs that currently have an ACTIVE audio stream on this endpoint.
// For a clean loopback test there must be none on the playback side.
static unsigned ListActiveSessions(IMMDevice* dev, const wchar_t* side)
{
    unsigned active = 0;
    IAudioSessionManager2* mgr = nullptr;
    IAudioSessionEnumerator* en = nullptr;
    if (FAILED(dev->Activate(__uuidof(IAudioSessionManager2), CLSCTX_ALL, nullptr, (void**)&mgr))) return 0;
    if (SUCCEEDED(mgr->GetSessionEnumerator(&en)))
    {
        int n = 0; en->GetCount(&n);
        for (int i = 0; i < n; i++)
        {
            IAudioSessionControl* sc = nullptr; IAudioSessionControl2* sc2 = nullptr;
            if (FAILED(en->GetSession(i, &sc))) continue;
            AudioSessionState st = AudioSessionStateInactive;
            sc->GetState(&st);
            if (st == AudioSessionStateActive && SUCCEEDED(sc->QueryInterface(__uuidof(IAudioSessionControl2), (void**)&sc2)))
            {
                DWORD pid = 0; sc2->GetProcessId(&pid);
                wchar_t path[MAX_PATH] = L"(unknown)"; DWORD len = MAX_PATH;
                HANDLE h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
                if (h) { QueryFullProcessImageNameW(h, 0, path, &len); CloseHandle(h); }
                const wchar_t* exe = wcsrchr(path, L'\\');
                wprintf(L"  %s is in use by: %s (PID %lu)\n", side, exe ? exe + 1 : path, pid);
                active++;
                sc2->Release();
            }
            sc->Release();
        }
        en->Release();
    }
    mgr->Release();
    return active;
}

// Channel-0 sample of a device-format frame, on the 16-bit scale.
static double Sample0(const BYTE* p)
{
    if (g_fmt.IsFloat) return *(const float*)p * 32768.0;
    if (g_fmt.ContainerBits == 32) return (double)(*(const int32_t*)p) / 65536.0;
    return *(const int16_t*)p;
}

// The recording is not a bit-exact copy. Say how it differs: first frames, and the best
// normalized correlation of channel 0 against the signal (same audio but altered volume or
// format gives r close to 1; resampled or unrelated audio gives r near 0).
// head holds the first captured frames in the device format; i0 indexes into it.
static void Diagnose(const std::vector<BYTE>& head, size_t i0)
{
    const size_t ba = g_fmt.BlockAlign, frames = head.size() / ba;
    auto F = [&](size_t i) { return head.data() + i * ba; };
    size_t loud = i0;
    while (loud < frames && fabs(Sample0(F(loud))) <= 256) loud++;
    wprintf(L"\nDiagnosis:\n");
    if (loud < frames && loud > i0)
    {
        double maxNoise = 0;
        for (size_t n = i0; n < loud; n++) maxNoise = std::max(maxNoise, fabs(Sample0(F(n))));
        wprintf(L"  %zu low-level frames (max |sample| %.0f) before the signal: a noise floor is present.\n", loud - i0, maxNoise);
        i0 = loud;
    }
    wprintf(L"  first received frames (channel 0)  vs  expected start of signal:\n");
    BYTE e[ECHOLINE_MAX_BLOCK_ALIGN];
    for (int k = 0; k < 4 && i0 + k < frames; k++)
    {
        DeviceFrame((uint64_t)k, e);
        wprintf(L"    %8.1f   vs   %8.1f\n", Sample0(F(i0 + k)), Sample0(e));
    }
    const size_t M = std::min<size_t>(4800, RATE / 10);
    if (i0 + M + 4800 >= frames) return;
    double bestR = 0, bestGain = 0; int bestK = -1;
    std::vector<double> y(M + 4800);
    for (size_t n = 0; n < y.size(); n++) { DeviceFrame(n, e); y[n] = Sample0(e); }
    for (int k = 0; k < 4800; k++)
    {
        double sxy = 0, sxx = 0, syy = 0;
        for (size_t n = 0; n < M; n++)
        {
            double x = Sample0(F(i0 + n)), yy = y[(size_t)k + n];
            sxy += x * yy; sxx += x * x; syy += yy * yy;
        }
        double r = (sxx > 0 && syy > 0) ? sxy / sqrt(sxx * syy) : 0;
        if (fabs(r) > fabs(bestR)) { bestR = r; bestK = k; bestGain = sxy / syy; }
    }
    wprintf(L"  best match: signal frame %d, correlation r = %.3f, gain = %.3f (%.1f dB)\n",
            bestK, bestR, bestGain, bestGain > 0 ? 20 * log10(bestGain) : -999.0);
    if (fabs(bestR) > 0.98)      wprintf(L"  -> same audio, but its level/format was changed on the way (volume, effects, bit depth).\n");
    else if (fabs(bestR) > 0.3)  wprintf(L"  -> partly the same audio: likely resampled (rate mismatch) or processed by effects.\n");
    else                         wprintf(L"  -> not recognisably the played signal: resampled, mixed with other audio, or wrong endpoint pair.\n");
}

// ---------------------------------------------------------------- --switch-default (stress row 6.3)
// Windows has no public API to change the default device. IPolicyConfig is the
// undocumented interface the Sound control panel itself uses (stable since Windows 7).
interface DECLSPEC_UUID("f8679f50-850a-41cf-9c72-430f290290c8") IPolicyConfig : public IUnknown
{
    virtual HRESULT STDMETHODCALLTYPE GetMixFormat(PCWSTR, WAVEFORMATEX**) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetDeviceFormat(PCWSTR, INT, WAVEFORMATEX**) = 0;
    virtual HRESULT STDMETHODCALLTYPE ResetDeviceFormat(PCWSTR) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetDeviceFormat(PCWSTR, WAVEFORMATEX*, WAVEFORMATEX*) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetProcessingPeriod(PCWSTR, INT, PINT64, PINT64) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetProcessingPeriod(PCWSTR, PINT64) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetShareMode(PCWSTR, void*) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetShareMode(PCWSTR, void*) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetPropertyValue(PCWSTR, const PROPERTYKEY&, PROPVARIANT*) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetPropertyValue(PCWSTR, const PROPERTYKEY&, PROPVARIANT*) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetDefaultEndpoint(PCWSTR wszDeviceId, ERole eRole) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetEndpointVisibility(PCWSTR, INT) = 0;
};
class DECLSPEC_UUID("870af99c-171d-4f9e-af0d-e63df40c2bc9") CPolicyConfigClient;

static std::wstring DeviceId(IMMDevice* d)
{
    LPWSTR id = nullptr;
    std::wstring s;
    if (SUCCEEDED(d->GetId(&id))) { s = id; CoTaskMemFree(id); }
    return s;
}

// --sync-format: Windows caches each endpoint's device format (the format the audio engine
// opens it with in shared mode) and keeps it when the cable's format changes. This sets both
// endpoints of the cable to the cable's format, with a float mix format of the same rate and
// channels, the way the Sound control panel's "Default Format" list does.
static bool SyncDeviceFormat(IMMDevice* dev)
{
    WAVEFORMATEXTENSIBLE dev_ = {}, mix = {};
    dev_.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
    dev_.Format.nChannels = CH;
    dev_.Format.nSamplesPerSec = RATE;
    dev_.Format.wBitsPerSample = (WORD)g_fmt.ContainerBits;
    dev_.Format.nBlockAlign = (WORD)g_fmt.BlockAlign;
    dev_.Format.nAvgBytesPerSec = g_fmt.AvgBytesPerSec;
    dev_.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
    dev_.Samples.wValidBitsPerSample = (WORD)g_fmt.ValidBits;
    dev_.dwChannelMask = g_fmt.ChannelMask;
    dev_.SubFormat = g_fmt.IsFloat ? KSDATAFORMAT_SUBTYPE_IEEE_FLOAT : KSDATAFORMAT_SUBTYPE_PCM;
    mix = dev_;
    mix.Format.wBitsPerSample = 32;
    mix.Format.nBlockAlign = (WORD)(CH * 4);
    mix.Format.nAvgBytesPerSec = RATE * CH * 4;
    mix.Samples.wValidBitsPerSample = 32;
    mix.SubFormat = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    IPolicyConfig* pc = nullptr;
    CHECK_HR(CoCreateInstance(__uuidof(CPolicyConfigClient), nullptr, CLSCTX_ALL, __uuidof(IPolicyConfig), (void**)&pc), L"policy config");
    HRESULT hr = pc->SetDeviceFormat(DeviceId(dev).c_str(), &dev_.Format, &mix.Format);
    pc->Release();
    CHECK_HR(hr, L"SetDeviceFormat");
    return true;
}

static bool SetDefaultAll(IPolicyConfig* pc, const std::wstring& id)
{
    for (ERole r : { eConsole, eMultimedia, eCommunications })
        CHECK_HR(pc->SetDefaultEndpoint(id.c_str(), r), L"SetDefaultEndpoint");
    return true;
}

// Like a media player that follows the default device: open the CURRENT default, play a
// tone for `ms`, then drop the stream without Stop() (as an app does when the default
// moves away under it).
static bool PlayOnDefault(IMMDeviceEnumerator* en, DWORD ms, std::wstring& playedOn)
{
    IMMDevice* d = nullptr;
    CHECK_HR(en->GetDefaultAudioEndpoint(eRender, eConsole, &d), L"GetDefaultAudioEndpoint");
    playedOn = DeviceName(d);
    // Any device's own mix format (32-bit float), like a media player; not the cable checks in OpenStream.
    Stream s;
    WAVEFORMATEX* mix = nullptr;
    HRESULT hr = d->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, (void**)&s.client);
    d->Release();
    if (SUCCEEDED(hr)) hr = s.client->GetMixFormat(&mix);
    if (SUCCEEDED(hr)) hr = s.client->Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1000000, 0, mix, nullptr);
    const UINT32 mixCh = mix ? mix->nChannels : 2, mixRate = mix ? mix->nSamplesPerSec : 48000;
    if (mix) CoTaskMemFree(mix);
    if (SUCCEEDED(hr)) hr = s.client->GetBufferSize(&s.bufferFrames);
    if (SUCCEEDED(hr)) hr = s.client->GetService(__uuidof(IAudioRenderClient), (void**)&s.render);
    CHECK_HR(hr, L"open the default playback device");
    uint64_t n = 0;
    auto Feed = [&]() -> bool {
        UINT32 pad = 0;
        CHECK_HR(s.client->GetCurrentPadding(&pad), L"GetCurrentPadding");
        UINT32 room = s.bufferFrames - pad;
        if (!room) return true;
        BYTE* buf = nullptr;
        CHECK_HR(s.render->GetBuffer(room, &buf), L"Render GetBuffer");
        float* f = (float*)buf;
        for (UINT32 i = 0; i < room; i++, n++)
            for (UINT32 k = 0; k < mixCh; k++) f[(size_t)i * mixCh + k] = 0.25f * (float)sin(2 * 3.14159265 * 440.0 * (double)n / mixRate);
        CHECK_HR(s.render->ReleaseBuffer(room, 0), L"Render ReleaseBuffer");
        return true;
    };
    if (!Feed()) return false;
    CHECK_HR(s.client->Start(), L"render Start");
    DWORD t0 = GetTickCount();
    while (GetTickCount() - t0 < ms) { if (!Feed()) return false; Sleep(5); }
    return true;   // ~Stream releases the client while it is still running
}

// Returns 0 = PASS, 1 = FAIL, 2 = could not run, 3 = no second playback device to switch to.
static int RunSwitchDefault(int cycles, const std::wstring& cableMatch)
{
    IMMDeviceEnumerator* en = nullptr;
    if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, __uuidof(IMMDeviceEnumerator), (void**)&en)))
    { fwprintf(stderr, L"ERROR: cannot create MMDeviceEnumerator\n"); return 2; }
    std::vector<Endpoint> all;
    FindEndpoints(en, eRender, L"", all, false, false);   // every active playback endpoint
    std::wstring cableId, otherId, cableName, otherName, adapterId;
    for (auto& e : all)
    {
        if (IsCableDevice(e.adapter) && ContainsI(e.name, cableMatch) && (g_deviceMatch.empty() || ContainsI(e.adapter, g_deviceMatch))) { if (cableId.empty()) { cableId = DeviceId(e.dev); cableName = e.name; adapterId = e.adapter; } }
        else if (otherId.empty() && (g_deviceMatch.empty() ? !IsCableDevice(e.adapter) : !ContainsI(e.adapter, g_deviceMatch)))
        { otherId = DeviceId(e.dev); otherName = e.name; }   // any other device; with --device, another cable counts too
    }
    ReleaseAll(all);
    if (cableId.empty()) { fwprintf(stderr, L"ERROR: cable playback endpoint not found. Try --list.\n"); en->Release(); return 2; }
    if (otherId.empty())
    {
        wprintf(L"No second playback device is active, so there is no other default to switch to.\n"
                L"Open the VM in an enhanced session (VMConnect), which adds 'Remote Audio', and run this\n"
                L"from a command prompt in the VM window.\n");
        en->Release();
        return 3;
    }
    IMMDevice* def = nullptr;
    std::wstring originalId;
    if (SUCCEEDED(en->GetDefaultAudioEndpoint(eRender, eConsole, &def))) { originalId = DeviceId(def); def->Release(); }

    IPolicyConfig* pc = nullptr;
    if (FAILED(CoCreateInstance(__uuidof(CPolicyConfigClient), nullptr, CLSCTX_ALL, __uuidof(IPolicyConfig), (void**)&pc)))
    { fwprintf(stderr, L"ERROR: cannot create the policy config object\n"); en->Release(); return 2; }

    ECHOLINE_COUNTERS before = {}, after = {};
    const bool haveCounters = ReadCableCounters(adapterId, before);
    wprintf(L"Switching the default playback device %d times while playing:\n  cable: %s\n  other: %s\n",
            cycles, cableName.c_str(), otherName.c_str());
    int rc = 0;
    for (int i = 0; i < cycles && rc == 0; i++)
    {
        std::wstring on1, on2;
        if (!SetDefaultAll(pc, cableId) || !PlayOnDefault(en, 1500, on1) ||
            !SetDefaultAll(pc, otherId) || !PlayOnDefault(en, 1500, on2)) { rc = 2; break; }
        bool ok = on1 == cableName && on2 == otherName;
        wprintf(L"  cycle %d: played on '%s', then on '%s'  %s\n", i + 1, on1.c_str(), on2.c_str(), ok ? L"ok" : L"WRONG DEVICE");
        if (!ok) rc = 1;
    }
    SetDefaultAll(pc, originalId.empty() ? cableId : originalId);
    pc->Release();
    en->Release();
    if (rc == 2) return 2;

    if (haveCounters && ReadCableCounters(adapterId, after))
    {
        unsigned long long busy = (unsigned long long)(after.BusyRejects - before.BusyRejects);
        unsigned long long detached = (unsigned long long)(after.DetachedStreams - before.DetachedStreams);
        wprintf(L"Driver: streams refused (busy): %llu\nDriver: streams detached      : %llu\n", busy, detached);
        if (busy || detached) rc = 1;
    }
    else wprintf(L"warning: cannot read the driver's cable counters.\n");
    wprintf(L"Switching: %s\n\nDefault restored. Checking the cable still carries audio bit-exact:\n\n", rc ? L"FAIL" : L"ok");
    return rc;
}

// Reads the cable's format from its devnode's Device Parameters, with the driver's rules
// (CableFormat.h): missing values take their defaults, an unsupported mix means the default.
static void ReadCableFormat(const std::wstring& instanceId)
{
    DWORD rate = ECHOLINE_DEFAULT_RATE, bits = ECHOLINE_DEFAULT_BITS, ch = ECHOLINE_DEFAULT_CHANNELS;
    std::wstring key = L"SYSTEM\\CurrentControlSet\\Enum\\" + instanceId + L"\\Device Parameters";
    auto Get = [&](const wchar_t* name, DWORD& v) {
        DWORD x = 0, size = sizeof(x);
        if (RegGetValueW(HKEY_LOCAL_MACHINE, key.c_str(), name, RRF_RT_REG_DWORD, nullptr, &x, &size) == ERROR_SUCCESS) v = x;
    };
    if (!instanceId.empty()) { Get(L"SampleRate", rate); Get(L"BitsPerSample", bits); Get(L"Channels", ch); }
    if (EcholineFormat_Make(rate, bits, ch, &g_fmt) != 0)
        wprintf(L"warning: the cable's configured format (%lu Hz %lu-bit %lu ch) is not supported; the driver uses 48000 Hz 16-bit 2 ch\n", rate, bits, ch);
}

// --engine-periods: the shared-mode engine periods Windows offers for the cable's endpoints
// (IAudioClient3::GetSharedModeEnginePeriod). With the driver's packet size constraints
// (DEVPKEY_KsAudio_PacketSize_Constraints2) the minimum drops below the default 10 ms.
// A query only, so it works from a remote session.
static int EnginePeriods()
{
    IMMDeviceEnumerator* en = nullptr;
    if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, __uuidof(IMMDeviceEnumerator), (void**)&en))) return 2;
    int rc = 0;
    for (EDataFlow flow : { eRender, eCapture })
    {
        std::vector<Endpoint> eps;
        FindEndpoints(en, flow, L"", eps, false);
        for (auto& e : eps)
        {
            if (!g_deviceMatch.empty() && !ContainsI(e.adapter, g_deviceMatch)) continue;
            IAudioClient3* c3 = nullptr;
            WAVEFORMATEX* mix = nullptr;
            UINT32 def = 0, fund = 0, mn = 0, mx = 0;
            HRESULT hr = e.dev->Activate(__uuidof(IAudioClient3), CLSCTX_ALL, nullptr, (void**)&c3);
            if (SUCCEEDED(hr)) hr = c3->GetMixFormat(&mix);
            if (SUCCEEDED(hr)) hr = c3->GetSharedModeEnginePeriod(mix, &def, &fund, &mn, &mx);
            if (SUCCEEDED(hr))
            {
                double r = mix->nSamplesPerSec / 1000.0;
                wprintf(L"%-24s engine periods (frames @ %lu Hz): default %u (%.2f ms), fundamental %u, min %u (%.2f ms), max %u\n",
                        e.name.c_str(), mix->nSamplesPerSec, def, def / r, fund, mn, mn / r, mx);
            }
            else { wprintf(L"%-24s GetSharedModeEnginePeriod failed (0x%08lX)\n", e.name.c_str(), (unsigned long)hr); rc = 1; }
            if (mix) CoTaskMemFree(mix);
            SafeRelease(c3);
        }
        ReleaseAll(eps);
    }
    en->Release();
    return rc;
}

// ---------------------------------------------------------------- main test
static int Run(int seconds, const std::wstring& renderMatch, const std::wstring& captureMatch, bool listOnly)
{
    IMMDeviceEnumerator* en = nullptr;
    if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, __uuidof(IMMDeviceEnumerator), (void**)&en)))
    { fwprintf(stderr, L"ERROR: cannot create MMDeviceEnumerator\n"); return 2; }

    std::vector<Endpoint> rAll, cAll;
    if (listOnly) wprintf(L"Active audio endpoints [owning device]:\n");
    bool rOk = FindEndpoints(en, eRender, renderMatch, rAll, listOnly);
    bool cOk = FindEndpoints(en, eCapture, captureMatch, cAll, listOnly);
    en->Release();
    if (!g_deviceMatch.empty())      // --device: keep only endpoints of that cable devnode
    {
        for (auto* v : { &rAll, &cAll })
        {
            std::vector<Endpoint> keep;
            for (auto& e : *v) { if (ContainsI(e.adapter, g_deviceMatch)) keep.push_back(e); else SafeRelease(e.dev); }
            *v = keep;
        }
        rOk = !rAll.empty(); cOk = !cAll.empty();
    }
    if (listOnly) { ReleaseAll(rAll); ReleaseAll(cAll); return 0; }
    if (!rOk || !cOk)
    {
        fwprintf(stderr, L"ERROR: cable endpoints not found (render match '%s': %s, capture match '%s': %s). Try --list.\n",
                 renderMatch.c_str(), rOk ? L"ok" : L"missing", captureMatch.c_str(), cOk ? L"ok" : L"missing");
        ReleaseAll(rAll); ReleaseAll(cAll);
        return 2;
    }
    // Play and record must hit the SAME cable device: two cable devices have two separate
    // rings, so a mixed pair records pure silence. With more than one cable present the
    // result would be ambiguous, so refuse to run.
    std::vector<std::wstring> adapters;
    for (auto* v : { &rAll, &cAll })
        for (auto& e : *v)
            if (std::find(adapters.begin(), adapters.end(), e.adapter) == adapters.end()) adapters.push_back(e.adapter);
    if (rAll.size() > 1 || cAll.size() > 1 || adapters.size() > 1)
    {
        fwprintf(stderr, L"ERROR: more than one cable device is present (%u playback, %u recording endpoint(s) on %u device(s)).\n"
                         L"       Remove the extra one or reboot (an uninstalled cable can stay until reboot). Try --list.\n",
                 (unsigned)rAll.size(), (unsigned)cAll.size(), (unsigned)adapters.size());
        ReleaseAll(rAll); ReleaseAll(cAll);
        return 2;
    }
    if (adapters[0].empty()) wprintf(L"warning: could not read the cable's device ID; assuming one cable.\n");
    const std::wstring adapterId = adapters[0];
    ReadCableFormat(adapterId);
    ECHOLINE_COUNTERS cBefore = {};
    const bool haveCounters = ReadCableCounters(adapterId, cBefore);
    if (!haveCounters) wprintf(L"warning: cannot read the driver's cable counters (old driver?); refused/detached streams will not be detected.\n");
    Endpoint rEp = rAll[0], cEp = cAll[0];
    rAll.clear(); cAll.clear();      // ownership moves to rEp / cEp (released at the end)
    wprintf(L"Cable device: %s\n", adapters[0].empty() ? L"?" : adapters[0].c_str());
    wprintf(L"Playback  (Input):  %s\nRecording (Output): %s\n", rEp.name.c_str(), cEp.name.c_str());
    wprintf(L"Cable format: %u Hz, %u-bit%s, %u ch (from its Device Parameters)\n", g_fmt.SampleRate, g_fmt.ConfigBits,
            g_fmt.IsFloat ? L" float" : (g_fmt.ConfigBits == 24 ? L" in 32" : L""), g_fmt.Channels);
    wprintf(L"Mode: %s\n", g_exclusive ? L"EXCLUSIVE (the cable's format straight to the driver, Windows mixer bypassed)"
                                       : L"shared (through the Windows audio engine, like normal apps)");
    wprintf(L"Windows' view of the formats (the device format must equal the cable format):\n");
    if (g_syncFormat)
    {
        bool ok = SyncDeviceFormat(rEp.dev) && SyncDeviceFormat(cEp.dev);
        Sleep(1000);     // the endpoint property store updates asynchronously
        wprintf(L"  Windows device format set to the cable format: %s\n", ok ? L"done" : L"FAILED");
    }
    PrintDeviceFormats(rEp.dev, L"Playback");
    PrintDeviceFormats(cEp.dev, L"Recording");
    unsigned others = ListActiveSessions(rEp.dev, L"Playback side") + ListActiveSessions(cEp.dev, L"Recording side");
    if (others == 0) wprintf(L"  No other programs are using the cable.\n");
    else wprintf(L"  warning: other programs are using the cable; their audio will mix into the test (playback side).\n");

    VolumeGuard rVol, cVol;
    if (!rVol.Set(rEp.dev)) wprintf(L"warning: could not set playback volume\n");
    if (!cVol.Set(cEp.dev)) wprintf(L"warning: could not set recording volume\n");

    Stream rs, cs;
    if (!OpenStream(rEp.dev, true, rs) || !OpenStream(cEp.dev, false, cs)) { rEp.dev->Release(); cEp.dev->Release(); return 2; }

    const uint64_t total = (uint64_t)seconds * RATE;
    Capture cap;
    cap.frames.reserve((size_t)(total + 6 * RATE));

    LARGE_INTEGER f; QueryPerformanceFrequency(&f);
    auto nowMs = [&]() { LARGE_INTEGER c; QueryPerformanceCounter(&c); return (double)c.QuadPart * 1000.0 / (double)f.QuadPart; };

    // ---- phase 1: idle silence (2 s, nothing playing into the cable)
    wprintf(L"\n[1/3] Recording 2 s of idle cable (must be silence)...\n");
    if (FAILED(cs.client->Start())) { fwprintf(stderr, L"ERROR: capture Start failed\n"); return 2; }
    double t0 = nowMs();
    // Between drains: wait for the next capture packet (event mode) or 2 ms.
    auto Idle = [&]() { if (cs.event) WaitForSingleObject(cs.event, 50); else Sleep(2); };
    while (nowMs() - t0 < 2000) { if (!cap.Drain(cs)) return 2; Idle(); }
    if (!cap.Drain(cs)) return 2;
    size_t idleEnd = cap.frames.size();

    // ---- phase 2: play numbered signal while recording
    wprintf(L"[2/3] Playing %d s of test signal through the cable while recording...\n", seconds);
    uint64_t written = 0;
    unsigned starved = 0;
    double renderPlay0_100ns = 0;     // when render frame 0 played (from IAudioClock)
    bool haveLatencyRef = false;
    UINT64 clockFreq = 0; rs.clock->GetFrequency(&clockFreq);

    // After the signal, play 200 ms of zeros before stopping (longer than the 100 ms render
    // buffer), like a real player ending a track. Otherwise the stream runs dry between the
    // last frame and Stop() and the device replays stale buffer content for a moment.
    const uint64_t feedTotal = total + RATE / 5;
    // Event mode (--period-ms): each render event asks for exactly one buffer (one period).
    bool renderDue = true;
    auto Feed = [&]() -> bool {
        UINT32 pad = 0;
        // Exclusive event mode takes exactly one whole buffer per event (zeros past the end of
        // the signal); shared event mode (IAudioClient3) fills what the padding leaves free.
        const bool wholeBuffer = rs.event && rs.raw;
        if (wholeBuffer)
        {
            if (!renderDue) return true;
            renderDue = false;
        }
        else
        {
            CHECK_HR(rs.client->GetCurrentPadding(&pad), L"GetCurrentPadding");
            if (pad == 0 && written > 0 && written < total) starved++;
        }
        UINT32 room = rs.bufferFrames - pad;
        if (room == 0 || written >= feedTotal) return true;
        UINT32 n = wholeBuffer ? room : (UINT32)std::min<uint64_t>(room, feedTotal - written);
        BYTE* buf = nullptr;
        CHECK_HR(rs.render->GetBuffer(n, &buf), L"Render GetBuffer");
        const size_t outBytes = rs.raw ? g_fmt.BlockAlign : (size_t)CH * sizeof(float);
        for (UINT32 i = 0; i < n; i++)
        {
            BYTE* dst = buf + (size_t)i * outBytes;
            if (written + i >= total) { memset(dst, 0, outBytes); continue; }
            if (rs.raw) { DeviceFrame(written + i, dst); continue; }
            for (unsigned k = 0; k < CH; k++) ((float*)dst)[k] = (float)Sample16(written + i, k) / 32768.0f;   // 16-bit cables only
        }
        CHECK_HR(rs.render->ReleaseBuffer(n, 0), L"Render ReleaseBuffer");
        written += n;
        return true;
    };

    if (!Feed()) return 2;                                  // pre-fill
    if (FAILED(rs.client->Start())) { fwprintf(stderr, L"ERROR: render Start failed\n"); return 2; }
    double lastPrint = nowMs();
    for (;;)
    {
        if (!Feed() || !cap.Drain(cs)) return 2;
        if (!haveLatencyRef && clockFreq)
        {
            UINT64 pos = 0, qpc = 0;
            if (SUCCEEDED(rs.clock->GetPosition(&pos, &qpc)) && pos > clockFreq / 2)   // after 0.5 s of playback
            {
                renderPlay0_100ns = (double)qpc - (double)pos * 1e7 / (double)clockFreq;
                haveLatencyRef = true;
            }
        }
        if (written >= feedTotal)
        {
            if (rs.event && rs.raw) { Sleep((DWORD)(g_periodMs * 3) + 1); break; }   // the last buffers have played
            UINT32 pad = 0; rs.client->GetCurrentPadding(&pad);
            if (pad == 0) break;                            // everything played
        }
        if (nowMs() - lastPrint > 5000)
        {
            lastPrint = nowMs();
            wprintf(L"      %llu / %llu s played\n", (unsigned long long)(written / RATE), (unsigned long long)seconds);
        }
        if (rs.event)
        {
            HANDLE hs[2] = { rs.event, cs.event };
            DWORD w = WaitForMultipleObjects(cs.event ? 2 : 1, hs, FALSE, 50);
            if (w == WAIT_OBJECT_0) renderDue = true;
            else if (w == WAIT_TIMEOUT && written < total) starved++;   // no render event for 50 ms
        }
        else Sleep(2);
    }

    // ---- phase 3: silence after stop
    // Stop the render stream like a real player does. A running stream with nothing new
    // to play is not "stopped": in exclusive mode the device keeps cycling its buffer and
    // replays the last ~100 ms, which the cable then (correctly) delivers.
    rs.client->Stop();
    wprintf(L"[3/3] Playback finished and stopped; recording 1.5 s more (must be silence)...\n");
    t0 = nowMs();
    while (nowMs() - t0 < 1500) { if (!cap.Drain(cs)) return 2; Idle(); }
    cap.Drain(cs);
    cs.client->Stop();
    rEp.dev->Release(); cEp.dev->Release();

    CableDelta cable;
    ECHOLINE_COUNTERS cAfter = {};
    if (haveCounters && ReadCableCounters(adapterId, cAfter))
    {
        cable.known    = true;
        cable.busy     = cAfter.BusyRejects - cBefore.BusyRejects;
        cable.detached = (unsigned long long)(cAfter.DetachedStreams - cBefore.DetachedStreams);
        cable.underrun = cAfter.UnderrunFrames - cBefore.UnderrunFrames;
        cable.skipped  = cAfter.RenderSkippedFrames - cBefore.RenderSkippedFrames;
    }

    // ---------------------------------------------------------------- analysis
    const std::vector<uint64_t>& c = cap.frames;
    size_t idleNonZero = 0;
    for (size_t i = 0; i < idleEnd && i < c.size(); i++) if (c[i]) idleNonZero++;

    // locate the first played frame in the recording
    size_t i0 = idleEnd;
    while (i0 < c.size() && c[i0] == 0) i0++;
    if (i0 >= c.size())
    {
        cable.Print();
        wprintf(L"\nRESULT: FAIL - nothing from the playback side arrived at the recording side%s.\n",
                cable.Fault() ? L" (the driver refused or detached a stream, see above)" : L"");
        return 1;
    }
    // Precompute the whole signal once and index it by a 4-frame window (a single small frame,
    // e.g. 16-bit mono, is too short to be unique), so the analysis is O(frames) even when the
    // recording is badly damaged.
    std::vector<uint64_t> seq((size_t)total);
    for (uint64_t n = 0; n < total; n++) seq[(size_t)n] = SeqKey(n);
    auto S = [&](uint64_t n) -> uint64_t { return n < total ? seq[(size_t)n] : ~0ULL; };
    auto Win = [](const std::vector<uint64_t>& v, size_t j) { return SplitMix(v[j] ^ SplitMix(v[j + 1] ^ SplitMix(v[j + 2] ^ SplitMix(v[j + 3])))); };
    std::unordered_map<uint64_t, uint64_t> head;
    head.reserve((size_t)total);
    for (uint64_t n = 0; n + 3 < total; n++) head.emplace(Win(seq, (size_t)n), n);
    // The first non-zero frame should be signal frame 0. Allow a few odd frames before it
    // (counted as corrupt) so one stray sample doesn't hide an otherwise perfect run.
    size_t junkBeforeSignal = 0;
    // Sync only on 4 consecutive matching frames: a single 32-bit match can be chance.
    bool synced = false;
    uint64_t k0 = 0;
    for (size_t j = i0; j + 3 < c.size() && j < i0 + RATE; j++)
    {
        if (c[j] == 0) continue;
        auto it = head.find(Win(c, j));
        if (it == head.end()) continue;
        uint64_t k = it->second;
        if (c[j + 1] == S(k + 1) && c[j + 2] == S(k + 2) && c[j + 3] == S(k + 3))
        { junkBeforeSignal = j - i0; i0 = j; k0 = k; synced = true; break; }
    }
    if (!synced)
    {
        Diagnose(cap.head, i0);
        if (idleNonZero) wprintf(L"  note: the cable was NOT silent before the test started, so other audio is being mixed in.\n");
        wprintf(L"\nRESULT: FAIL - recorded audio is not a bit-exact copy of the played signal.\n");
        return 1;
    }
    if (junkBeforeSignal) wprintf(L"note: %zu unexpected frames before the signal start\n", junkBeforeSignal);

    uint64_t matched = 0, dropped = 0, repeated = 0, corrupt = junkBeforeSignal, silentInside = 0, silentRuns = 0;
    uint64_t e = k0;
    size_t i = i0;
    int shown = 0;
    // Shared mode: how far the Windows mixer moved the samples, in 16-bit steps.
    auto Got = [&](size_t at, unsigned k) { return (int)((const int16_t*)(cap.head.data() + at * g_fmt.BlockAlign))[k]; };
    auto Off = [&](size_t at, uint64_t n) { int w = 0; for (unsigned k = 0; k < CH; k++) w = std::max(w, abs(Got(at, k) - (int)Sample16(n, k))); return w; };
    int worst = 0, worstBefore = 0, worstAfter = 0;
    bool fadeIn = true;     // the frames before k0 are the signal, only quieter
    if (!rs.raw)
    {
        const size_t first = i0 >= k0 ? i0 - (size_t)k0 : 0;         // where signal frame 0 belongs
        for (size_t j = idleEnd; j < first; j++) for (unsigned k = 0; k < CH; k++) worstBefore = std::max(worstBefore, abs(Got(j, k)));
        for (size_t j = first; j < i0; j++) for (unsigned k = 0; k < CH; k++)
        {
            const int want = Sample16(k0 - (i0 - j), k), got = want < 0 ? -Got(j, k) : Got(j, k);
            if (got < -1 || got > abs(want) + 1) fadeIn = false;
        }
    }
    while (i < c.size() && e < total)
    {
        if (c[i] == S(e)) { matched++; i++; e++; continue; }
        if (c[i] == 0)
        {
            silentRuns++;
            while (i < c.size() && c[i] == 0) { silentInside++; i++; }
            if (i >= c.size()) break;
        }
        // resync: look the frame up in the index and confirm with the next 3 frames
        bool found = false;
        if (i + 4 <= c.size())
        {
            auto it = head.find(Win(c, i));
            if (it != head.end())
            {
                uint64_t j = it->second;
                if (c[i + 1] == S(j + 1) && c[i + 2] == S(j + 2) && c[i + 3] == S(j + 3))
                {
                    if (j > e) dropped += j - e; else repeated += e - j;
                    e = j; found = true;
                }
            }
        }
        if (!found)
        {
            if (shown < 5)
            {
                wprintf(L"  mismatch at signal frame %llu (received frame %zu is not that frame)\n", (unsigned long long)e, i);
                shown++;
            }
            if (!rs.raw) worst = std::max(worst, Off(i, e));
            corrupt++; i++; e++;
        }
    }
    uint64_t missingAtEnd = total > e ? total - e : 0;
    size_t tailNonZero = 0, tailStart = i, tailFirst = 0;
    for (; i < c.size(); i++) if (c[i])
    {
        if (!tailNonZero) tailFirst = i;
        tailNonZero++;
        if (!rs.raw) for (unsigned k = 0; k < CH; k++) worstAfter = std::max(worstAfter, abs(Got(i, k)));
    }
    if (tailNonZero)
    {
        auto it = tailFirst + 3 < c.size() ? head.find(Win(c, tailFirst)) : head.end();
        wprintf(L"  first non-zero frame after the signal: %zu frames after its end, %s\n", tailFirst - tailStart,
                it != head.end() ? L"a copy of an earlier signal frame (stale replay)" : L"not a signal frame");
        if (it != head.end()) wprintf(L"    = signal frame %llu\n", (unsigned long long)it->second);
    }

    double latencyMs = -1;
    if (haveLatencyRef)
    {
        double play = renderPlay0_100ns + (double)k0 * 1e7 / RATE;
        latencyMs = (cap.FrameTime100ns(i0) - play) / 1e4;
    }

    wprintf(L"\n=========== Virtual Cable loopback test ===========\n");
    wprintf(L"Signal played                 : %llu frames (%d s @ %u Hz, %u-bit, %u ch)\n", (unsigned long long)total, seconds,
            g_fmt.SampleRate, g_fmt.ConfigBits, g_fmt.Channels);
    wprintf(L"Frames received bit-exact     : %llu\n", (unsigned long long)matched);
    wprintf(L"Idle silence (before)         : %s (%zu non-zero frames)\n", idleNonZero ? L"FAIL" : L"OK", idleNonZero);
    wprintf(L"Start of signal lost          : %llu frames\n", (unsigned long long)k0);
    wprintf(L"Dropped frames                : %llu\n", (unsigned long long)dropped);
    wprintf(L"Repeated frames               : %llu\n", (unsigned long long)repeated);
    wprintf(L"Corrupted frames              : %llu\n", (unsigned long long)corrupt);
    wprintf(L"Silence gaps inside signal    : %llu gaps, %llu frames\n", (unsigned long long)silentRuns, (unsigned long long)silentInside);
    wprintf(L"Missing at end                : %llu frames\n", (unsigned long long)missingAtEnd);
    wprintf(L"Silence after stop            : %s (%zu non-zero frames)\n", tailNonZero ? L"FAIL" : L"OK", tailNonZero);
    if (!rs.raw) wprintf(L"Shared mode                   : largest error %d in the signal, %d before, %d after it (16-bit steps); first %llu frames %s\n",
                         worst, worstBefore, worstAfter, (unsigned long long)k0, fadeIn ? L"faded in" : L"WRONG");
    wprintf(L"Capture discontinuity flags   : %u\n", cap.discontinuities);
    wprintf(L"Test app render starvation    : %u%s\n", starved, starved ? L"  (test itself was too slow - rerun)" : L"");
    if (latencyMs >= 0) wprintf(L"Latency (Input -> Output)     : %.1f ms  (Windows audio engine + driver)\n", latencyMs);
    else                wprintf(L"Latency (Input -> Output)     : not measured\n");
    cable.Print();

    // The Windows mixer rounds samples (1 step) and fades a new stream in over 10 ms, so shared
    // mode is never bit-exact. Lost or repeated frames and gaps still fail.
    const bool exact = k0 == 0 && corrupt == 0 && tailNonZero == 0;
    const bool mixed = !rs.raw && k0 <= RATE / 100 && fadeIn && worst <= 1 && worstBefore <= 1 && worstAfter <= 1;
    bool pass = idleNonZero == 0 && (exact || mixed) && dropped == 0 && repeated == 0 &&
                silentInside == 0 && missingAtEnd == 0 && starved == 0 && !cable.Fault();
    wprintf(L"\nRESULT: %s\n", !pass ? L"FAIL - see the counts above" :
            exact ? L"PASS - audio arrived bit-exact, no dropouts, silence when idle" :
                    L"PASS - no dropouts; the Windows mixer changed samples by 1 step at most");
    return pass ? 0 : 1;
}

int wmain(int argc, wchar_t** argv)
{
    int seconds = 30;
    std::wstring renderMatch, captureMatch;   // empty: any cable endpoint
    bool list = false;
    int switchCycles = 0;
    bool enginePeriods = false;
    for (int a = 1; a < argc; a++)
    {
        std::wstring s = argv[a];
        if (s == L"--seconds" && a + 1 < argc) seconds = _wtoi(argv[++a]);
        else if (s == L"--render" && a + 1 < argc) renderMatch = argv[++a];
        else if (s == L"--capture" && a + 1 < argc) captureMatch = argv[++a];
        else if (s == L"--list") list = true;
        else if (s == L"--exclusive") g_exclusive = true;
        else if (s == L"--switch-default" && a + 1 < argc) switchCycles = _wtoi(argv[++a]);
        else if (s == L"--device" && a + 1 < argc) g_deviceMatch = argv[++a];
        else if (s == L"--sync-format") g_syncFormat = true;
        else if (s == L"--period-ms" && a + 1 < argc) g_periodMs = _wtof(argv[++a]);
        else if (s == L"--engine-periods") enginePeriods = true;
        else { wprintf(L"usage: echoline_test.exe [--seconds N] [--exclusive] [--device <instance id part>] [--render <name part>] [--capture <name part>] [--list] [--switch-default N] [--sync-format] [--period-ms X] [--engine-periods]\n"); return 2; }
    }
    if (seconds < 3) seconds = 3;
    if (seconds > 1200) seconds = 1200;

    timeBeginPeriod(1);
    if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) { fwprintf(stderr, L"ERROR: CoInitializeEx\n"); return 2; }
    int rc;
    if (enginePeriods) rc = EnginePeriods();
    else if (switchCycles > 0)
    {
        // Stress row 6.3. The switching runs in shared mode (like a normal player), then a
        // short loopback proves the cable still works after its stream was yanked away.
        bool exclusive = g_exclusive;
        g_exclusive = false;
        int sw = RunSwitchDefault(switchCycles, renderMatch);
        g_exclusive = exclusive;
        if (sw >= 2) rc = sw;
        else { rc = Run(std::min(seconds, 10), renderMatch, captureMatch, false); if (rc == 0 && sw) rc = 1; }
    }
    else rc = Run(seconds, renderMatch, captureMatch, list);
    CoUninitialize();
    timeEndPeriod(1);
    return rc;
}
