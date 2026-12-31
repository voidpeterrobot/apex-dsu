mod input;
mod options;
mod replay;
mod server;
mod simulate;
#[cfg(all(windows, feature = "hid"))]
mod windows;

use options::{Options, Source};
use server::Server;
use std::{env, io, process::ExitCode};

fn run(options: &Options) -> io::Result<()> {
    #[cfg(all(windows, feature = "hid"))]
    {
        windows::install_shutdown()?;
        if options.source == Source::List {
            return windows::list();
        }
    }
    #[cfg(not(all(windows, feature = "hid")))]
    if matches!(options.source, Source::Live | Source::List) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "live HID requires a Windows build with the hid feature. Use --simulate or --replay FILE",
        ));
    }
    let mut server = Server::bind(options)?;
    let result = match &options.source {
        Source::Simulate(mode) => {
            simulate::run(&mut server, *mode, options.full_pad);
            Ok(())
        }
        Source::Replay(path) => replay::run(&mut server, options, path),
        #[cfg(all(windows, feature = "hid"))]
        Source::Live => windows::run(&mut server, options),
        _ => unreachable!(),
    };
    let receiver = server.finish();
    result.and(receiver)
}

fn main() -> ExitCode {
    if env::args_os().any(|s| s == "--help" || s == "-h") {
        println!("{}", options::HELP);
        return ExitCode::SUCCESS;
    }
    let options = match Options::parse(env::args().skip(1)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("apex-dsud: {e}. See --help");
            return ExitCode::from(2);
        }
    };
    let result = run(&options);
    #[cfg(all(windows, feature = "hid"))]
    windows::finished();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("apex-dsud: {e}");
            ExitCode::FAILURE
        }
    }
}
