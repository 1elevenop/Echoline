# Blueprint: Windows Virtual Audio Cable (WaveRT Kernel Driver)

## 1. Objective
Modify Microsoft's official `SimpleAudioSample` WDM/WaveRT audio driver into a clean Virtual Audio Cable for Windows 11 (x64).
- All PCM audio played into **CABLE Input** (Render endpoint) must forward directly to **CABLE Output** (Capture endpoint).
- When no audio is playing, **CABLE Output** must output clean digital silence (zeros).

## 2. Base Repository & Environment
- **Base Code:** `microsoft/Windows-driver-samples` -> `audio/simpleaudiosample/`
- **Solution File:** `SimpleAudioSample.sln` (5 projects: `Package`, `Source\Filters`, `Source\Utilities`, `Source\Inc`, `Source\Main`).
- **Target Architecture:** `x64` (`Debug` for VM testing, `Release` for packaging).
- **Audio Format Contract (v1 Locked):**
  - Sample Rate: `48000 Hz`
  - Bit Depth: `16-bit PCM` (or `32-bit float` — must be identical on both endpoints)
  - Channels: `2` (Stereo, `KSAUDIO_SPEAKER_STEREO`)
  - Byte Rate at 48 kHz / 16-bit / Stereo: `192,000 bytes/sec` (`1,920 bytes` per 10 ms period).

## 3. Strict Windows Kernel Rules (NEVER Violate)
1. **No user-mode C++:** Never use STL (`std::vector`, `std::atomic`, `std::mutex`), exceptions (`try/catch`), RTTI, or standard `new`/`delete`.
2. **Non-paged memory only for audio paths:** Any memory touched inside `TimerNotifyRT`, `ReadBytes`, or `WriteBytes` runs at `DISPATCH_LEVEL`. Allocate it with `ExAllocatePool2(POOL_FLAG_NON_PAGED, ...)`.
3. **No sleeping or blocking in DPCs:** Use `KSPIN_LOCK` (`KeAcquireSpinLock` / `KeReleaseSpinLock`) for thread safety across IRQLs. Never use `KMUTEX` or `FAST_MUTEX` in timer callbacks.
4. **Clean teardown:** Free all pool allocations with `ExFreePoolWithTag` in the destructor/cleanup path. Never leak memory on driver unload.
5. **Preserve SAL annotations:** Keep Microsoft SAL annotations (`_In_`, `_Out_`, `_IRQL_requires_max_`) so WDK Code Analysis compiles cleanly.

## 4. Architecture & File Modification Plan

Execute the implementation in these exact phases. After each phase, verify that all headers, method signatures, and `.vcxproj` file lists stay consistent.

### Phase 1: Add the Shared Ring Buffer
- **Create:** `Source\Inc\SharedRingBuffer.h` (add to `Inc.vcxproj`).
- **Design:**
  - Circular byte buffer allocated in `POOL_FLAG_NON_PAGED`.
  - Buffer size: `15,360 bytes` (80 ms of audio at 48 kHz / 16-bit / stereo = 8 periods of 10 ms).
  - Protected by `KSPIN_LOCK`.
  - Methods: `Initialize(ULONG capacity)`, `Cleanup()`, `Reset()`, `Push(const UCHAR* src, ULONG len)`, `Pop(UCHAR* dst, ULONG len)`.
  - **Overrun rule (`Push`):** If buffer is full, advance `m_ReadPos` to discard the oldest unread bytes.
  - **Underrun rule (`Pop`):** If fewer bytes exist than requested, copy available bytes and `RtlZeroMemory` the rest.

### Phase 2: Expose the Ring Buffer from `CAdapterCommon`
- **Modify:** `Source\Inc\adaptercommon.h` and `Source\Main\adapter.cpp`.
- **Changes:**
  - Add `CSharedRingBuffer m_RingBuffer;` as a member of `CAdapterCommon`.
  - Call `m_RingBuffer.Initialize(15360)` inside `CAdapterCommon::Init()`.
  - Call `m_RingBuffer.Cleanup()` inside `CAdapterCommon::~CAdapterCommon()`.
  - Add a pure virtual getter `STDMETHOD_(CSharedRingBuffer*, GetRingBuffer)(THIS) PURE;` to `IAdapterCommon` and implement it in `CAdapterCommon`.

### Phase 3: Lock Both Endpoints to One Identical PCM Format
- **Modify:**
  - `Source\Filters\speakerwavtable.h` (Render endpoint -> CABLE Input)
  - `Source\Filters\micarraywavtable.h` (Capture endpoint -> CABLE Output)
- **Changes:**
  - Inspect `KSDATAFORMAT_WAVEFORMATEXTENSIBLE` and `KSDATARANGE_AUDIO` tables in both files.
  - Restrict both endpoints to **48,000 Hz, 16-bit, 2-channel Stereo PCM** so Render and Capture share the exact same byte rate and frame layout.
  - Remove extra unsupported sample rates or mic-array channel counts (like 4-channel capture) that cause format mismatches.

### Phase 4: Wire WaveRT Stream Data Forwarding
- **Modify:** `Source\Filters\minwavertstream.cpp` (and `minwavertstream.h` if needed).
- **Changes:**
  - Remove the sample's default tone generator / file-saving (`SaveData`) logic in the stream transfer path so no disk I/O happens.
  - In `CMiniportWaveRTStream::ReadBytes(ULONG ByteDisplacement)` (Render):
    - Handle DMA buffer wrap-around using `m_ullLinearPosition % m_ulDmaBufferSize`.
    - Push raw bytes from `m_pDmaBuffer` into `GetRingBuffer()->Push(...)`.
  - In `CMiniportWaveRTStream::WriteBytes(ULONG ByteDisplacement)` (Capture):
    - Handle DMA buffer wrap-around using `m_ullLinearPosition % m_ulDmaBufferSize`.
    - Pop raw bytes from `GetRingBuffer()->Pop(...)` into `m_pDmaBuffer`.
  - In `CMiniportWaveRTStream::SetState(KSSTATE NewState)`:
    - When a Render stream transitions to `KSSTATE_STOP`, call `GetRingBuffer()->Reset()` so stale audio does not replay when playback stops.

### Phase 5: Rename Device & Endpoints in INF
- **Modify:** `Package\SimpleAudioSample.inf` (and friendly name strings in `Source\Inc\common.h` / filter headers).
- **Changes:**
  - Change hardware ID to `ROOT\VirtualAudioCable`.
  - Rename the Render endpoint friendly name to **CABLE Input**.
  - Rename the Capture endpoint friendly name to **CABLE Output**.
  - Update Driver Description to `Virtual Audio Cable (WDM)`.

## 5. Build, Install & Test Verification Protocol

After generating the code edits, provide exact verification steps for the user to run on a Windows 11 test VM:

1. **Build:** Open `SimpleAudioSample.sln` in Visual Studio -> Configuration Manager -> set all 5 projects to `Debug | x64` -> Build Solution.
2. **Prepare Test VM:** Run `bcdedit /set testsigning on` in an Admin CMD and reboot.
3. **Install:** Copy the `x64\Debug\package` folder and `devcon.exe` to the VM. Run:
   `devcon install SimpleAudioSample.inf ROOT\VirtualAudioCable`
4. **Verify Device Manager:** Confirm `Virtual Audio Cable (WDM)` appears under *Sound, video and game controllers* with no yellow warning icon.
5. **Verify Audio Loopback:**
   - Open Sound Settings (`mmsys.cpl`). Confirm **CABLE Input** under Playback and **CABLE Output** under Recording.
   - Play a 1 kHz sine wave or music to **CABLE Input**.
   - Record **CABLE Output** in Audacity.
   - Pass criteria: Clean, continuous sine wave with zero flat dropouts, zero clicks, and immediate silence when playback stops.
6. **Stress Test:** Start/stop playback 10 times, sleep/wake the VM, and uninstall with `devcon remove ROOT\VirtualAudioCable` to verify zero BSODs.

## 6. How You Should Work
- Start by inspecting the existing files in `Source\Inc\`, `Source\Main\`, and `Source\Filters\` before editing.
- Work one phase at a time. Show a brief diff summary after each phase.
- If a symbol name or macro in this specific WDK version differs from the plan, inspect the actual header in the repo and adapt to match the repo's exact definitions.