//! The files of one recording. Runs on the disk thread.

use crate::mp3::Mp3Writer;
use echoline_dsp::{CHANNELS, Frame};
use echoline_io::sinc::Sinc;
use echoline_record::{Container, Production, Spec, Writer};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind};
use std::path::{Path, PathBuf};

/// Data collected before Windows gets it.
const BUFFER: usize = 256 * 1024;
/// Highest number that a file name gets, as in "Mic (2).wav".
const MAX_COPIES: usize = 999;

/// Local time at the start of the recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    /// `yyyy-mm-dd`
    pub date: String,
    /// `hh:mm:ss`
    pub time: String,
    pub seconds_since_midnight: u32,
}

impl Moment {
    #[cfg(windows)]
    pub fn now() -> Self {
        // SAFETY: the call only returns a value.
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        Self {
            date: format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay),
            time: format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond),
            seconds_since_midnight: u32::from(t.wHour) * 3600 + u32::from(t.wMinute) * 60 + u32::from(t.wSecond),
        }
    }

    /// Only the tests run without Windows, so the date does not matter.
    #[cfg(not(windows))]
    pub fn now() -> Self {
        Self {
            date: "2000-01-01".into(),
            time: "00:00:00".into(),
            seconds_since_midnight: 0,
        }
    }

    /// Start of the file names: `2026-12-27 21-06-53`.
    pub fn stamp(&self) -> String {
        format!("{} {}", self.date, self.time.replace(':', "-"))
    }

    /// Moves the time backward by `seconds`, stepping across midnight if needed.
    pub fn shift_back(&self, seconds: u32) -> Self {
        if seconds == 0 {
            return self.clone();
        }
        let (mut y, mut m, mut d) = parse_date(&self.date).unwrap_or((2000, 1, 1));
        let mut s = self.seconds_since_midnight;
        let days = seconds / 86400;
        let rem = seconds % 86400;
        for _ in 0..days {
            (y, m, d) = prev_day(y, m, d);
        }
        if rem > s {
            (y, m, d) = prev_day(y, m, d);
            s = s + 86400 - rem;
        } else {
            s -= rem;
        }
        Self {
            date: format!("{y:04}-{m:02}-{d:02}"),
            time: format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60),
            seconds_since_midnight: s,
        }
    }
}

fn parse_date(date: &str) -> Option<(u32, u32, u32)> {
    let mut parts = date.split('-');
    let y = parts.next()?.parse().ok()?;
    let m = parts.next()?.parse().ok()?;
    let d = parts.next()?.parse().ok()?;
    Some((y, m, d))
}

fn prev_day(y: u32, m: u32, d: u32) -> (u32, u32, u32) {
    if d > 1 {
        return (y, m, d - 1);
    }
    let (py, pm) = if m == 1 { (y.saturating_sub(1), 12) } else { (y, m - 1) };
    let leap = py.is_multiple_of(4) && (!py.is_multiple_of(100) || py.is_multiple_of(400));
    let days = match pm {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    (py, pm, days)
}

/// A label as part of a file name: Windows does not allow every character.
pub fn file_label(label: &str) -> String {
    let s: String = label
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    s.trim().trim_end_matches(['.', ' ']).into()
}

/// Opens a new file, never an old one: `Mic.wav`, then `Mic (2).wav`.
fn create_new(folder: &Path, base: &str, extension: &str) -> io::Result<(PathBuf, File)> {
    for n in 1..=MAX_COPIES {
        let number = if n == 1 { String::new() } else { format!(" ({n})") };
        let path = folder.join(format!("{base}{number}.{extension}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            r => return r.map(|f| (path, f)),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "there are too many files with this name",
    ))
}

#[derive(Clone, Debug)]
pub enum Target {
    Pcm(Spec),
    Mp3 { rate: u32, channels: usize, kbps: u32 },
}

impl Target {
    pub fn rate(&self) -> u32 {
        match self {
            Self::Pcm(s) => s.rate,
            Self::Mp3 { rate, .. } => *rate,
        }
    }

    pub fn channels(&self) -> usize {
        match self {
            Self::Pcm(s) => s.channels,
            Self::Mp3 { channels, .. } => *channels,
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            Self::Pcm(s) => match s.container {
                Container::Aiff => "aiff",
                Container::Wav | Container::Bwf => "wav",
            },
            Self::Mp3 { .. } => "mp3",
        }
    }

    fn max_frames(&self) -> u64 {
        match self {
            Self::Pcm(s) => s.max_frames(),
            Self::Mp3 { .. } => u64::MAX,
        }
    }
}

enum FileWriter {
    Pcm(Writer<BufWriter<File>>),
    Mp3(Mp3Writer),
}

impl FileWriter {
    fn frames(&self) -> u64 {
        match self {
            Self::Pcm(w) => w.frames(),
            Self::Mp3(w) => w.frames(),
        }
    }

    fn write(&mut self, block: &[Frame]) -> io::Result<()> {
        match self {
            Self::Pcm(w) => w.write(block),
            Self::Mp3(w) => w.write(block),
        }
    }

    fn save(&mut self) -> io::Result<()> {
        match self {
            Self::Pcm(w) => {
                w.save_header()?;
                w.get_ref().get_ref().sync_data()
            }
            Self::Mp3(_) => Ok(()),
        }
    }

    fn finish(self) -> io::Result<()> {
        match self {
            Self::Pcm(w) => close(w),
            Self::Mp3(w) => w.finish(),
        }
    }
}

struct Track {
    /// File name without number and extension.
    base: String,
    writer: FileWriter,
}

/// Changes the sample rate of one track.
struct Convert {
    sinc: Sinc,
    /// Input frames per output frame, and the place of the next output frame.
    ratio: f64,
    at: f64,
}

impl Convert {
    fn new(from: u32, to: u32) -> Self {
        let ratio = f64::from(from) / f64::from(to);
        Self {
            sinc: Sinc::new(ratio),
            ratio,
            at: 0.0,
        }
    }

    fn run(&mut self, x: &[Frame]) -> Vec<Frame> {
        let mut out = Vec::with_capacity((x.len() as f64 / self.ratio) as usize + 2);
        for f in x {
            self.sinc.push(*f);
            while self.at < 1.0 {
                out.push(self.sinc.at(self.at));
                self.at += self.ratio;
            }
            self.at -= 1.0;
        }
        out
    }
}

pub struct Take {
    folder: PathBuf,
    target: Target,
    start: Moment,
    /// The labels go into one file, not into one each.
    mixed: bool,
    tracks: Vec<Track>,
    files: Vec<PathBuf>,
    /// Longest file in frames.
    pub(crate) limit: u64,
    /// A slow disk: extra time for each block.
    #[cfg(test)]
    pub(crate) delay: std::time::Duration,
    /// Frames in each track, over all its files.
    frames: u64,
    /// Optional stop limit in file frames.
    stop_at: Option<u64>,
    /// The rate that comes in when it is not the files' rate, and one converter per file.
    convert: Option<(u32, Vec<Convert>)>,
}

impl Take {
    /// Creates the files: one per name, or a single one named "Mix". If one cannot be created,
    /// none stays.
    pub fn create(
        folder: &Path,
        prefix: Option<&str>,
        start: &Moment,
        names: &[String],
        mixed: bool,
        target: &Target,
    ) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let mut take = Self {
            folder: folder.into(),
            limit: target.max_frames(),
            target: target.clone(),
            start: start.clone(),
            #[cfg(test)]
            delay: Default::default(),
            mixed,
            tracks: vec![],
            files: vec![],
            frames: 0,
            stop_at: None,
            convert: None,
        };
        let prefix = prefix.map(file_label).filter(|p| !p.is_empty());
        let stem = match &prefix {
            Some(p) => format!("{p} {}", start.stamp()),
            None => start.stamp(),
        };
        let mix = ["Mix".to_string()];
        for name in if mixed { &mix[..] } else { names } {
            let base = format!("{stem} {name}");
            match take.new_file(&base) {
                Ok(writer) => take.tracks.push(Track { base, writer }),
                Err(e) => {
                    let files = std::mem::take(&mut take.files);
                    drop(take); // closes the files
                    for f in files {
                        let _ = fs::remove_file(f);
                    }
                    return Err(e);
                }
            }
        }
        Ok(take)
    }

    fn new_file(&mut self, base: &str) -> io::Result<FileWriter> {
        let (path, file) = create_new(&self.folder, base, self.target.extension())?;
        self.files.push(path.clone());
        match &self.target {
            Target::Pcm(spec) => {
                let mut spec = spec.clone();
                spec.production = Production {
                    description: base.into(),
                    originator: "Echoline".into(),
                    date: self.start.date.clone(),
                    time: self.start.time.clone(),
                    start_frame: u64::from(self.start.seconds_since_midnight) * u64::from(spec.rate) + self.frames,
                };
                Ok(FileWriter::Pcm(Writer::new(
                    BufWriter::with_capacity(BUFFER, file),
                    spec,
                )?))
            }
            Target::Mp3 { rate, channels, kbps } => {
                drop(file);
                Ok(FileWriter::Mp3(Mp3Writer::new(&path, *rate, *channels, *kbps)?))
            }
        }
    }

    /// Makes the next file fail.
    #[cfg(test)]
    pub(crate) fn break_folder(&mut self) {
        self.folder.push("gone");
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn rate(&self) -> u32 {
        self.target.rate()
    }

    pub fn set_stop_after(&mut self, seconds: u64) {
        self.stop_at = (seconds > 0).then(|| seconds * u64::from(self.target.rate()));
    }

    pub fn stopped(&self) -> bool {
        self.stop_at.is_some_and(|limit| self.frames >= limit)
    }

    /// Adds sound: one equally long block per source. The blocks are used as work space.
    pub fn write(&mut self, blocks: &mut [Vec<Frame>], rate: u32) -> io::Result<()> {
        #[cfg(test)]
        std::thread::sleep(self.delay);
        if self.mixed {
            let (sum, others) = blocks.split_first_mut().expect("at least one source");
            for x in others {
                for (a, b) in sum.iter_mut().zip(x) {
                    for c in 0..CHANNELS {
                        a[c] += b[c];
                    }
                }
            }
        }
        if self.target.channels() == 1 {
            for f in blocks.iter_mut().flatten() {
                f[0] = 0.5 * (f[0] + f[1]);
            }
        }
        let blocks = &blocks[..self.tracks.len()];
        let target_rate = self.target.rate();
        if rate == target_rate {
            self.convert = None;
            return self.put(blocks);
        }
        if self.convert.as_ref().is_none_or(|c| c.0 != rate) {
            let new = || Convert::new(rate, target_rate);
            self.convert = Some((rate, self.tracks.iter().map(|_| new()).collect()));
        }
        let (_, converters) = self.convert.as_mut().expect("made above");
        let converted: Vec<Vec<Frame>> = converters.iter_mut().zip(blocks).map(|(c, x)| c.run(x)).collect();
        self.put(&converted)
    }

    /// Adds silence for sound that was lost, so that everything after it is at the right time.
    pub fn silence(&mut self, frames: u64, rate: u32) -> io::Result<()> {
        let mut left = frames * u64::from(self.target.rate()) / u64::from(rate);
        while left > 0 {
            let n = left.min(4096);
            self.put(&vec![vec![[0.0; CHANNELS]; n as usize]; self.tracks.len()])?;
            left -= n;
        }
        Ok(())
    }

    fn put(&mut self, blocks: &[Vec<Frame>]) -> io::Result<()> {
        let mut total = blocks[0].len();
        if let Some(limit) = self.stop_at {
            total = total.min(limit.saturating_sub(self.frames) as usize);
        }
        let mut at = 0;
        while at < total {
            let mut room = self.limit - self.tracks[0].writer.frames();
            if room == 0 {
                for t in 0..self.tracks.len() {
                    let base = self.tracks[t].base.clone();
                    let new = self.new_file(&base)?;
                    std::mem::replace(&mut self.tracks[t].writer, new).finish()?;
                }
                room = self.limit;
            }
            let n = room.min((total - at) as u64) as usize;
            for (t, x) in self.tracks.iter_mut().zip(blocks) {
                t.writer.write(&x[at..at + n])?;
            }
            self.frames += n as u64;
            at += n;
        }
        Ok(())
    }

    /// Makes everything so far safe against a crash or power loss.
    pub fn save(&mut self) -> io::Result<()> {
        for t in &mut self.tracks {
            t.writer.save()?;
        }
        Ok(())
    }

    /// Completes all files, also after an error in one of them. Gives the first error.
    pub fn finish(self) -> io::Result<()> {
        let results: Vec<_> = self.tracks.into_iter().map(|t| t.writer.finish()).collect();
        results.into_iter().collect()
    }
}

fn close(mut w: Writer<BufWriter<File>>) -> io::Result<()> {
    w.save_header()?;
    let file = w.finish()?.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_record::Depth;
    use echoline_testkit::{channel, noise, on_channels, sine, tone};

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("echoline-take-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            Self(p)
        }
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(&self.0)
                .map(|d| d.map(|e| e.unwrap().file_name().into_string().unwrap()).collect())
                .unwrap_or_default();
            v.sort();
            v
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn spec(container: Container, channels: usize) -> Target {
        Target::Pcm(Spec {
            container,
            depth: Depth::Float32,
            channels,
            rate: 48000,
            production: Production::default(),
        })
    }

    fn start() -> Moment {
        Moment {
            date: "2026-12-27".into(),
            time: "21:06:53".into(),
            seconds_since_midnight: 76013,
        }
    }

    fn sound(seed: u64, frames: usize) -> Vec<Frame> {
        noise(seed, 0.4, frames * 8).as_chunks::<8>().0.to_vec()
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    /// The samples of a float WAV or AIFF file: all bytes after the "data" or "SSND" header.
    fn read(path: &Path) -> Vec<f32> {
        let b = fs::read(path).unwrap();
        let big = &b[..4] == b"FORM";
        let find = |id: &[u8]| b.windows(4).position(|w| w == id).unwrap();
        let at = if big { find(b"SSND") + 16 } else { find(b"data") + 8 };
        let raw = b[at - if big { 12 } else { 4 }..][..4].try_into().unwrap();
        let len = if big {
            u32::from_be_bytes(raw) as usize - 8
        } else {
            u32::from_le_bytes(raw) as usize
        };
        assert_eq!(at + len, b.len(), "the header must have the final length");
        b[at..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&s| {
                if big {
                    f32::from_be_bytes(s)
                } else {
                    f32::from_le_bytes(s)
                }
            })
            .collect()
    }

    fn flat(x: &[Frame], channels: usize) -> Vec<f32> {
        x.iter().flat_map(|f| f[..channels].to_vec()).collect()
    }

    #[test]
    fn one_file_per_track_is_exact() {
        let dir = Folder::new("exact");
        let (a, b) = (sound(1, 1000), sound(2, 1000));
        let mut t = Take::create(
            &dir.0,
            None,
            &start(),
            &names(&["Mic", "A1"]),
            false,
            &spec(Container::Wav, 2),
        )
        .unwrap();
        for k in 0..10 {
            let part = |x: &[Frame]| x[k * 100..][..100].to_vec();
            t.write(&mut [part(&a), part(&b)], 48000).unwrap();
        }
        t.silence(5, 48000).unwrap();
        assert_eq!(t.frames(), 1005);
        let files = t.files().to_vec();
        t.finish().unwrap();
        assert_eq!(
            dir.names(),
            ["2026-12-27 21-06-53 A1.wav", "2026-12-27 21-06-53 Mic.wav"]
        );
        for (f, x) in files.iter().zip([a, b]) {
            let mut want = flat(&x, 2);
            want.extend([0.0; 10]);
            assert_eq!(read(f), want);
        }
    }

    #[test]
    fn mixed_and_mono() {
        let dir = Folder::new("mixed");
        let (a, b) = (sound(1, 500), sound(2, 500));
        let mut t = Take::create(
            &dir.0,
            None,
            &start(),
            &names(&["x", "y"]),
            true,
            &spec(Container::Wav, 1),
        )
        .unwrap();
        t.write(&mut [a.clone(), b.clone()], 48000).unwrap();
        let f = t.files()[0].clone();
        t.finish().unwrap();
        assert_eq!(dir.names(), ["2026-12-27 21-06-53 Mix.wav"]);
        for (i, v) in read(&f).into_iter().enumerate() {
            assert_eq!(v, 0.5 * ((a[i][0] + b[i][0]) + (a[i][1] + b[i][1])));
        }
    }

    #[test]
    fn a_full_file_continues_in_the_next_without_a_gap() {
        let dir = Folder::new("split");
        let x = sound(3, 1000);
        let mut t = Take::create(
            &dir.0,
            None,
            &start(),
            &names(&["A1", "B1"]),
            false,
            &spec(Container::Aiff, 2),
        )
        .unwrap();
        t.limit = 300;
        for part in x.chunks(170) {
            t.write(&mut [part.to_vec(), part.to_vec()], 48000).unwrap();
        }
        let files = t.files().to_vec();
        t.finish().unwrap();
        assert_eq!(files.len(), 8);
        for track in 0..2 {
            let all: Vec<f32> = files.iter().skip(track).step_by(2).flat_map(|f| read(f)).collect();
            assert_eq!(all, flat(&x, 2));
        }
        assert!(files[7].ends_with("2026-12-27 21-06-53 B1 (4).aiff"));
    }

    #[test]
    fn another_rate_keeps_pitch_and_length() {
        let dir = Folder::new("rate");
        let mut t = Take::create(&dir.0, None, &start(), &names(&["A1"]), false, &spec(Container::Wav, 2)).unwrap();
        for rate in [44100u32, 48000, 96000] {
            let x = on_channels(&sine(1000.0, 0.5, rate.into(), rate as usize), &[0, 1]);
            for part in x.chunks(441) {
                t.write(&mut [part.to_vec()], rate).unwrap();
            }
        }
        let f = t.files()[0].clone();
        t.finish().unwrap();
        let x: Vec<Frame> = read(&f)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| [s[0], s[1], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
            .collect();
        assert!(x.len().abs_diff(3 * 48000) <= 2, "{}", x.len());
        for second in 0..3 {
            let part = channel(&x[second * 48000 + 4800..][..38400], 1);
            assert!((tone(&part, 1000.0, 48000.0) - 0.5).abs() < 0.002);
        }
    }

    #[test]
    fn old_files_stay() {
        let dir = Folder::new("old");
        fs::create_dir_all(&dir.0).unwrap();
        let old = dir.0.join("2026-12-27 21-06-53 Mic.wav");
        fs::write(&old, "mine").unwrap();
        // Two tracks with the same label also get different files.
        let t = Take::create(
            &dir.0,
            None,
            &start(),
            &names(&["Mic", "Mic"]),
            false,
            &spec(Container::Wav, 2),
        )
        .unwrap();
        t.finish().unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"mine");
        assert_eq!(
            dir.names(),
            [
                "2026-12-27 21-06-53 Mic (2).wav",
                "2026-12-27 21-06-53 Mic (3).wav",
                "2026-12-27 21-06-53 Mic.wav"
            ]
        );
    }

    #[test]
    fn a_failed_start_leaves_no_files() {
        let dir = Folder::new("failed");
        let bad = names(&["Mic", "no/such/folder"]);
        assert!(Take::create(&dir.0, None, &start(), &bad, false, &spec(Container::Wav, 2)).is_err());
        assert!(dir.names().is_empty());
    }

    #[test]
    fn labels_become_valid_names() {
        for (label, name) in [
            ("Mic", "Mic"),
            (r#"a<b>c:d"e/f\g|h?i*j"#, "a_b_c_d_e_f_g_h_i_j"),
            (" Take 1... ", "Take 1"),
            ("..", ""),
            ("माइक", "माइक"),
        ] {
            assert_eq!(file_label(label), name);
        }
    }

    #[test]
    fn a_saved_file_is_complete_without_finish() {
        let dir = Folder::new("saved");
        let x = sound(4, 700);
        let mut t = Take::create(
            &dir.0,
            None,
            &start(),
            &names(&["Mic"]),
            false,
            &spec(Container::Bwf, 2),
        )
        .unwrap();
        t.write(&mut [x.clone()], 48000).unwrap();
        t.save().unwrap();
        assert_eq!(read(&t.files()[0]), flat(&x, 2));
    }

    #[test]
    fn prefix_and_stop_limit_work() {
        let dir = Folder::new("prefix");
        let x = sound(5, 1000);
        let mut t = Take::create(
            &dir.0,
            Some("Set: 1."),
            &start(),
            &names(&["Mic"]),
            false,
            &spec(Container::Wav, 2),
        )
        .unwrap();
        t.set_stop_after(0);
        assert!(!t.stopped());
        t.limit = 5000;
        t.stop_at = Some(350);
        t.write(&mut [x], 48000).unwrap();
        assert!(t.stopped());
        assert_eq!(t.frames(), 350);
        t.finish().unwrap();
        assert_eq!(dir.names(), ["Set_ 1 2026-12-27 21-06-53 Mic.wav"]);
    }

    #[test]
    fn shifting_back_crosses_midnight_and_leap_year() {
        let m = Moment {
            date: "2024-03-01".into(),
            time: "00:00:05".into(),
            seconds_since_midnight: 5,
        };
        let prev = m.shift_back(10);
        assert_eq!(
            (prev.date.as_str(), prev.time.as_str(), prev.seconds_since_midnight),
            ("2024-02-29", "23:59:55", 86395)
        );
    }
}
