# M13 PR 5: Recorder and player panel. Implementation plan

**Goal:** add recorder and player controls to `Echoline.Core` and `Echoline.Gui`, wire arm buttons on strips/buses, and verify 8-track multi-track recording without lost frames.
**Spec:** [2026-12-27-m13-recorder-design.md](../specs/2026-12-27-m13-recorder-design.md)
**Execution:** one step, then verification with `dotnet test`, `.\tools\build-manager.ps1`, `--preview --shot`, and Rust tests.

**Constraints:** read-only files (`CableManager.cs`, `EndpointFormat.cs`, `Native.cs`, `app.manifest`) stay untouched. Engine protocol version stays 1. UI polls only while visible, matching `MixerPage`.

## Task 1: `Echoline.Core` recorder & player model
Files: `manager/Echoline.Core/Mixer/EngineClient.cs`, `MixerModel.cs`, `PreviewEngine.cs`, new `RecorderModel.cs`
- [ ] Extend `EngineStatus` with `RecorderState` and `PlayerState`; add `Record`, `SetRecordingFolder`, `SetRecordingPrefix`, `LoadPlayer`, `PlayerAction`, `PlayerSeek` to `IEngine`, `EngineClient`, and `PreviewEngine`.
- [ ] Add `Channel.Arm` (`Recorder.ArmStrip[]` / `Recorder.ArmBus[]`) to `Channel` and `AllParams`.
- [ ] Add `RecorderModel` (`MixerModel.Recorder`) exposing all recorder/player `Param`s (synced via `AllParams`), live status properties, and async commands.

## Task 2: `Echoline.Gui` recorder & player panel + arm buttons
Files: `manager/Echoline.Gui/Themes/Mixer.xaml`, `ChannelView.xaml`, `MixerPage.xaml`, `MixerPage.xaml.cs`, `MainWindow.xaml.cs`, `App.xaml.cs`, new `RecorderPanel.xaml`, `RecorderPanel.xaml.cs`
- [ ] Add `Mini.Rec` style and compact `R` arm button next to `M`/`S` on `ChannelView.xaml`.
- [ ] Build `RecorderPanel` matching `ChannelPanel` styling (status/timer, Record/Pause/Stop, folder/prefix, format/bits/kbps/channels/rate/multi-track/pre-record/stop-after; player file open/eject, seek bar, transport, gain, bus sends, loop/play-on-load).
- [ ] Add a `Recorder` toggle button in `MixerPage` header (showing live recording indicator) and `"Mixer-recorder"` screenshot target in `App.xaml.cs`.

## Task 3: Tests and 8-track endurance check
Files: `manager/Echoline.Tests/MixerTests.cs`, `engine/crates/engine/tests/recorder.rs`, `docs/ROADMAP-MIXER.md`
- [ ] Update `FakeEngine` + add C# xunit tests for `RecorderModel`, `Channel.Arm`, `EngineClient` recorder/player protocol, and `Works_with_the_real_engine`.
- [ ] Add an 8-track continuous multi-track test (`0` lost frames, exact frame counts across all 8 files) plus opt-in `ECHOLINE_ENDURANCE_TEST=1` 2-hour 8-track run in `engine/crates/engine/tests/recorder.rs`.
- [ ] Build (`.\tools\build-manager.ps1`), run `--preview --shot` + `EngineClient` live test, and mark M13 done in `ROADMAP-MIXER.md`.
