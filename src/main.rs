//! Letmedive: type what you want, and it does it on your Mac.

#[cfg(not(target_os = "macos"))]
compile_error!("Letmedive runs on macOS only.");

mod agent;
mod cli;
mod mac;
mod ui;
mod update;

fn main() {
    let mut log =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    // Inside Letmedive.app there is no terminal to print to.
    let in_bundle =
        std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
    if in_bundle
        && let Ok(home) = std::env::var("HOME")
        && let Ok(file) = std::fs::File::create(format!("{home}/Library/Logs/Letmedive.log"))
    {
        log.target(env_logger::Target::Pipe(Box::new(file)));
    }
    log.init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a.starts_with("--")) {
        if let Err(e) = cli::run(&args) {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    } else {
        ui::run();
    }
}
