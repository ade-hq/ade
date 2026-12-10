//! A dry listing of what `account.detect`'s scan offers (accounts.md 2.2): the
//! client and the folder of every home that holds a sign-in, paths only. No
//! file is opened.
//!
//!     cargo run -p ade-core --example scan-homes

use std::{env, path::PathBuf, time::Instant};

use ade_core::scan::{Limits, scan};

fn main() {
    let home = PathBuf::from(env::var_os("HOME").expect("HOME is not set"));
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let skip = [home.join("project"), home.join(".local/share/ade/accounts")];
    let started = Instant::now();
    let found = scan(&[config, home], &skip, Limits::default());
    for home in &found.homes {
        println!("{:?}\t{}", home.client, home.path.display());
    }
    println!(
        "{} homes in {} ms, partial: {}",
        found.homes.len(),
        started.elapsed().as_millis(),
        found.partial
    );
}
