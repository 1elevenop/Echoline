# Echoline mixer integration

Use the numbered requirements in docs/ROADMAP-MIXER.md. Count each step once across branches.

- [ ] M11.12 and M12.5. Run engine and manager tests, check VCable-Test access, then verify endurance, signed install, upgrade and DAW operation in the approved environment.
- [ ] M14.3–7. Bind detailed dynamics and limiter settings through Channel.AllParams in MixerModel.cs and ChannelPanel.xaml. Verify ranges, slot indices and engine readback in MixerTests.cs. Check bus matrices and virtual strip routing in mixer tests.
- [ ] M14.8. Expose Patch.composite and fader position, test channel transfers and EQ recall separately from device selection.
- [ ] M15.1–4. Check sends and returns, expose reverb, delay and C5 settings through MixerModel, test tempo and per-band controls against the engine.
- [ ] M15.5–6. Reconcile ASIO routing with recorder and network paths. Check external returns and insert timing in the test host.
- [ ] M16. Test each voice processor for bypass, delay and channel isolation before exposing its controls.
- [ ] M17. Test scene round trips and script timing before connecting MIDI, macro triggers, remote control and the streamer window.
- [ ] M18.3–5. Test discovery and stream types on loopback and verify interoperability with a second endpoint.
- [ ] M19. Verify clock sync, endpoint mapping, measured performance and the signed upgrade in VCable-Test.
