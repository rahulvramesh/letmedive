//! Letmedive: type what you want, and it does it on your Mac.

#[cfg(not(target_os = "macos"))]
compile_error!("Letmedive runs on macOS only.");

mod agent;
mod cli;
mod mac;
mod ui;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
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
