//! `rustket-push-gateway <config.toml>` serves until SIGTERM or Ctrl-C;
//! `rustket-push-gateway --check <config.toml>` validates the configuration and exits;
//! `rustket-push-gateway --probe <config.toml>` reads one push token from standard input
//! and says whether the configured Firebase project accepts it;
//! `rustket-push-gateway --check-apple <config.toml>` asks Apple with an invented device
//! token whether it takes the configured keys.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use rustket_push_gateway::apns::CheckReport;
use rustket_push_gateway::clock::SystemClock;
use rustket_push_gateway::gateway::ProbeReport;
use rustket_push_gateway::limits::MAX_TOKEN_BYTES;
use rustket_push_gateway::{Config, Gateway, Limits};

const LOG_ENV: &str = "RUSTKET_PUSH_GATEWAY_LOG";
const USAGE: &str = "usage: rustket-push-gateway <config.toml> | --check <config.toml> | --probe <config.toml> (token on standard input) | --check-apple <config.toml>";

#[derive(PartialEq, Eq)]
enum Mode {
    Serve,
    Check,
    Probe,
    CheckApple,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mode, path) = match args.as_slice() {
        [flag, p] if flag == "--check" => (Mode::Check, PathBuf::from(p)),
        [flag, p] if flag == "--probe" => (Mode::Probe, PathBuf::from(p)),
        [flag, p] if flag == "--check-apple" => (Mode::CheckApple, PathBuf::from(p)),
        [p] if !p.starts_with('-') => (Mode::Serve, PathBuf::from(p)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let config = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}");
            return ExitCode::from(2);
        }
    };
    match mode {
        Mode::Check => {
            println!("ok");
            if let Some(a) = &config.apns {
                println!("Apple: {} ({})", a.topic, a.environments());
            }
            return ExitCode::SUCCESS;
        }
        Mode::Probe => return probe(config),
        Mode::CheckApple => return check_apple(config),
        Mode::Serve => {}
    }
    let filter = tracing_subscriber::EnvFilter::try_from_env(LOG_ENV)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(kind = ?e.kind(), "cannot start the runtime");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(run(config))
}

/// `--probe`: no log output at all (the token must not reach one), one line on
/// standard output; exit 0 ours, 1 not ours, 2 could not find out.
fn probe(config: Config) -> ExitCode {
    let mut input = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(MAX_TOKEN_BYTES as u64 + 64)
        .read_to_end(&mut input);
    let token = match (read, std::str::from_utf8(&input)) {
        (Ok(_), Ok(t)) => t.trim(),
        _ => {
            eprintln!("cannot read a token from standard input");
            return ExitCode::from(2);
        }
    };
    if token.is_empty() || token.len() > MAX_TOKEN_BYTES || token.contains(char::is_whitespace) {
        eprintln!("standard input must hold one push token");
        return ExitCode::from(2);
    }
    if config.fcm.is_none() {
        eprintln!("the configuration has no [fcm] section");
        return ExitCode::from(2);
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(_) => {
            eprintln!("cannot start the runtime");
            return ExitCode::from(2);
        }
    };
    let report = runtime.block_on(async {
        let gateway = Gateway::new(config, Limits::default(), Arc::new(SystemClock)).ok()?;
        Some(gateway.probe_token(token).await)
    });
    match report {
        Some(ProbeReport::Ours) => {
            println!("ours");
            ExitCode::SUCCESS
        }
        Some(ProbeReport::NotOurs(code)) => {
            println!("not ours ({code})");
            ExitCode::from(1)
        }
        Some(ProbeReport::Unknown(kind)) => {
            println!("could not find out ({kind})");
            ExitCode::from(2)
        }
        None => {
            println!("could not find out (client)");
            ExitCode::from(2)
        }
    }
}

/// `--check-apple`: no log output, one line for each environment; exit 0 when Apple takes
/// every key, 1 when it refuses one, 2 when that could not be found out.
fn check_apple(config: Config) -> ExitCode {
    if config.apns.is_none() {
        eprintln!("the configuration has no [apns] section");
        return ExitCode::from(2);
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(_) => {
            eprintln!("cannot start the runtime");
            return ExitCode::from(2);
        }
    };
    let found = runtime.block_on(async {
        let gateway = Gateway::new(config, Limits::default(), Arc::new(SystemClock)).ok()?;
        Some(gateway.check_apple().await)
    });
    let Some(found) = found else {
        println!("could not find out (client)");
        return ExitCode::from(2);
    };
    let (mut refused, mut unknown) = (false, false);
    for (env, report) in found {
        let env = env.as_str();
        match report {
            CheckReport::Taken => println!("Apple takes the key ({env})"),
            CheckReport::Refused("TopicDisallowed" | "BadTopic", _) => {
                refused = true;
                println!(
                    "Apple takes the key, but not for this app: is Push switched on for the App ID, is the key made for it? ({env})"
                );
            }
            CheckReport::Refused(reason, meaning) => {
                refused = true;
                println!("Apple refuses the key ({env}): {reason}: {meaning}");
            }
            CheckReport::Unknown(kind) => {
                unknown = true;
                println!("could not find out ({env}): {kind}");
            }
        }
    }
    match (refused, unknown) {
        (true, _) => ExitCode::from(1),
        (_, true) => ExitCode::from(2),
        _ => ExitCode::SUCCESS,
    }
}

async fn run(config: Config) -> ExitCode {
    let listen = config.listen;
    let gateway = match Gateway::new(config, Limits::default(), Arc::new(SystemClock)) {
        Ok(g) => Arc::new(g),
        Err(e) => {
            tracing::error!(error = %e, "cannot start");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(%listen, kind = ?e.kind(), "cannot listen");
            return ExitCode::FAILURE;
        }
    };
    let stop = stop_signal();
    match listener.local_addr() {
        Ok(addr) => tracing::info!(listen = %addr, "listening"),
        Err(_) => tracing::info!(%listen, "listening"),
    }
    let warm = gateway.clone();
    tokio::spawn(async move { warm.warm_up().await });
    rustket_push_gateway::http::serve(listener, gateway, stop).await;
    tracing::info!("stopped");
    ExitCode::SUCCESS
}

/// Registers the stop signals at once (a signal that arrives after the "listening"
/// line must already be handled) and returns the future that waits for one.
fn stop_signal() -> impl std::future::Future<Output = ()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let int = signal(SignalKind::interrupt());
        let term = signal(SignalKind::terminate());
        async move {
            match (int, term) {
                (Ok(mut int), Ok(mut term)) => {
                    tokio::select! {
                        _ = int.recv() => {}
                        _ = term.recv() => {}
                    }
                }
                (Ok(mut int), Err(_)) => {
                    int.recv().await;
                }
                (Err(_), Ok(mut term)) => {
                    term.recv().await;
                }
                (Err(_), Err(_)) => std::future::pending::<()>().await,
            }
        }
    }
    #[cfg(windows)]
    {
        let ctrl_c = tokio::signal::windows::ctrl_c();
        async move {
            match ctrl_c {
                Ok(mut c) => {
                    c.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        }
    }
}
