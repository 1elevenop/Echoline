//! The whole mixer, rendered offline.

use echoline_mixer::params::{self, Kind};
use echoline_mixer::{BUSES, Controller, INSERT_CHANNELS, InsertIo, Mixer, STRIPS, State, Taps, create};
use echoline_testkit::*;

#[global_allocator]
static A: CheckedAlloc = CheckedAlloc;

const RATE: f64 = 48000.0;

fn new(settings: &[(&str, f32)]) -> (Controller, Mixer) {
    let (mut c, m) = create(State::default(), RATE as f32);
    for (n, v) in settings {
        c.set_by_name(n, *v).unwrap();
    }
    (c, m)
}

/// Renders in blocks of `size` frames; `strips` holds the inputs that are not silent.
fn render(m: &mut Mixer, strips: &[(usize, &[Frame])], size: usize) -> Vec<Vec<Frame>> {
    let total = strips[0].1.len();
    let silent = vec![[0.0; 8]; total];
    let input: [&[Frame]; STRIPS] =
        std::array::from_fn(|i| strips.iter().find(|s| s.0 == i).map_or(&silent[..], |s| s.1));
    let mut out = vec![vec![[0.0; 8]; total]; BUSES];
    for at in (0..total).step_by(size) {
        let end = total.min(at + size);
        let part = input.map(|x| &x[at..end]);
        let mut it = out.iter_mut();
        let mut o: [&mut [Frame]; BUSES] = std::array::from_fn(|_| &mut it.next().unwrap()[at..end]);
        no_alloc(|| m.process(&part, &mut o));
    }
    out
}

fn tone_db(x: &[Frame], c: usize, f: f64) -> f64 {
    db(tone(&channel(&x[x.len() / 2..], c), f, RATE))
}

#[test]
fn a_new_mixer_passes_audio_unchanged_to_a1_only() {
    let (_c, mut m) = new(&[]);
    let x = on_channels(&noise(1, 0.4, 9600), &[0, 1]);
    let out = render(&mut m, &[(0, &x)], 128);
    assert!(out[0][480..] == x[480..], "A1 is not bit-exact");
    assert!(out[1..].iter().flatten().flatten().all(|v| *v == 0.0));
    let x = on_channels(&noise(2, 0.4, 9600), &[0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(
        render(&mut m, &[(6, &x)], 128)[0] == x,
        "virtual strip is not bit-exact"
    );
}

#[test]
fn the_block_size_does_not_change_the_sound() {
    let x = on_channels(&noise(3, 0.5, 20000), &[0, 1]);
    let set = [
        ("Strip[0].Comp", 7.0),
        ("Strip[0].Gate", 5.0),
        ("Strip[0].EQ.on", 1.0),
        ("Strip[0].EQ.channel[0].cell[2].on", 1.0),
        ("Strip[0].EQ.channel[0].cell[2].gain", 9.0),
        ("Bus[0].Limit", -12.0),
        ("Option.LimTypeOut[0]", 1.0),
    ];
    let one = render(&mut new(&set).1, &[(0, &x)], 64);
    for size in [1, 37, 480, 20000] {
        let other = render(&mut new(&set).1, &[(0, &x)], size);
        let far = one[0]
            .iter()
            .flatten()
            .zip(other[0].iter().flatten())
            .fold(0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(far < 1e-6, "block {size}: {far}");
    }
}

#[test]
fn gains_submixes_mute_and_solo() {
    let a = on_channels(&sine(500.0, 0.1, RATE, 24000), &[0, 1]);
    let b = on_channels(&sine(2000.0, 0.1, RATE, 24000), &[0, 1]);
    let (mut c, mut m) = new(&[
        ("Strip[0].Gain", -6.0),
        ("Strip[0].GainLayer[5]", -10.0),
        ("Strip[0].B1", 1.0),
        ("Strip[1].B1", 1.0),
        ("Bus[5].Gain", 3.0),
    ]);
    let near = |x: f64, want: f64| assert!((x - want).abs() < 0.02, "{x:.3} dB, expected {want}");
    let out = render(&mut m, &[(0, &a), (1, &b)], 256);
    near(tone_db(&out[0], 0, 500.0), -26.0);
    near(tone_db(&out[5], 1, 500.0), -33.0);
    near(tone_db(&out[5], 1, 2000.0), -17.0);

    c.set_by_name("Strip[1].Solo", 1.0).unwrap();
    let out = render(&mut m, &[(0, &a), (1, &b)], 256);
    assert!(tone_db(&out[0], 0, 500.0) < -150.0);
    near(tone_db(&out[0], 0, 2000.0), -20.0);

    c.set_by_name("Strip[1].Mute", 1.0).unwrap();
    let out = render(&mut m, &[(0, &a), (1, &b)], 256);
    assert_eq!(out[0][23999], [0.0; 8]);

    c.set_by_name("Strip[1].Mute", 0.0).unwrap();
    c.set_by_name("Bus[0].Gain", -60.0).unwrap();
    let out = render(&mut m, &[(0, &a), (1, &b)], 256);
    assert_eq!(out[0][23999], [0.0; 8], "the bottom of a fader is silence");
}

#[test]
fn no_switch_clicks() {
    // At 200 Hz and 0.25 the sine moves 0.0065 per frame. A click is much larger.
    let x = on_channels(&sine(200.0, 0.25, RATE, 9600), &[0, 1]);
    for (name, value, strip, limit) in [
        ("Strip[0].Mute", 1.0, 0, 0.01),
        ("Strip[0].Gain", 12.0, 0, 0.04),
        ("Strip[0].A1", 0.0, 0, 0.01),
        ("Strip[0].Mono", 1.0, 0, 0.01),
        ("Strip[0].Pan_x", 0.5, 0, 0.01),
        ("Strip[1].Solo", 1.0, 0, 0.01),
        ("Strip[0].Comp", 10.0, 0, 0.03),
        ("Bus[0].Mute", 1.0, 0, 0.01),
        ("Bus[0].mode.Amix", 1.0, 0, 0.01),
        ("Bus[1].Monitor", 1.0, 0, 0.01),
        ("Bus[0].mode.Composite", 1.0, 0, 0.01),
        ("Bus[0].EQ.channel[0].Trim", 24.0, 0, 0.12),
        ("Bus[0].EQ.channel[0].Delay", 7.3, 0, 0.01),
        ("Strip[5].Mode", 14.0, 5, 0.01),
        ("Strip[5].EQGain1", 12.0, 5, 0.04),
        ("Strip[5].Pan_y", -0.5, 5, 0.01),
        ("Option.LimTypeOut[0]", 1.0, 0, 0.01),
        ("Strip[0].Reverb", 0.0, 0, 0.02),
        ("Strip[0].PostDelay", 0.0, 0, 0.02),
        ("Bus[0].ReturnReverb", 0.0, 0, 0.02),
        ("Fx.Reverb.On", 0.0, 0, 0.02),
        ("Fx.Reverb.Preset", 3.0, 0, 0.02),
        ("Fx.Reverb.PreDelay", 500.0, 0, 0.02),
        ("Fx.Delay.On", 0.0, 0, 0.02),
        ("Fx.Delay.Tap[0].Time", 33.0, 0, 0.02),
        ("Fx.Delay.Tap[1].Pan", -1.0, 0, 0.02),
        ("Option.InternalFx", 1.0, 0, 0.02),
        ("Patch.asio[0]", 4.0, 0, 0.02),
        ("Patch.OutA1[0]", 5.0, 0, 0.02),
        ("Patch.OutA2[0]", 5.0, 0, 0.02),
    ] {
        let fx = name.contains("Reverb") || name.contains("Delay") || name.contains("Internal");
        let on: &[(&str, f32)] = &[
            ("Strip[0].Reverb", 8.0),
            ("Strip[0].Delay", 8.0),
            ("Bus[0].ReturnReverb", 7.0),
            ("Bus[0].ReturnDelay", 7.0),
        ];
        let (mut c, mut m) = new(if fx && strip == 0 && !name.starts_with("Bus[0].EQ") {
            on
        } else {
            &[]
        });
        if fx {
            render(&mut m, &[(strip, &x)], 480); // fill the delay lines
        }
        let mut y = channel(&render(&mut m, &[(strip, &x)], 480)[0], 0);
        c.set_by_name(name, value).unwrap();
        y.extend(channel(&render(&mut m, &[(strip, &x)], 480)[0], 0));
        let step = max_step(&y[480..]);
        assert!(step < limit, "{name} clicks: {step}");
    }
}

#[test]
fn a1_plays_only_the_bus_that_somebody_listens_to() {
    let x = on_channels(&sine(500.0, 0.1, RATE, 24000), &[0, 1]);
    let y = on_channels(&sine(2000.0, 0.1, RATE, 24000), &[0, 1]);
    // Strip 1 plays on A1 only, strip 2 on B1 only; A2 is empty.
    let (mut c, mut m) = new(&[("Strip[1].A1", 0.0), ("Strip[1].B1", 1.0), ("Bus[0].Gain", -6.0)]);
    let both: &[(usize, &[Frame])] = &[(0, &x), (1, &y)];
    let level = |out: &[Vec<Frame>], bus: usize, f| tone_db(&out[bus], 0, f).round();
    let before = render(&mut m, both, 480);
    assert_eq!((level(&before, 0, 500.0), level(&before, 5, 2000.0)), (-26.0, -20.0));

    c.set_by_name("Bus[5].Monitor", 1.0).unwrap();
    let out = render(&mut m, both, 480);
    assert!(level(&out, 0, 500.0) < -100.0, "A1's own mix is still there");
    assert_eq!(level(&out, 0, 2000.0), -26.0, "A1's fader must still work");
    assert_eq!(level(&out, 5, 2000.0), -20.0, "the bus itself must not change");

    // One bus at a time.
    c.set_by_name("Bus[1].Monitor", 1.0).unwrap();
    assert_eq!(c.get_by_name("Bus[5].Monitor").unwrap(), 0.0);
    assert!(render(&mut m, both, 480)[0][480..].iter().flatten().all(|v| *v == 0.0));

    // Not in the settings file, so a restart plays A1's own mix.
    assert!(!c.state().to_json().contains("Monitor"));
    c.set_by_name("Bus[1].Monitor", 0.0).unwrap();
    render(&mut m, both, 480);
    assert_eq!(level(&render(&mut m, both, 480), 0, 500.0), -26.0);
}

/// Mixes `x` on strip 0 and gives A1's output and what the recorder gets.
fn tapped(m: &mut Mixer, x: &[Frame]) -> (Vec<Frame>, Taps) {
    let silent = vec![[0.0; 8]; x.len()];
    let input: [&[Frame]; STRIPS] = std::array::from_fn(|i| if i == 0 { x } else { &silent });
    let mut out = vec![silent.clone(); BUSES];
    let mut it = out.iter_mut();
    let mut o: [&mut [Frame]; BUSES] = std::array::from_fn(|_| &mut it.next().unwrap()[..]);
    let mut taps = Taps::new(x.len());
    no_alloc(|| m.process_tapped(&input, &mut o, Some(&mut taps)));
    (out.swap_remove(0), taps)
}

#[test]
fn six_band_eq_memories_switch_independently_on_strip_and_bus() {
    let (mut c, mut m) = new(&[("Strip[0].EQ.on", 1.0), ("Bus[0].EQ.on", 1.0)]);
    let x = on_channels(&sine(1000.0, 0.1, RATE, 24000), &[0, 1]);
    let mut listen = |expected: f64| {
        let out = render(&mut m, &[(0, &x)], 128);
        let left = tone_db(&out[0], 0, 1000.0);
        let right = tone_db(&out[0], 1, 1000.0);
        assert!((left - expected).abs() < 0.1, "left {left} dB, wanted {expected}");
        assert!((right + 20.0).abs() < 0.1, "right {right} dB, wanted -20");
    };

    // Six peaks at the same frequency add in dB. A missing band changes the measured gain.
    for (slot, gain) in [("Strip[0]", 1.0), ("Bus[0]", -2.0)] {
        for band in 0..6 {
            let cell = format!("{slot}.EQ.channel[0].cell[{band}]");
            c.set_by_name(&format!("{cell}.f"), 1000.0).unwrap();
            c.set_by_name(&format!("{cell}.gain"), gain).unwrap();
            c.set_by_name(&format!("{cell}.on"), 1.0).unwrap();
        }
    }
    listen(-26.0);
    c.set_by_name("Bus[0].EQ.AB", 1.0).unwrap();
    listen(-14.0);
    c.set_by_name("Strip[0].EQ.AB", 1.0).unwrap();
    listen(-20.0);
    c.set_by_name("Bus[0].EQ.AB", 0.0).unwrap();
    listen(-32.0);
    c.set_by_name("Strip[0].EQ.AB", 0.0).unwrap();
    listen(-26.0);
}

#[test]
fn the_recorder_gets_strips_before_the_fader() {
    let x = on_channels(&sine(1000.0, 0.1, RATE, 24000), &[0, 1]);
    let (_, mut m) = new(&[
        ("Strip[0].Gain", -20.0),
        ("Strip[0].Mute", 1.0),
        ("Strip[0].EQ.on", 1.0),
        ("Strip[0].EQ.channel[0].cell[3].f", 1000.0),
        ("Strip[0].EQ.channel[0].cell[3].gain", 6.0),
        ("Strip[0].EQ.channel[0].cell[3].on", 1.0),
    ]);
    let (a1, taps) = tapped(&mut m, &x);
    assert_eq!(a1[23999], [0.0; 8]);
    assert!((tone_db(&taps.strips[0], 0, 1000.0) + 14.0).abs() < 0.1);
    assert!((tone_db(&taps.strips[0], 1, 1000.0) + 20.0).abs() < 0.1);
}

#[test]
fn the_recorder_gets_a1_as_it_sounds_without_listening() {
    let x = on_channels(&sine(500.0, 0.3, RATE, 24000), &[0, 1]);
    let settings = [
        ("Recorder.ArmBus[0]", 1.0),
        ("Bus[0].Gain", -6.0),
        ("Bus[0].Limit", -18.0),
        ("Bus[0].EQ.channel[1].Delay", 12.0),
        ("Bus[0].EQ.channel[0].Trim", 3.0),
        ("Bus[0].Mono", 2.0),
        ("Option.LimTypeOut[0]", 1.0),
    ];
    let (mut c, mut m) = new(&settings);
    let (a1, taps) = tapped(&mut m, &x);
    assert!(peak(&channel(&a1, 0)) > 0.05);
    assert_eq!(taps.a1, a1);

    // A1 now plays the empty A2, and the recording goes on as before.
    let (_, mut same) = new(&settings);
    tapped(&mut same, &x);
    c.set_by_name("Bus[1].Monitor", 1.0).unwrap();
    let (a1, taps) = tapped(&mut m, &x);
    assert!(peak(&channel(&a1[12000..], 0)) < 1e-6);
    assert_eq!(taps.a1, tapped(&mut same, &x).1.a1);
}

#[test]
fn composite_patch_before_and_after_the_fader() {
    let a = on_channels(&sine(500.0, 0.1, RATE, 24000), &[1]);
    let b = on_channels(&sine(2000.0, 0.1, RATE, 24000), &[7]);
    // Channel 0 gets strip 1 right (input 4); channel 1 gets strip 7 channel 7 (input 34, the last one).
    let (mut c, mut m) = new(&[
        ("Bus[6].mode.Composite", 1.0),
        ("Patch.composite[0]", 4.0),
        ("Patch.composite[1]", 34.0),
        ("Strip[1].Gain", -12.0),
    ]);
    let out = render(&mut m, &[(1, &a), (7, &b)], 480);
    assert!((tone_db(&out[6], 0, 500.0) + 20.0).abs() < 0.02);
    assert!((tone_db(&out[6], 1, 2000.0) + 20.0).abs() < 0.02);
    c.set_by_name("Patch.PostFaderComposite", 1.0).unwrap();
    let out = render(&mut m, &[(1, &a), (7, &b)], 480);
    assert!((tone_db(&out[6], 0, 500.0) + 32.0).abs() < 0.02);
}

#[test]
fn eight_loud_strips_stay_below_the_limit() {
    let x: Vec<Vec<Frame>> = (0..8)
        .map(|i| on_channels(&noise(i + 10, 1.0, 9600), &[0, 1]))
        .collect();
    let strips: Vec<(usize, &[Frame])> = x.iter().enumerate().map(|(i, x)| (i, &x[..])).collect();
    let (mut c, mut m) = new(&[]);
    let top = |o: &[Vec<Frame>]| o[0].iter().flatten().fold(0f32, |m, v| m.max(v.abs()));
    assert!(top(&render(&mut m, &strips, 128)) <= 1.0);
    c.set_by_name("Option.OutLimiter", 0.0).unwrap();
    assert!(top(&render(&mut m, &strips, 128)) > 1.5);
}

#[test]
fn broken_input_does_not_stick() {
    let (_c, mut m) = new(&[
        ("Strip[0].EQ.on", 1.0),
        ("Strip[0].EQ.channel[0].cell[0].on", 1.0),
        ("Strip[0].EQ.channel[0].cell[0].gain", 6.0),
        ("Strip[0].Comp", 5.0),
    ]);
    let mut x = on_channels(&sine(500.0, 0.1, RATE, 4800), &[0, 1]);
    x[100] = [f32::NAN, f32::INFINITY, 0., 0., 0., 0., 0., f32::NAN];
    let out = render(&mut m, &[(0, &x)], 128);
    assert!(out.iter().flatten().flatten().all(|v| v.is_finite()));
    assert!(peak(&channel(&out[0][2400..], 0)) > 0.05);
}

#[test]
fn meters_show_and_reset() {
    let (c, mut m) = new(&[("Strip[2].Gain", -20.0)]);
    let x = on_channels(&sine(1000.0, 0.5, RATE, 4800), &[0]);
    render(&mut m, &[(2, &x)], 480);
    c.meters().take_strip_out(2);
    render(&mut m, &[(2, &x)], 480);
    let near = |v: f32, w: f32| assert!((v - w).abs() < 1e-3, "{v}, expected {w}");
    near(c.meters().take_strip_in(2)[0], 0.5);
    near(c.meters().take_strip_out(2)[0], 0.05);
    assert_eq!(c.meters().take_strip_in(2)[0], 0.0);
    assert_eq!(c.meters().frames(), 9600);
}

#[test]
fn every_parameter_at_its_limits_is_safe() {
    let x = on_channels(&noise(77, 1.0, 960), &[0, 1, 2, 3, 4, 5, 6, 7]);
    let all: Vec<(usize, &[Frame])> = (0..8).map(|i| (i, &x[..])).collect();
    for high in [false, true] {
        let (mut c, mut m) = new(&[]);
        for id in 0..params::count() as params::Id {
            let f = params::decode(id).0.family();
            let v = if high || f.kind == Kind::Bool { f.max } else { f.min };
            c.set(id, v).unwrap();
        }
        while c.flush() > 0 {
            render(&mut m, &all, 64);
        }
        for _ in 0..20 {
            let out = render(&mut m, &all, 960);
            assert!(out.iter().flatten().flatten().all(|v| v.is_finite() && v.abs() <= 1.0));
        }
    }
}

#[test]
fn a_scene_loads_while_the_audio_runs() {
    let (mut c, mut m) = new(&[]);
    let x = on_channels(&sine(500.0, 0.1, RATE, 24000), &[0, 1]);
    let mut scene = State::default();
    scene
        .set(params::find("Strip[0].Gain").unwrap(), -6.0, |_, _| {})
        .unwrap();
    c.load(&scene.to_json()).unwrap();
    assert!((tone_db(&render(&mut m, &[(0, &x)], 480)[0], 0, 500.0) + 26.0).abs() < 0.02);
    assert!(c.load("{").is_err());
    assert_eq!(c.get_by_name("Strip[0].Gain").unwrap(), -6.0);
}

#[test]
fn the_queue_can_fill_up_without_losing_the_newest_value() {
    let (mut c, mut m) = new(&[]);
    for i in 0..20000 {
        c.set_by_name("Strip[0].Gain", if i % 2 == 0 { -30.0 } else { -20.0 })
            .unwrap();
    }
    c.set_by_name("Strip[0].Gain", -6.0).unwrap();
    assert!(c.flush() > 0);
    let x = on_channels(&sine(500.0, 0.1, RATE, 24000), &[0, 1]);
    render(&mut m, &[(0, &x)], 480);
    assert_eq!(c.flush(), 0);
    render(&mut m, &[(0, &x)], 480);
    assert!((tone_db(&render(&mut m, &[(0, &x)], 480)[0], 0, 500.0) + 26.0).abs() < 0.02);
}

#[test]
fn effect_sends_and_returns() {
    // One click. The delay returns it on A2 only, 250 and 500 ms later.
    let mut x = vec![[0.0f32; 8]; 48000];
    x[4800] = [0.5, 0.5, 0., 0., 0., 0., 0., 0.];
    let set = [
        ("Strip[1].Delay", 10.0),
        ("Strip[1].A1", 0.0),
        ("Bus[1].ReturnDelay", 10.0),
        ("Strip[1].Gain", -60.0),
    ];
    let (mut c, mut m) = new(&set);
    // Post fader, and the fader is down: nothing.
    assert_eq!(peak(&channel(&render(&mut m, &[(1, &x)], 480)[1], 0)), 0.0);
    c.set_by_name("Strip[1].PostDelay", 0.0).unwrap();
    let silent = vec![[0.0f32; 8]; 480];
    render(&mut m, &[(1, &silent)], 480);
    let out = render(&mut m, &[(1, &x)], 480);
    let y = channel(&out[1], 0);
    assert!((y[4800 + 12000] - 0.5 * 0.7079).abs() < 1e-3 && (y[4800 + 24000] - 0.5 * 0.5012).abs() < 1e-3);
    assert_eq!(peak(&channel(&out[0], 0)), 0.0);
    // Another strip's solo silences the send.
    c.set_by_name("Strip[0].Solo", 1.0).unwrap();
    render(&mut m, &[(1, &silent)], 480);
    render(&mut m, &[(1, &vec![[0.0f32; 8]; 48000])], 480);
    assert_eq!(peak(&channel(&render(&mut m, &[(1, &x)], 480)[1], 0)), 0.0);
}

/// A constant marker on all eight channels, small enough not to touch the limiters.
const MARKER: Frame = [0.03, 0.06, 0.09, 0.12, 0.15, 0.18, 0.21, 0.24];

fn marker_frames(len: usize) -> Vec<Frame> {
    vec![MARKER; len]
}

fn near_frame(got: Frame, want: Frame, what: &str) {
    for c in 0..8 {
        assert!(
            (got[c] - want[c]).abs() < 1e-3,
            "{what}, channel {c}: {got:?}, expected {want:?}"
        );
    }
}

#[test]
fn bus_modes_follow_the_engine_parameter_values() {
    let x = marker_frames(4800);
    // Strip 6 (a virtual strip) carries all eight channels into B1 = Bus[5].
    let (mut c, mut m) = new(&[("Strip[6].A1", 0.0), ("Strip[6].B1", 1.0)]);
    // In the order of Bus[].mode: see ROADMAP-MIXER.md and BusModes in MixerModel.cs.
    let expected: [Frame; 14] = [
        MARKER,
        [0.153, 0.303, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],     // Mix down A
        [0.573, 0.663, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],     // Mix down B
        [0.03, 0.06, 0.03, 0.06, 0.03, 0.06, 0.03, 0.06], // Stereo repeat
        MARKER,                                           // Composite with no patch source
        [0.03, 0.06, 0.018, 0.045, -0.021, 0.021, -0.021, 0.021], // Up mix TV
        [0.03, 0.06, 0.0, 0.045, 0.0, 0.0, 0.0, 0.0],     // Up mix 2.1
        [0.03, 0.06, 0.0, 0.045, 0.03, 0.06, 0.0, 0.0],   // Up mix 4.1
        [0.03, 0.06, 0.0, 0.045, 0.03, 0.06, 0.03, 0.06], // Up mix 6.1
        [0.03, 0.03, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],       // Left only
        [0.06, 0.06, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],       // Right only
        [0.09, 0.09, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],       // Center only
        [0.12, 0.12, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],       // LFE only
        [0.15, 0.18, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],       // Rear only
    ];
    for (mode, want) in expected.iter().enumerate() {
        c.set_by_name("Bus[5].mode", mode as f32).unwrap();
        let out = render(&mut m, &[(6, &x)], 128);
        near_frame(out[5][4799], *want, &format!("Bus[5].mode={mode}"));
        assert_eq!(peak(&channel(&out[6], 0)), 0.0, "mode {mode} leaked to B2");
    }
}

#[test]
fn virtual_strip_modes_follow_the_engine_parameter_values() {
    let x = marker_frames(4800);
    // In the order of Strip[].Mode: normal, mono, repeat mono, then the bus modes except composite.
    let expected: [Frame; 15] = [
        MARKER,
        [0.045, 0.045, 0.09, 0.12, 0.165, 0.165, 0.225, 0.225], // Mono
        [0.03; 8],                                              // Repeat mono
        [0.03, 0.06, 0.03, 0.06, 0.03, 0.06, 0.03, 0.06],       // Stereo repeat
        [0.153, 0.303, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],           // Mix down A
        [0.573, 0.663, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],           // Mix down B
        [0.03, 0.06, 0.018, 0.045, -0.021, 0.021, -0.021, 0.021], // Up mix TV
        [0.03, 0.06, 0.0, 0.045, 0.0, 0.0, 0.0, 0.0],           // Up mix 2.1
        [0.03, 0.06, 0.0, 0.045, 0.03, 0.06, 0.0, 0.0],         // Up mix 4.1
        [0.03, 0.06, 0.0, 0.045, 0.03, 0.06, 0.03, 0.06],       // Up mix 6.1
        [0.03, 0.03, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],             // Left only
        [0.06, 0.06, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],             // Right only
        [0.09, 0.09, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],             // Center only
        [0.12, 0.12, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],             // LFE only
        [0.15, 0.18, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],             // Rear only
    ];
    for (mode, want) in expected.iter().enumerate() {
        let (_c, mut m) = new(&[("Strip[6].Mode", mode as f32)]);
        let out = render(&mut m, &[(6, &x)], 128);
        near_frame(out[0][4799], *want, &format!("Strip[6].Mode={mode}"));
        // Bus outputs other than A1 stay silent.
        assert!(out[1..].iter().flatten().flatten().all(|v| *v == 0.0));
    }
}

#[test]
fn voice_effects_stay_on_their_strip_and_report_their_latency() {
    let mut x = on_channels(&sine(500.0, 0.2, RATE, 24000), &[0, 1]);
    for f in &mut x {
        f[1] = -f[1]; // opposite sides, so binaural mixes them together
    }
    // Strip 0 plays on B1 (Bus[5]); strip 1 plays on A1. The same input goes to both.
    let base_route = [("Strip[0].A1", 0.0), ("Strip[0].B1", 1.0)];
    let run = |extra: &[(&str, f32)]| {
        let mut set: Vec<(&str, f32)> = base_route.to_vec();
        set.extend_from_slice(extra);
        let (_c, mut m) = new(&set);
        let out = render(&mut m, &[(0, &x), (1, &x)], 128);
        let latency = (m.latency_frames(0, 5), m.latency_frames(1, 0));
        (out, latency)
    };
    let (base, latency) = run(&[]);
    assert_eq!(latency, (0, 0));
    assert!(base[5].iter().flatten().any(|v| v.abs() > 0.01));
    assert!(base[0].iter().flatten().any(|v| v.abs() > 0.01));
    let cases: [(&[(&str, f32)], usize); 6] = [
        (&[("Strip[0].Denoiser", 5.0)], 480),
        (&[("Strip[0].Pitch.On", 1.0), ("Strip[0].Pitch.PitchValue", 5.0)], 0),
        (&[("Strip[0].Chorus", 1.0)], 0),
        (&[("Strip[0].Phaser", 1.0)], 0),
        (&[("Strip[0].Binaural", 1.0)], 0),
        (&[("Strip[0].Color", 4.0)], 0),
    ];
    for (settings, want_latency) in cases {
        let name = settings[0].0;
        let (out, latency) = run(settings);
        assert!(out[5] != base[5], "{name} did not change strip 0");
        assert!(out[0] == base[0], "{name} changed strip 1");
        assert_eq!(latency.1, 0, "{name} changed strip 1 latency");
        assert_eq!(latency.0, want_latency, "{name} latency");
    }
    // Bypass removes both the denoiser's delay and its effect.
    let (out, latency) = run(&[("Strip[0].Denoiser", 5.0), ("Strip[0].Denoiser.Bypass", 1.0)]);
    assert_eq!(latency, (0, 0));
    assert!(out[5] == base[5]);
    // Look-ahead limiters add their 5 ms line (239 frames at 48 kHz as built), for that strip and bus only.
    let (_, latency) = run(&[("Option.LimTypeIn[0]", 1.0), ("Option.LimTypeOut[5]", 1.0)]);
    assert_eq!(latency, (239 + 239, 0));

    // Karaoke acts only on the virtual strip it belongs to.
    let mid = on_channels(&sine(900.0, 0.3, RATE, 24000), &[0, 1]);
    let run_karaoke = |on: f32| {
        let (_c, mut m) = new(&[("Strip[6].A1", 0.0), ("Strip[6].B1", 1.0), ("Strip[6].Karaoke", on)]);
        render(&mut m, &[(6, &mid), (1, &mid)], 128)
    };
    let before = run_karaoke(0.0);
    let after = run_karaoke(1.0);
    assert!(after[5] != before[5], "Karaoke did not change strip 6");
    assert!(after[0] == before[0], "Karaoke changed strip 1");
}

#[test]
fn insert_replaces_enabled_channels_before_or_after_effects() {
    let n = 4800;
    let x = on_channels(&sine(1000.0, 0.25, RATE, n), &[0, 1]);
    let silent = vec![[0.0; 8]; n];
    let run = |post: bool, active: bool| {
        let set: [(&str, f32); 6] = [
            ("Strip[0].EQ.on", 1.0),
            ("Strip[0].EQ.channel[0].cell[2].on", 1.0),
            ("Strip[0].EQ.channel[0].cell[2].f", 1000.0),
            ("Strip[0].EQ.channel[0].cell[2].gain", 6.0),
            ("Patch.insert[0]", 1.0),
            ("Patch.PostFxInsert", f32::from(u8::from(post))),
        ];
        let (_c, mut m) = new(&set);
        let inputs: [&[Frame]; STRIPS] = std::array::from_fn(|i| if i == 0 { &x[..] } else { &silent[..] });
        let mut out = vec![vec![[0.0; 8]; n]; BUSES];
        let mut it = out.iter_mut();
        let mut o: [&mut [Frame]; BUSES] = std::array::from_fn(|_| &mut it.next().unwrap()[..]);
        let mut send = vec![[0.0; INSERT_CHANNELS]; n];
        let mut ret = vec![[0.0; INSERT_CHANNELS]; n];
        let ret_sine = sine(1000.0, 0.2, RATE, n);
        let post_sine = sine(1000.0, 0.5, RATE, n);
        for (t, frame) in ret.iter_mut().enumerate() {
            frame[0] = if post { post_sine[t] } else { ret_sine[t] };
        }
        let io = InsertIo {
            send: &mut send,
            ret: &ret,
            active,
        };
        no_alloc(|| m.process_with_player_and_insert(&inputs, None, &mut o, None, Some(io)));
        (out, send)
    };
    let frames = |x: &[[f32; INSERT_CHANNELS]], ch: usize| -> Vec<Frame> {
        x.iter()
            .map(|f| {
                let mut out = [0.0; 8];
                out[0] = f[ch];
                out
            })
            .collect()
    };
    let pre = run(false, true);
    // The left channel is replaced by the return before the strip effects; EQ then lifts it 6 dB.
    let boosted = |a: f64| 20.0 * (a * 10f64.powf(6.0 / 20.0)).log10();
    assert!((tone_db(&pre.0[0], 0, 1000.0) - boosted(0.2)).abs() < 0.15);
    // The untouched right channel keeps the dry input.
    assert!((tone_db(&pre.0[0], 1, 1000.0) + 12.04).abs() < 0.1);
    // The send carries the dry input before the effects.
    for t in 2400..n {
        assert_eq!(pre.1[t][0], x[t][0]);
    }

    let post = run(true, true);
    // After effects the send carries the EQ-boosted signal, and the return replaces it.
    let sent = frames(&post.1, 0);
    assert!(
        (tone_db(&sent, 0, 1000.0) + 12.04 - 6.0).abs() < 0.15,
        "post send {} dB",
        tone_db(&sent, 0, 1000.0)
    );
    assert!((tone_db(&post.0[0], 0, 1000.0) - 20.0 * 0.5f64.log10()).abs() < 0.15);

    // With no host connected the signal passes through unchanged and nothing is sent.
    let off = run(false, false);
    assert!(off.1.iter().all(|f| f.iter().all(|&v| v == 0.0)));
    assert!((tone_db(&off.0[0], 0, 1000.0) + 12.04 - 6.0).abs() < 0.15);

    // Insert channel 33 is virtual strip 7 channel 7; channel 10 is virtual strip 5 channel 0.
    let mut v7 = vec![[0.0; 8]; n];
    let s = sine(1000.0, 0.25, RATE, n);
    for (i, f) in v7.iter_mut().enumerate() {
        f[7] = s[i];
    }
    let (_c, mut m) = new(&[("Strip[7].A1", 1.0), ("Patch.insert[33]", 1.0)]);
    let inputs: [&[Frame]; STRIPS] = std::array::from_fn(|i| if i == 7 { &v7[..] } else { &silent[..] });
    let mut out = vec![vec![[0.0; 8]; n]; BUSES];
    let mut it = out.iter_mut();
    let mut o: [&mut [Frame]; BUSES] = std::array::from_fn(|_| &mut it.next().unwrap()[..]);
    let mut send = vec![[0.0; INSERT_CHANNELS]; n];
    let mut ret = vec![[0.0; INSERT_CHANNELS]; n];
    for frame in &mut ret {
        frame[33] = 0.125;
    }
    let io = InsertIo {
        send: &mut send,
        ret: &ret,
        active: true,
    };
    no_alloc(|| m.process_with_player_and_insert(&inputs, None, &mut o, None, Some(io)));
    for (t, f) in send[2400..].iter().enumerate() {
        assert_eq!(f[33], s[2400 + t]);
    }
    assert!(channel(&out[0], 7)[2400..].iter().all(|&v| v == 0.125));
    assert_eq!(send[100][10], 0.0, "channel 10 was not enabled");
}

#[test]
fn player_routes_to_buses_and_scales_gain() {
    let (mut c, mut m) = new(&[("Recorder.B1", 1.0), ("Recorder.gain", -6.0)]);
    let x = on_channels(&sine(1000.0, 0.25, RATE, 24000), &[0, 1]);
    let silent = vec![[0.0; 8]; x.len()];
    let inputs: [&[Frame]; STRIPS] = std::array::from_fn(|_| &silent[..]);
    let mut out: Vec<Vec<Frame>> = (0..BUSES).map(|_| vec![[0.0; 8]; x.len()]).collect();
    let mut it = out.iter_mut();
    let mut o: [&mut [Frame]; BUSES] = std::array::from_fn(|_| &mut it.next().unwrap()[..]);
    no_alloc(|| m.process_with_player(&inputs, Some(&x), &mut o, None));

    // A1 and B1 play at -6 dB (~ -18 dB from 0.25 peak); A2 is silent.
    assert!((tone_db(&out[0], 0, 1000.0) + 18.0).abs() < 0.1);
    assert!((tone_db(&out[5], 1, 1000.0) + 18.0).abs() < 0.1);
    assert_eq!(peak(&channel(&out[1], 0)), 0.0);

    // Turning Recorder.A1 off ramps down smoothly without clicking.
    c.set_by_name("Recorder.A1", 0.0).unwrap();
    let inputs: [&[Frame]; STRIPS] = std::array::from_fn(|_| &silent[..4800]);
    let mut tail = vec![vec![[0.0; 8]; 4800]; BUSES];
    let mut it = tail.iter_mut();
    let mut o: [&mut [Frame]; BUSES] = std::array::from_fn(|_| &mut it.next().unwrap()[..]);
    no_alloc(|| m.process_with_player(&inputs, Some(&x[..4800]), &mut o, None));
    assert!(max_step(&channel(&tail[0], 0)) < 0.05);
    assert!(peak(&channel(&tail[0][1000..], 0)) < 1e-6);
}
