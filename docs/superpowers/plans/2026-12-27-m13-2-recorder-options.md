# M13 PR 2: Pre-record buffer, stop timer, file name rules, file sample rate. Implementation plan

**Goal:** add pre-record roll, timed stop, file name prefix, and selectable file sample rate to the disk recorder.
**Spec:** [2026-12-27-m13-recorder-design.md](../specs/2026-12-27-m13-recorder-design.md)
**Execution:** one step, then verification with `cargo fmt`, `cargo clippy`, and release tests.

**Constraints:** engine rules in `CLAUDE.md` (no allocation or lock on the audio thread, checked with `no_alloc`). Do not edit `crates/io`, `devices.rs`, `Shared::set_clock` or `run_internal_clock`. Commands and settings only get additions; protocol and file version stay 1.

## Design choices (for approval)
- **`Recorder.samplerate`:** `Int`, `0..192000` Hz, default `0` (= follow the mix rate). Explicit rates match `Option.sr` (`44100`, `48000`, `88200`, `96000`, `176400`, `192000`); any other non-zero rate returns a clear error on start.
- **`Recorder.StopAfter`:** `Int`, `0..86400` seconds, default `0` (= off). Measured in exact recorded frames (`seconds * file_rate`) on the disk thread so wall-clock jitter never cuts early or late.
- **`Recorder.PreRecord`:** `Int`, `0..30` seconds, default `0` (= off). When `> 0` and at least one strip/bus is armed, the engine keeps a rolling RAM buffer on a background pre-roll thread (never on the audio thread) and prepends it on `start`, shifting `Moment` back by the buffered duration. Memory obeys the 256 MB cap.
- **`Recorder.Prefix`:** text (like `folder`, not in `params.rs`), default empty. Set via `{"verb":"recorder","prefix":...|null}` (the `"recorder"` command accepts `folder`, `prefix`, or both), persisted in `mixer.json` under `recorder.prefix`, and shown in `status.recorder.prefix`. Sanitized via `file_label`; non-empty prefix produces `<Prefix> YYYY-MM-DD HH-MM-SS <Track>.ext`. Existing files still get ` (2)`, etc.

## Task 1: Parameters and saved config
Files: `mixer/src/params.rs`, `engine/src/config.rs`, `engine/src/requests.rs`, `engine/src/core.rs`
- [ ] Add `RecPreRecord` (`Recorder.PreRecord`, `0..30`, default `0`, `"s"`), `RecStopAfter` (`Recorder.StopAfter`, `0..86400`, default `0`, `"s"`), and `RecRate` (`Recorder.samplerate`, `0..192000`, default `0`, `"Hz"`) to `params.rs`.
- [ ] Add `record_prefix: Option<String>` to `Saved` (`recorder.prefix` in `mixer.json`), `Engine::set_recording_prefix`, and `check_prefix` (trimmed, sanitized, max 80 chars, `null` = none).
- [ ] Extend `"recorder"` command to accept `folder` and/or `prefix` (requiring at least one, rejecting unknown keys), and include `"prefix"` in `status().recorder`.
- [ ] Tests: valid/invalid `Recorder.samplerate` and `prefix`, `mixer.json` round-trip.

## Task 2: File sample rate, prefix, and stop timer
Files: `engine/src/take.rs`, `engine/src/recorder.rs`, `engine/tests/recorder.rs`
- [ ] `recorder::spec`: resolve `RecRate == 0` to mix rate, validate allowed rates (`44100, 48000, 88200, 96000, 176400, 192000`), and pass to `Take::create` (reusing `Take::Convert` / `Sinc` when mix rate != file rate).
- [ ] `Take::create`: prepend sanitized `prefix` when non-empty; `Take::truncate` or `Disk::record` stops cleanly at exact `stop_after` frames and finishes files (`state` -> `"stopped"`).
- [ ] Tests: recording a 48 kHz mix to a 44.1 kHz file keeps pitch and duration; prefix naming + sanitization + no overwrite; `StopAfter` stops automatically at the exact frame count.

## Task 3: Pre-record buffer
Files: `engine/src/recorder.rs`, `engine/src/core.rs`, `engine/tests/recorder.rs`
- [ ] Add `PreRoll` state in `Recorder`: when idle with `PreRecord > 0` and armed slots, hold a `Tap` in `Graph` and drain into a bounded ring of `Frame` blocks on a non-audio thread (refreshing from `housekeeping` when `PreRecord`, armed slots, or `RecChannels` change; tearing down on `Drop` or when `PreRecord == 0`).
- [ ] On `start`, atomically hand the buffered audio + adjusted start `Moment` into `Take` before continuing live recording, keeping `no_alloc` intact on the audio thread.
- [ ] Tests: audio played *before* `record start` appears in the saved file with exact length; changing armed tracks or `PreRecord` refreshes cleanly; `PreRecord == 0` leaves no tap active when idle.

## Task 4: Docs and checks
- [ ] Update `ROADMAP-MIXER.md` M13 status row.
- [ ] Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `.\tools\build-engine.ps1`.

## Review focus
1. Audio thread never allocates, locks, or touches disk during pre-roll, start transition, or auto-stop.
2. `StopAfter` auto-stop leaves `Recorder` ready for a subsequent `start` or `stop` without errors.
3. Pre-roll + sample-rate conversion keeps timestamps/BWF `start_frame` and track alignment consistent.
4. `Prefix` with illegal Windows characters or trailing dots still produces safe, non-overwriting file names.
