//! Headless modes for testing without the panel.
//!
//! `letmedive --probe` prints what the model would see and saves the screenshot.
//! `letmedive --task "<request>"` runs one task and prints every event.

use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, bail};
use tokio::sync::mpsc::unbounded_channel;

use crate::agent::worker::Worker;
use crate::agent::{AgentEvent, Control, session};
use crate::mac::watch::{self, UserSignal};

pub fn run(args: &[String]) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    match args.first().map(String::as_str) {
        Some("--probe") => rt.block_on(probe()),
        Some("--task") => {
            let text = args[1..].join(" ");
            if text.trim().is_empty() {
                bail!("usage: letmedive --task \"open Safari and search for GPUI\"");
            }
            let takeover = std::env::var_os("LETMEDIVE_NO_TAKEOVER").is_none();
            rt.block_on(task(text, takeover))
        }
        _ => bail!("usage: letmedive [--probe | --task \"<request>\"]"),
    }
}

async fn probe() -> Result<()> {
    let (tx, rx) = async_channel::unbounded();
    let worker = Worker::spawn(tx);
    worker.begin(None).await?;
    let obs = worker.observe().await?;
    worker.end();
    while let Ok(ev) = rx.try_recv() {
        eprintln!("{ev:?}");
    }
    println!("{}", obs.text);
    println!(
        "-- {} elements · settle {} ms · accessibility {} ms",
        obs.elements, obs.settle_ms, obs.ax_ms
    );
    if let Some(jpeg) = obs.jpeg {
        let path = "/tmp/letmedive-probe.jpg";
        std::fs::write(path, &jpeg)?;
        println!("-- screenshot {path} ({} KB)", jpeg.len() / 1024);
    } else {
        println!("-- no screenshot (Screen Recording permission?)");
    }
    Ok(())
}

async fn task(text: String, takeover: bool) -> Result<()> {
    let started = Instant::now();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let worker = Arc::new(Worker::spawn(ev_tx.clone()));
    let (ctl_tx, ctl_rx) = unbounded_channel();
    if takeover {
        let (sig_tx, mut sig_rx) = unbounded_channel();
        watch::start(sig_tx);
        let worker = worker.clone();
        tokio::spawn(async move {
            if let Some(signal) = sig_rx.recv().await {
                worker.stop();
                let why = match signal {
                    UserSignal::EscapeTwice => "you pressed Esc twice",
                    UserSignal::MouseTakeover => "you moved the mouse",
                };
                let _ = ctl_tx.send(Control::Stop(why.into()));
            }
        });
    }
    tokio::spawn(session::run(text, worker, ev_tx, ctl_rx, None));
    let mut said = false;
    while let Ok(ev) = ev_rx.recv().await {
        let t = started.elapsed().as_secs_f64();
        match &ev {
            AgentEvent::Say(s) => {
                if !said {
                    print!("{t:7.2}s  says: ");
                    said = true;
                }
                print!("{s}");
                continue;
            }
            AgentEvent::Cursor { .. } | AgentEvent::Click { .. } => continue,
            _ => {}
        }
        if said {
            println!();
            said = false;
        }
        println!("{t:7.2}s  {ev:?}");
        if let AgentEvent::Finished { ok, .. } = ev {
            if !ok {
                std::process::exit(2);
            }
            break;
        }
    }
    Ok(())
}
