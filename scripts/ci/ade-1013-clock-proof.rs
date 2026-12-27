use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod ipc {
    mod websocket {
        mod tests {
            use super::super::super::*;

            #[test]
            fn websocket_hello_checks_origin_token_and_version() {
                thread::sleep(Duration::from_millis(1800));
                panic!("known assertion");
            }

            #[test]
            fn controlled_red() {
                let from = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis();
                let begin = Instant::now();
                thread::sleep(Duration::from_millis(1800));
                panic!(
                    "deliberate assertion; first stop over at 1 ms; core_stopping_utc_ms={}\nsecond stop: core.stopping at 0 ms; store.closed at 900 ms; over at {} ms; core_stopping_utc_ms={from}",
                    from - 2000,
                    begin.elapsed().as_millis()
                );
            }
        }
    }
}

#[test]
fn controlled_green() {
    thread::sleep(Duration::from_millis(1800));
}

#[test]
fn waiting_for_cutoff() {
    let status = std::process::Command::new("pwsh")
        .args(["-NoProfile", "-File"])
        .arg(std::env::var_os("ADE_CLOCK_CAPTURE").unwrap())
        .arg(std::process::id().to_string())
        .arg(std::env::var_os("ADE_CLOCK_PROCESS_SNAPSHOT").unwrap())
        .status()
        .unwrap();
    assert!(
        status.success(),
        "could not capture the processes before cutoff"
    );
    thread::sleep(Duration::from_secs(180));
}
