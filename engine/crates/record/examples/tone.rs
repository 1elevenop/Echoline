//! Writes a 1 s, 1 kHz test tone in every format, to check them in other programs.
//! `cargo run --example tone -- <folder>`

use echoline_record::{Container, Depth, Production, Spec, Writer};
use echoline_testkit::{on_channels, sine};
use std::fs::File;
use std::io::BufWriter;

fn main() -> std::io::Result<()> {
    let dir = std::env::args().nth(1).expect("a folder");
    let x = on_channels(&sine(1000.0, 0.5, 48000.0, 48000), &[0, 1, 5]);
    for (container, ext) in [
        (Container::Wav, "wav"),
        (Container::Bwf, "bwf.wav"),
        (Container::Aiff, "aiff"),
    ] {
        for depth in [Depth::Int16, Depth::Int24, Depth::Float32] {
            for channels in [1, 2, 6] {
                let spec = Spec {
                    container,
                    depth,
                    channels,
                    rate: 48000,
                    production: Production::default(),
                };
                let file = BufWriter::new(File::create(format!("{dir}/{depth:?}-{channels}.{ext}"))?);
                let mut w = Writer::new(file, spec)?;
                w.write(&x)?;
                w.finish()?;
            }
        }
    }
    Ok(())
}
