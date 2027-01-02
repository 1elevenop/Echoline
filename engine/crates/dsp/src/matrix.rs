//! 8 x 8 channel matrices: bus modes, mono, swap, 5.1 pan and centre mute.
//! They are all plain matrices, so they combine by multiplication and change without clicks.

use crate::gain::Ramp;
use crate::{CHANNELS, Frame};

const FL: usize = 0;
const FR: usize = 1;
const FC: usize = 2;
const LFE: usize = 3;
const RL: usize = 4;
const RR: usize = 5;
const SL: usize = 6;
const SR: usize = 7;

/// `m[out][in]`: how much of each input channel reaches each output channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [[f32; CHANNELS]; CHANNELS]);

impl Matrix {
    pub fn identity() -> Self {
        let mut m = [[0.0; CHANNELS]; CHANNELS];
        for c in 0..CHANNELS {
            m[c][c] = 1.0;
        }
        Self(m)
    }

    fn from(cells: &[(usize, usize, f32)]) -> Self {
        let mut m = [[0.0; CHANNELS]; CHANNELS];
        for &(out, input, gain) in cells {
            m[out][input] += gain;
        }
        Self(m)
    }

    /// First `self`, then `next`.
    pub fn then(&self, next: &Self) -> Self {
        let mut m = [[0.0; CHANNELS]; CHANNELS];
        for o in 0..CHANNELS {
            for i in 0..CHANNELS {
                m[o][i] = (0..CHANNELS).map(|k| next.0[o][k] * self.0[k][i]).sum();
            }
        }
        Self(m)
    }
}

/// The 14 bus modes. `Composite` is a source, not a matrix: the mixer fills the bus from the
/// composite patch, and the channels then pass unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusMode {
    Normal,
    MixDownA,
    MixDownB,
    StereoRepeat,
    Composite,
    UpMixTv,
    UpMix21,
    UpMix41,
    UpMix61,
    LeftOnly,
    RightOnly,
    CenterOnly,
    LfeOnly,
    RearOnly,
}

impl BusMode {
    pub const ALL: [Self; 14] = [
        Self::Normal,
        Self::MixDownA,
        Self::MixDownB,
        Self::StereoRepeat,
        Self::Composite,
        Self::UpMixTv,
        Self::UpMix21,
        Self::UpMix41,
        Self::UpMix61,
        Self::LeftOnly,
        Self::RightOnly,
        Self::CenterOnly,
        Self::LfeOnly,
        Self::RearOnly,
    ];

    pub fn matrix(self) -> Matrix {
        let mix_down = |sides: f32| {
            Matrix::from(&[
                (FL, FL, 1.0),
                (FL, FC, 0.7),
                (FL, LFE, 1.0),
                (FL, RL, 1.0),
                (FL, SL, sides),
                (FR, FR, 1.0),
                (FR, FC, 0.7),
                (FR, LFE, 1.0),
                (FR, RR, sides),
                (FR, SR, 1.0),
            ])
        };
        let both = |c: usize| Matrix::from(&[(FL, c, 1.0), (FR, c, 1.0)]);
        match self {
            Self::Normal | Self::Composite => Matrix::identity(),
            // A: rear and side out of phase (a surround feeling in stereo). B: in phase.
            Self::MixDownA => mix_down(-1.0),
            Self::MixDownB => mix_down(1.0),
            Self::StereoRepeat => Matrix::from(&std::array::from_fn::<_, CHANNELS, _>(|c| (c, c % 2, 1.0))),
            Self::UpMixTv => Matrix::from(&[
                (FL, FL, 1.0),
                (FR, FR, 1.0),
                (FC, FL, 0.2),
                (FC, FR, 0.2),
                (LFE, FL, 0.5),
                (LFE, FR, 0.5),
                (RL, FL, 0.7),
                (RL, FR, -0.7),
                (SL, FL, 0.7),
                (SL, FR, -0.7),
                (RR, FR, 0.7),
                (RR, FL, -0.7),
                (SR, FR, 0.7),
                (SR, FL, -0.7),
            ]),
            // The arrays are written out: building matrices must not allocate in the audio callback.
            Self::UpMix21 => Matrix::from(&[(FL, FL, 1.0), (FR, FR, 1.0), (LFE, FL, 0.5), (LFE, FR, 0.5)]),
            Self::UpMix41 => Matrix::from(&[
                (FL, FL, 1.0),
                (FR, FR, 1.0),
                (LFE, FL, 0.5),
                (LFE, FR, 0.5),
                (RL, FL, 1.0),
                (RR, FR, 1.0),
            ]),
            Self::UpMix61 => Matrix::from(&[
                (FL, FL, 1.0),
                (FR, FR, 1.0),
                (LFE, FL, 0.5),
                (LFE, FR, 0.5),
                (RL, FL, 1.0),
                (RR, FR, 1.0),
                (SL, FL, 1.0),
                (SR, FR, 1.0),
            ]),
            Self::LeftOnly => both(FL),
            Self::RightOnly => both(FR),
            Self::CenterOnly => both(FC),
            Self::LfeOnly => both(LFE),
            Self::RearOnly => Matrix::from(&[(FL, RL, 1.0), (FR, RR, 1.0)]),
        }
    }
}

/// Mono: each left/right pair becomes its average. Centre and LFE stay.
pub fn mono() -> Matrix {
    let mut m = Matrix::identity();
    for (l, r) in [(FL, FR), (RL, RR), (SL, SR)] {
        for o in [l, r] {
            m.0[o][l] = 0.5;
            m.0[o][r] = 0.5;
        }
    }
    m
}

/// The first channel on all 8.
pub fn repeat_mono() -> Matrix {
    Matrix::from(&std::array::from_fn::<_, CHANNELS, _>(|c| (c, FL, 1.0)))
}

/// Front left and right change places.
pub fn swap_front() -> Matrix {
    let mut m = Matrix::identity();
    m.0[FL][FL] = 0.0;
    m.0[FR][FR] = 0.0;
    m.0[FL][FR] = 1.0;
    m.0[FR][FL] = 1.0;
    m
}

/// Mutes the centre channel (film dialogue).
pub fn mute_center() -> Matrix {
    let mut m = Matrix::identity();
    m.0[FC][FC] = 0.0;
    m
}

/// `x` -0.5 (left) .. 0.5 (right): lowers the other side. The centre position changes nothing.
pub fn balance(x: f32) -> Matrix {
    let mut m = Matrix::identity();
    let (left, right) = ((1.0 - 2.0 * x).clamp(0.0, 1.0), (1.0 + 2.0 * x).clamp(0.0, 1.0));
    for c in [FL, RL, SL] {
        m.0[c][c] = left;
    }
    for c in [FR, RR, SR] {
        m.0[c][c] = right;
    }
    m
}

/// 5.1 pan: `x` as in [`balance`]; `y` -0.5 (rear) .. 0.5 (front) moves the sound between the
/// front and rear pairs instead of only making one of them quieter.
pub fn pan_surround(x: f32, y: f32) -> Matrix {
    let to_rear = (-2.0 * y).clamp(0.0, 1.0);
    let to_front = (2.0 * y).clamp(0.0, 1.0);
    let mut m = Matrix::identity();
    for (front, rear) in [(FL, RL), (FR, RR)] {
        m.0[front][front] = 1.0 - to_rear;
        m.0[rear][front] = to_rear;
        m.0[rear][rear] = 1.0 - to_front;
        m.0[front][rear] = to_front;
    }
    m.0[FC][FC] = 1.0 - to_rear;
    m.0[RL][FC] = to_rear * 0.7;
    m.0[RR][FC] = to_rear * 0.7;
    m.then(&balance(x))
}

/// Applies a matrix; a new matrix fades in over the ramp time.
pub struct MatrixStage {
    now: Matrix,
    to: Matrix,
    next: Matrix,
    fade: Ramp,
    rate: f32,
}

#[inline]
fn apply(m: &Matrix, f: &Frame) -> Frame {
    // Column by column: the compiler turns the inner loop into vector instructions.
    let mut out = [0.0; CHANNELS];
    for i in 0..CHANNELS {
        let x = f[i];
        for o in 0..CHANNELS {
            out[o] += m.0[o][i] * x;
        }
    }
    out
}

impl MatrixStage {
    pub fn new(rate: f32) -> Self {
        let id = Matrix::identity();
        Self {
            now: id,
            to: id,
            next: id,
            fade: Ramp::new(0.0, rate),
            rate,
        }
    }

    pub fn set(&mut self, m: Matrix) {
        self.next = m;
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        if self.fade.settled() && self.now != self.next {
            self.to = self.next;
            self.fade = Ramp::new(0.0, self.rate);
            self.fade.set(1.0);
        }
        if self.fade.settled() {
            if self.now != Matrix::identity() {
                for f in block {
                    *f = apply(&self.now, f);
                }
            }
            return;
        }
        for f in block {
            let k = self.fade.advance();
            let (a, b) = (apply(&self.now, f), apply(&self.to, f));
            for c in 0..CHANNELS {
                f[c] = a[c] + k * (b[c] - a[c]);
            }
        }
        if self.fade.settled() {
            self.now = self.to;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN: Frame = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];

    fn check(m: Matrix, want: Frame) {
        let got = apply(&m, &IN);
        for c in 0..CHANNELS {
            assert!(
                (got[c] - want[c]).abs() < 1e-6,
                "channel {c}: {got:?}, expected {want:?}"
            );
        }
    }

    #[test]
    fn bus_modes_follow_the_table_in_the_roadmap() {
        use BusMode::*;
        check(Normal.matrix(), IN);
        let down = 0.21 + 0.4;
        check(
            MixDownA.matrix(),
            [0.1 + down + 0.5 - 0.7, 0.2 + down - 0.6 + 0.8, 0., 0., 0., 0., 0., 0.],
        );
        check(
            MixDownB.matrix(),
            [0.1 + down + 0.5 + 0.7, 0.2 + down + 0.6 + 0.8, 0., 0., 0., 0., 0., 0.],
        );
        check(StereoRepeat.matrix(), [0.1, 0.2, 0.1, 0.2, 0.1, 0.2, 0.1, 0.2]);
        check(UpMixTv.matrix(), [0.1, 0.2, 0.06, 0.15, -0.07, 0.07, -0.07, 0.07]);
        check(UpMix21.matrix(), [0.1, 0.2, 0., 0.15, 0., 0., 0., 0.]);
        check(UpMix41.matrix(), [0.1, 0.2, 0., 0.15, 0.1, 0.2, 0., 0.]);
        check(UpMix61.matrix(), [0.1, 0.2, 0., 0.15, 0.1, 0.2, 0.1, 0.2]);
        for (mode, l, r) in [(LeftOnly, 0.1, 0.1), (RightOnly, 0.2, 0.2), (CenterOnly, 0.3, 0.3)] {
            check(mode.matrix(), [l, r, 0., 0., 0., 0., 0., 0.]);
        }
        check(LfeOnly.matrix(), [0.4, 0.4, 0., 0., 0., 0., 0., 0.]);
        check(RearOnly.matrix(), [0.5, 0.6, 0., 0., 0., 0., 0., 0.]);
    }

    #[test]
    fn strip_tools() {
        check(mono(), [0.15, 0.15, 0.3, 0.4, 0.55, 0.55, 0.75, 0.75]);
        check(swap_front(), [0.2, 0.1, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8]);
        check(mute_center(), [0.1, 0.2, 0., 0.4, 0.5, 0.6, 0.7, 0.8]);
        check(balance(0.5), [0., 0.2, 0.3, 0.4, 0., 0.6, 0., 0.8]);
        check(pan_surround(0.0, 0.0), IN);
        check(
            pan_surround(0.0, -0.5),
            [0., 0., 0., 0.4, 0.1 + 0.5 + 0.21, 0.2 + 0.6 + 0.21, 0.7, 0.8],
        );
        check(pan_surround(-0.5, 0.5), [0.6, 0., 0.3, 0.4, 0., 0., 0.7, 0.]);
        check(
            mono().then(&swap_front()),
            [0.15, 0.15, 0.3, 0.4, 0.55, 0.55, 0.75, 0.75],
        );
    }

    #[test]
    fn a_change_is_smooth_and_ends_exact() {
        let mut s = MatrixStage::new(48000.0);
        s.set(swap_front());
        let mut x = vec![IN; 480];
        for part in x.chunks_mut(64) {
            s.process(part);
        }
        assert!(x.windows(2).all(|w| (w[1][0] - w[0][0]).abs() < 0.001));
        assert_eq!(x[479][0], 0.2);
    }
}
