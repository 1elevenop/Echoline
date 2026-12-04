// vcable_test.exe - end-to-end loopback test for one Virtual Audio Cable.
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
//
// Usage: vcable_test.exe [--seconds N] [--render <name part>] [--capture <name part>] [--list]
// Exit code: 0 = PASS, 1 = FAIL, 2 = could not run.
//
// Build (VS x64 tools prompt): cl /nologo /W4 /EHsc /O2 vcable_test.cpp ole32.lib

#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <initguid.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <endpointvolume.h>
#include <functiondiscoverykeys_devpkey.h>
#include <mmsystem.h>
#include <stdio.h>
#include <stdint.h>
#include <wchar.h>
#include <string>
#include <vector>
#include <unordered_map>
#include <algorithm>

#pragma comment(lib, "ole32.lib")
#pragma comment(lib, "winmm.lib")

static const UINT32 RATE = 48000;
static const UINT16 CH = 2;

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
static int16_t SafeSample(uint16_t v)
{
    int16_t s = (int16_t)v;
    if (s == 0) s = 1;               // never 0, so a real frame is never mistaken for silence
    if (s == -32768) s = -32767;     // keep symmetric range (exact through float conversion)
    return s;
}
// Frame n packed as (L & 0xFFFF) | (R << 16).
static uint32_t SeqFrame(uint64_t n)
{
    uint64_t h = SplitMix(n);
    uint16_t l = (uint16_t)SafeSample((uint16_t)(h & 0xFFFF));
    uint16_t r = (uint16_t)SafeSample((uint16_t)((h >> 16) & 0xFFFF));
    return (uint32_t)l | ((uint32_t)r << 16);
}

// ---------------------------------------------------------------- devices
struct Endpoint
{
    IMMDevice* dev = nullptr;
    std::wstring name;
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

static bool FindEndpoint(IMMDeviceEnumerator* en, EDataFlow flow, const std::wstring& match, Endpoint& out, bool list)
{
    IMMDeviceCollection* col = nullptr;
    CHECK_HR(en->EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE, &col), L"EnumAudioEndpoints");
    UINT n = 0; col->GetCount(&n);
    for (UINT i = 0; i < n; i++)
    {
        IMMDevice* d = nullptr;
        if (FAILED(col->Item(i, &d))) continue;
        std::wstring nm = DeviceName(d);
        if (list) wprintf(L"  %s: %s\n", flow == eRender ? L"playback " : L"recording", nm.c_str());
        if (!out.dev && ContainsI(nm, match)) { out.dev = d; out.name = nm; }
        else d->Release();
    }
    col->Release();
    return out.dev != nullptr;
}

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
    ~Stream() { SafeRelease(render); SafeRelease(capture); SafeRelease(clock); SafeRelease(client); }
};

static bool OpenStream(IMMDevice* dev, bool isRender, Stream& s)
{
    CHECK_HR(dev->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, (void**)&s.client), L"Activate IAudioClient");
    WAVEFORMATEX wfx = {};
    wfx.wFormatTag = WAVE_FORMAT_PCM;
    wfx.nChannels = CH;
    wfx.nSamplesPerSec = RATE;
    wfx.wBitsPerSample = 16;
    wfx.nBlockAlign = CH * 2;
    wfx.nAvgBytesPerSec = RATE * wfx.nBlockAlign;
    // Ask for 16-bit PCM; the engine converts exactly (int16 -> float -> int16) and no
    // resampling happens because the cable runs at 48 kHz too.
    DWORD flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    REFERENCE_TIME dur = isRender ? 1000000 : 2000000;   // 100 ms render buffer, 200 ms capture
    CHECK_HR(s.client->Initialize(AUDCLNT_SHAREMODE_SHARED, flags, dur, 0, &wfx, nullptr), L"IAudioClient::Initialize");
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
    std::vector<uint32_t> frames;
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
            const uint32_t* src = (const uint32_t*)data;
            for (UINT32 i = 0; i < n; i++) frames.push_back((fl & AUDCLNT_BUFFERFLAGS_SILENT) ? 0u : src[i]);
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

// ---------------------------------------------------------------- main test
static int Run(int seconds, const std::wstring& renderMatch, const std::wstring& captureMatch, bool listOnly)
{
    IMMDeviceEnumerator* en = nullptr;
    if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, __uuidof(IMMDeviceEnumerator), (void**)&en)))
    { fwprintf(stderr, L"ERROR: cannot create MMDeviceEnumerator\n"); return 2; }

    Endpoint rEp, cEp;
    if (listOnly) wprintf(L"Active audio endpoints:\n");
    bool rOk = FindEndpoint(en, eRender, renderMatch, rEp, listOnly);
    bool cOk = FindEndpoint(en, eCapture, captureMatch, cEp, listOnly);
    en->Release();
    if (listOnly) { if (rEp.dev) rEp.dev->Release(); if (cEp.dev) cEp.dev->Release(); return 0; }
    if (!rOk || !cOk)
    {
        fwprintf(stderr, L"ERROR: cable endpoints not found (render match '%s': %s, capture match '%s': %s). Try --list.\n",
                 renderMatch.c_str(), rOk ? L"ok" : L"missing", captureMatch.c_str(), cOk ? L"ok" : L"missing");
        return 2;
    }
    wprintf(L"Playback  (Input):  %s\nRecording (Output): %s\n", rEp.name.c_str(), cEp.name.c_str());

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
    while (nowMs() - t0 < 2000) { if (!cap.Drain(cs)) return 2; Sleep(2); }
    if (!cap.Drain(cs)) return 2;
    size_t idleEnd = cap.frames.size();

    // ---- phase 2: play numbered signal while recording
    wprintf(L"[2/3] Playing %d s of test signal through the cable while recording...\n", seconds);
    uint64_t written = 0;
    unsigned starved = 0;
    double renderPlay0_100ns = 0;     // when render frame 0 played (from IAudioClock)
    bool haveLatencyRef = false;
    UINT64 clockFreq = 0; rs.clock->GetFrequency(&clockFreq);

    auto Feed = [&]() -> bool {
        UINT32 pad = 0;
        CHECK_HR(rs.client->GetCurrentPadding(&pad), L"GetCurrentPadding");
        if (pad == 0 && written > 0 && written < total) starved++;
        UINT32 room = rs.bufferFrames - pad;
        if (room == 0 || written >= total) return true;
        UINT32 n = (UINT32)std::min<uint64_t>(room, total - written);
        BYTE* buf = nullptr;
        CHECK_HR(rs.render->GetBuffer(n, &buf), L"Render GetBuffer");
        uint32_t* dst = (uint32_t*)buf;
        for (UINT32 i = 0; i < n; i++) dst[i] = SeqFrame(written + i);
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
        if (written >= total)
        {
            UINT32 pad = 0; rs.client->GetCurrentPadding(&pad);
            if (pad == 0) break;                            // everything played
        }
        if (nowMs() - lastPrint > 5000)
        {
            lastPrint = nowMs();
            wprintf(L"      %llu / %llu s played\n", (unsigned long long)(written / RATE), (unsigned long long)seconds);
        }
        Sleep(2);
    }

    // ---- phase 3: silence after stop
    wprintf(L"[3/3] Playback finished; recording 1.5 s more (must be silence)...\n");
    t0 = nowMs();
    while (nowMs() - t0 < 1500) { if (!cap.Drain(cs)) return 2; Sleep(2); }
    cap.Drain(cs);
    rs.client->Stop();
    cs.client->Stop();
    rEp.dev->Release(); cEp.dev->Release();

    // ---------------------------------------------------------------- analysis
    const std::vector<uint32_t>& c = cap.frames;
    size_t idleNonZero = 0;
    for (size_t i = 0; i < idleEnd && i < c.size(); i++) if (c[i]) idleNonZero++;

    // locate the first played frame in the recording
    size_t i0 = idleEnd;
    while (i0 < c.size() && c[i0] == 0) i0++;
    if (i0 >= c.size())
    {
        wprintf(L"\nRESULT: FAIL - nothing from the playback side arrived at the recording side.\n");
        return 1;
    }
    std::unordered_map<uint32_t, uint64_t> head;            // first 5 s of the signal -> index
    for (uint64_t n = 0; n < total && n < 5ull * RATE; n++) head.emplace(SeqFrame(n), n);
    auto it = head.find(c[i0]);
    if (it == head.end())
    {
        wprintf(L"\nRESULT: FAIL - recorded audio does not match the played signal (corrupted or altered).\n");
        return 1;
    }
    uint64_t k0 = it->second;

    uint64_t matched = 0, dropped = 0, repeated = 0, corrupt = 0, silentInside = 0, silentRuns = 0;
    uint64_t e = k0;
    size_t i = i0;
    while (i < c.size() && e < total)
    {
        if (c[i] == SeqFrame(e)) { matched++; i++; e++; continue; }
        if (c[i] == 0)
        {
            silentRuns++;
            while (i < c.size() && c[i] == 0) { silentInside++; i++; }
            if (i >= c.size()) break;
        }
        // resync: find where c[i..i+3] sits in the signal near e
        bool found = false;
        if (i + 4 <= c.size())
        {
            uint64_t lo = e > 96000 ? e - 96000 : 0, hi = std::min<uint64_t>(total - 4, e + 96000);
            for (uint64_t j = lo; j <= hi && !found; j++)
                if (c[i] == SeqFrame(j) && c[i + 1] == SeqFrame(j + 1) && c[i + 2] == SeqFrame(j + 2) && c[i + 3] == SeqFrame(j + 3))
                {
                    if (j > e) dropped += j - e; else repeated += e - j;
                    e = j; found = true;
                }
        }
        if (!found) { corrupt++; i++; e++; }
    }
    uint64_t missingAtEnd = total > e ? total - e : 0;
    size_t tailNonZero = 0;
    for (; i < c.size(); i++) if (c[i]) tailNonZero++;

    double latencyMs = -1;
    if (haveLatencyRef)
    {
        double play = renderPlay0_100ns + (double)k0 * 1e7 / RATE;
        latencyMs = (cap.FrameTime100ns(i0) - play) / 1e4;
    }

    wprintf(L"\n=========== Virtual Cable loopback test ===========\n");
    wprintf(L"Signal played                 : %llu frames (%d s @ 48 kHz, 16-bit stereo)\n", (unsigned long long)total, seconds);
    wprintf(L"Frames received bit-exact     : %llu\n", (unsigned long long)matched);
    wprintf(L"Idle silence (before)         : %s (%zu non-zero frames)\n", idleNonZero ? L"FAIL" : L"OK", idleNonZero);
    wprintf(L"Start of signal lost          : %llu frames\n", (unsigned long long)k0);
    wprintf(L"Dropped frames                : %llu\n", (unsigned long long)dropped);
    wprintf(L"Repeated frames               : %llu\n", (unsigned long long)repeated);
    wprintf(L"Corrupted frames              : %llu\n", (unsigned long long)corrupt);
    wprintf(L"Silence gaps inside signal    : %llu gaps, %llu frames\n", (unsigned long long)silentRuns, (unsigned long long)silentInside);
    wprintf(L"Missing at end                : %llu frames\n", (unsigned long long)missingAtEnd);
    wprintf(L"Silence after stop            : %s (%zu non-zero frames)\n", tailNonZero ? L"FAIL" : L"OK", tailNonZero);
    wprintf(L"Capture discontinuity flags   : %u\n", cap.discontinuities);
    wprintf(L"Test app render starvation    : %u%s\n", starved, starved ? L"  (test itself was too slow - rerun)" : L"");
    if (latencyMs >= 0) wprintf(L"Latency (Input -> Output)     : %.1f ms  (Windows audio engine + driver)\n", latencyMs);
    else                wprintf(L"Latency (Input -> Output)     : not measured\n");

    bool pass = idleNonZero == 0 && k0 == 0 && dropped == 0 && repeated == 0 && corrupt == 0 &&
                silentInside == 0 && missingAtEnd == 0 && tailNonZero == 0 && starved == 0;
    wprintf(L"\nRESULT: %s\n", pass ? L"PASS - audio arrived bit-exact, no dropouts, silence when idle" : L"FAIL - see the counts above");
    return pass ? 0 : 1;
}

int wmain(int argc, wchar_t** argv)
{
    int seconds = 30;
    std::wstring renderMatch = L"Virtual Audio Cable", captureMatch = L"Virtual Audio Cable";
    bool list = false;
    for (int a = 1; a < argc; a++)
    {
        std::wstring s = argv[a];
        if (s == L"--seconds" && a + 1 < argc) seconds = _wtoi(argv[++a]);
        else if (s == L"--render" && a + 1 < argc) renderMatch = argv[++a];
        else if (s == L"--capture" && a + 1 < argc) captureMatch = argv[++a];
        else if (s == L"--list") list = true;
        else { wprintf(L"usage: vcable_test.exe [--seconds N] [--render <name part>] [--capture <name part>] [--list]\n"); return 2; }
    }
    if (seconds < 3) seconds = 3;
    if (seconds > 1200) seconds = 1200;

    timeBeginPeriod(1);
    if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) { fwprintf(stderr, L"ERROR: CoInitializeEx\n"); return 2; }
    int rc = Run(seconds, renderMatch, captureMatch, list);
    CoUninitialize();
    timeEndPeriod(1);
    return rc;
}
