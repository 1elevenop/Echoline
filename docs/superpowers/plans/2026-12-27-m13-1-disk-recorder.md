# M13 PR 1: Disk recorder. Implementation plan

**Goal:** the engine records armed inputs and buses to files, controlled by commands.
**Spec:** [2026-12-27-m13-recorder-design.md](../specs/2026-12-27-m13-recorder-design.md)
**Execution:** native (one session), then one review of the branch.

**Constraints:** engine rules in `CLAUDE.md` (no allocation or lock on the audio thread, checked with `no_alloc`). Do not edit `crates/io`, `devices.rs`, `Shared::set_clock` or `run_internal_clock`: other sessions change them. Commands and settings only get additions; protocol and file version stay 1.

## Task 1: Tap points in the mixer
Files: `mixer/src/{params,mix,lib}.rs`, `dsp/src/gain.rs`, `mixer/tests/mixer.rs`
- [ ] Parameters `Recorder.ArmStrip[]`, `Recorder.ArmBus[]` (off), `Recorder.FileType` (0 WAV, 1 BWF, 2 AIFF), `Recorder.bitResolution` (16..32, default 24), `Recorder.Channel` (1..8, default 2), `Recorder.mode.MultiTrack` (on).
- [ ] `Taps { strips: Vec<Vec<Frame>>, a1: Vec<Frame> }`, `Taps::new(frames)`; `Mixer::process_tapped(inputs, outputs, Option<&mut Taps>)`. `process` calls it with `None`.
- [ ] A ninth `Bus` holds A1's own mix. It gets every A1 setting and runs only while A1 is armed or tapped. `ChannelDelay::clear` empties old sound when it starts.
- [ ] Tests: the strip tap has the EQ but not fader or mute; the A1 tap equals the A1 output without "Listen", and does not change with it.

## Task 2: Buffer between audio and disk
Files: new `engine/src/tap.rs`, `engine/src/graph.rs`
- [ ] `tap(sources: Vec<usize>, channels, frames) -> (Tap, TapReader)`; sources are slots 0-15. `Tap::push(taps, buses, n, rate)`. `TapReader::next(&mut [Vec<Frame>]) -> Option<Block { frames, rate, lost_before }>`.
- [ ] `Graph` gets a `Slot<Tap>`, `GraphEnds::recorder`, and `SlotEnd::collect()`.
- [ ] Tests: sound arrives exactly; a full buffer counts lost frames and later tracks stay aligned; pause; the graph with a tap never allocates.

## Task 3: Files of one recording
Files: `record/src/lib.rs` (`Spec::max_frames() -> u64`), new `engine/src/take.rs`
- [ ] `Take::create(folder, base, tracks, spec, multitrack)`, `write(blocks, rate)`, `silence(frames)`, `save()`, `finish()`. Names, " (2)", splitting at `max_frames`, rate conversion with `echoline_io::sinc::Sinc`.
- [ ] Tests: float files are bit-exact; mixed file; mono; split without a gap; rate change keeps pitch and length; an existing file stays; odd labels give valid names; a failed start leaves no files.

## Task 4: Recorder thread and commands
Files: new `engine/src/recorder.rs`, `engine/src/{core,requests,config,lib}.rs`, `engine/tests/recorder.rs`
- [ ] Commands `{"verb":"record","action":"start|stop|pause|resume"}` and `{"verb":"recorder","folder":text|null}`; `status` gets `recorder: {state, seconds, lost, files, folder, problem}`.
- [ ] Settings file: optional `recorder.folder`.
- [ ] Dropping the engine finishes the files before the clock stops.
- [ ] Tests: start/pause/stop over commands; nothing armed; second start; engine dropped while recording; folder survives a restart; a folder that cannot be created gives a clear error.

## Task 5: Docs and checks
- [ ] M13 rows in `ROADMAP-MIXER.md`, `CLAUDE.md` layout line, `AGENTS.md` if it lists the crates.
- [ ] `cargo fmt --check`, clippy with `-D warnings`, all tests in release, Linux target check.

## Review focus
1. Stop while A1's device hangs: the files must still be finished (2 s limit).
2. The disk fills up: clear message, files stay readable.
3. The label contains `/ : *` or ends with a dot.
4. The engine is closed while it records.
5. A recording starts right after the clock changed its rate.
