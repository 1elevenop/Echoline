# Echoline mixer integration

Use the numbered requirements in docs/ROADMAP-MIXER.md. Count each step once across branches.

**Progress 2027-01-02:** 4 of 9 done, 5 open. Local engine/manager tests and both clippy targets pass on `72b96ad`; PR #14 holds the branch. Next local work: M15.5-6, M17, M18.3-5. The VM/DAW gates (M11.12, M12.5, M19) wait for elevated Hyper-V access to `VCable-Test`; host real-device engine tests need no Secure Boot change.

- [ ] M11.12 and M12.5. Run engine and manager tests, check VCable-Test access, then verify endurance, signed install, upgrade and DAW operation in the approved environment. *(Needs elevated VM access + real ASIO/DAW hardware.)*
- [x] M14.3–7. Bind detailed dynamics and limiter settings through Channel.AllParams in MixerModel.cs and ChannelPanel.xaml. Verify ranges, slot indices and engine readback in MixerTests.cs. Check bus matrices and virtual strip routing in mixer tests.
  - Done 2027-01-02: `Dynamics_and_limiter_controls_match_the_engine_table`, `Dynamics_read_and_write_with_strip_and_bus_indices`; `bus_modes_follow_the_engine_parameter_values`, `virtual_strip_modes_follow_the_engine_parameter_values`. The new mixer tests caught an allocation in the audio callback: `BusMode::matrix` used `.concat()` for the up-mix modes; the matrices are now built from static arrays under `no_alloc`.
- [x] M14.8. Expose Patch.composite and fader position, test channel transfers and EQ recall separately from device selection.
  - Done 2027-01-02: `Dynamics_and_composite_patch_follow_the_engine` (existing) and `Channel_presets_keep_scope_and_do_not_touch_device_selection`; engine-side `transfer_preserves_routes_and_validates_before_writing` and `eq_only_changes_active_memory_and_keeps_fader` (existing).
- [x] M15.1–4. Check sends and returns, expose reverb, delay and C5 settings through MixerModel, test tempo and per-band controls against the engine.
  - Done 2027-01-02: `Sends_returns_and_effect_controls_follow_readback_and_writes`, `Effect_controls_and_tap_tempo_use_the_engine_names_and_limits` (ranges, defaults, sends/returns, tap tempo, per-band C5 and external FX patch names).
- [ ] M15.5–6. Reconcile ASIO routing with recorder and network paths. Check external returns and insert timing in the test host.
  - M15.5 done 2027-01-02: `asio_clock_carries_external_fx_to_recorder_vban_and_player` and `asio_clock_keeps_external_fx_recorder_and_vban_aligned_across_pieces` in `graph.rs` cover FX1/FX2 sends on separate ASIO channels, both returns on buses A1/B1, pre-fader vs post-fader sends, no feedback into sends, recorder strip/pre-fader and bus taps, VBAN input/output, player on B1, and blocks larger than one piece, all under `no_alloc`. M15.6 (insert driver) is still open in the parallel task.
- [x] M16. Test each voice processor for bypass, delay and channel isolation before exposing its controls.
  - Done 2027-01-02: `voice_effects_stay_on_their_strip_and_report_their_latency` in `mixer.rs` checks denoiser, pitch, chorus, phaser, binaural, color and karaoke on strip 0/6 without changing strip 1, the denoiser's 10 ms and bypass, and the look-ahead limiters' latency per strip and bus. Unit tests in `dsp` cover each processor's off/bypass/delay path.
- [ ] M17. Test scene round trips and script timing before connecting MIDI, macro triggers, remote control and the streamer window. *(Local; physical MIDI/triggers need hardware.)*
- [ ] M18.3–5. Test discovery and stream types on loopback and verify interoperability with a second endpoint. *(Loopback local; second endpoint needs a second PC/host.)*
- [ ] M19. Verify clock sync, endpoint mapping, measured performance and the signed upgrade in VCable-Test. *(Last; driver change, ask before the four read-only files.)*
