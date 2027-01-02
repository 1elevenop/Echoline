//! `echoline-engine`                      runs the engine until it is asked to stop
//! `echoline-engine --ask '{"verb":"status"}'`   sends one command to the running engine
//!
//! For tests: `--data <folder>` keeps the settings there, and `--name <text>` runs a second,
//! separate engine.
//!
//! Exit codes: 0 done, 1 error, 2 an engine already runs.

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    let mut ask = None;
    let mut name = String::new();
    let mut data = std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join("Echoline"));
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let value = args.next();
        match (a.as_str(), value) {
            ("--ask", Some(v)) => ask = Some(v),
            ("--data", Some(v)) => data = Some(v.into()),
            ("--name", Some(v)) if v.chars().all(|c| c.is_ascii_alphanumeric()) => name = format!("-{v}"),
            _ => {
                eprintln!("Usage: echoline-engine [--ask <json>] [--data <folder>] [--name <text>]");
                return ExitCode::FAILURE;
            }
        }
    }
    match run(ask, &name, data) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn run(ask: Option<String>, name: &str, data: Option<std::path::PathBuf>) -> Result<ExitCode, String> {
    use echoline_engine::core::Engine;
    use echoline_engine::levels::Page;
    use echoline_engine::pipe::{LevelsMemory, Server, ask as send, levels_name, pipe_name};
    use std::sync::atomic::Ordering::Relaxed;
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};

    let pipe = pipe_name(name);
    if let Some(request) = ask {
        let answer = send(&pipe, &request).map_err(|e| format!("The engine does not answer: {e}"))?;
        println!("{answer}");
        return Ok(if answer.contains("\"ok\":true") {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    // The pipe comes first: it also makes sure that only one engine runs.
    let server = match Server::new(&pipe) {
        Err(e) if [ERROR_ACCESS_DENIED.to_hresult(), ERROR_PIPE_BUSY.to_hresult()].contains(&e.code()) => {
            eprintln!("An Echoline engine already runs.");
            return Ok(ExitCode::from(2));
        }
        r => r.map_err(|e| format!("Cannot open the command pipe: {}", e.message()))?,
    };
    let data = data.ok_or("There is no APPDATA folder for the settings.")?;
    let (engine, warning) = Engine::start(&data).map_err(|e| format!("Cannot start the audio threads: {e}"))?;
    if let Some(w) = warning {
        eprintln!("{w} The old file is now mixer.bad.json.");
    }
    // Without the levels page the sound still works.
    let memory = LevelsMemory::new(&levels_name(name))
        .map_err(|e| eprintln!("No level meters: {}", e.message()))
        .ok();
    std::thread::scope(|s| {
        s.spawn(|| server.run(&engine));
        let mut page = memory.as_ref().map(|m| Page::new(m.words()));
        engine.housekeeping(|shared| {
            if let Some(p) = &mut page {
                let meters = shared.control().meters().clone();
                p.update(&meters, shared.rate.load(Relaxed));
            }
        });
    });
    Ok(ExitCode::SUCCESS)
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("The Echoline engine runs only on Windows.");
    ExitCode::FAILURE
}
