use std::{env, process::ExitCode};

use ade_core::supervisor::{Options, StartError, run};
use ade_platform::{Platform, PlatformConfig, portable::names::ENV_DUMP_FLAG};

fn main() -> ExitCode {
    let argv0 = env::args_os().next().map(std::path::PathBuf::from);
    if argv0
        .as_deref()
        .and_then(std::path::Path::file_stem)
        .is_some_and(|stem| stem == ade_core::cli::NAME)
    {
        return ade_core::cli::main(env::args_os().skip(1));
    }
    // The launcher of every memory entry (homes.md 4.2): this binary started as
    // `<data>/bin/ade-memory`, or as `ade-core --ade-memory <data dir>`.
    if let Some(argv0) = argv0.as_deref() {
        let mut rest = env::args_os().skip(1);
        let by_name = argv0
            .file_stem()
            .is_some_and(|stem| stem == ade_memory::launcher::LAUNCHER_NAME);
        let by_flag = rest
            .next()
            .is_some_and(|arg| arg == ade_memory::launcher::LAUNCHER_FLAG);
        if by_name || by_flag {
            let args = env::args_os().skip(if by_flag { 2 } else { 1 });
            return ade_memory::launcher::launcher_main(argv0, args);
        }
    }
    // The program of a Codex home's catalogue key (homes.md 2.5): started as `<data>/bin/ade-mcp
    // <name>`, or as `ade-core --ade-mcp <data dir> <name>`.
    if let Some(argv0) = argv0.as_deref() {
        let by_name = argv0
            .file_stem()
            .is_some_and(|stem| stem == ade_core::ade_mcp::LAUNCHER_NAME);
        let by_flag = env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == ade_core::ade_mcp::LAUNCHER_FLAG);
        if by_name || by_flag {
            let args = env::args_os().skip(if by_flag { 2 } else { 1 });
            return ade_core::ade_mcp::launcher_main(argv0, args);
        }
    }
    let mut args = env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some(ENV_DUMP_FLAG) => ade_platform::env_dump_main(),
        Some("--ade-hook") => ade_core::hook_main(args),
        Some("--speech-helper") => return ade_core::speech::helper_main(args),
        Some(ade_core::cli::FLAG) => return ade_core::cli::main(args),
        Some("--desktop-daily") => return ade_core::desktop_daily::main(args),
        Some(ade_core::installer::FLAG) => return ade_core::installer::main(args),
        Some("--version") => println!("ade-core {}", ade_platform::build_id()),
        Some("--health") => println!(r#"{{"status":"ok"}}"#),
        Some("--service") if args.len() == 0 => {
            return service(PlatformConfig::default(), |platform| {
                run(platform, Options::default())
            });
        }
        #[cfg(feature = "test-loopback")]
        Some("--service" | "--test-loopback") => return test_service(env::args_os().skip(1)),
        _ => return usage(),
    }

    ExitCode::SUCCESS
}

fn service(
    config: PlatformConfig,
    run: impl FnOnce(Platform) -> Result<(), StartError>,
) -> ExitCode {
    // Only the service logs; the command and the launchers keep their own output (logging.md 2.4).
    ade_core::log::init();
    tracing::info!(version = %ade_platform::build_id(), "core starting");
    match ade_platform::native(config)
        .map_err(StartError::platform)
        .and_then(run)
    {
        Ok(()) => {
            tracing::info!(version = %ade_platform::build_id(), "core stopped");
            ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!(
                version = %ade_platform::build_id(),
                exit_status = error.exit_status(),
                "core stopped"
            );
            eprintln!("{error}");
            ExitCode::from(error.exit_status())
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("Usage: ade-core --service | --health | --version");
    #[cfg(feature = "test-loopback")]
    eprintln!(
        "Test service: ade-core --service --test-loopback <port-file> --test-origin <origin> --test-root <root> --test-instance <suffix> [--test-install-origin <origin>]"
    );
    ExitCode::FAILURE
}

#[cfg(feature = "test-loopback")]
fn test_service(mut args: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    use std::path::PathBuf;

    use ade_core::supervisor::{LoopbackOptions, run_test_instance};

    let Some(mut flag) = args.next() else {
        return usage();
    };
    if flag == "--service" {
        let Some(next) = args.next() else {
            return usage();
        };
        flag = next;
    }
    let (mut port_file, mut origin, mut root, mut suffix) = (None, None, None, None);
    let mut install_origin = None;
    loop {
        let Some(value) = args.next() else {
            return usage();
        };
        match flag.to_str() {
            Some("--test-loopback") if port_file.is_none() => {
                port_file = Some(PathBuf::from(value))
            }
            Some("--test-origin") if origin.is_none() => origin = value.into_string().ok(),
            Some("--test-root") if root.is_none() => root = Some(PathBuf::from(value)),
            Some("--test-instance") if suffix.is_none() => suffix = value.into_string().ok(),
            Some("--test-install-origin") if install_origin.is_none() => {
                install_origin = value.into_string().ok()
            }
            _ => return usage(),
        }
        match args.next() {
            Some(next) => flag = next,
            None => break,
        }
    }
    let (Some(port_file), Some(origin), Some(root), Some(suffix)) =
        (port_file, origin, root, suffix)
    else {
        return usage();
    };
    if !root.is_absolute()
        || !port_file.starts_with(&root)
        || port_file == root
        || port_file
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        || !matches!(origin.split_once("://"), Some(("http" | "https", host)) if !host.is_empty())
    {
        return usage();
    }
    let config = PlatformConfig {
        root_override: Some(root.clone()),
        instance_suffix: Some(suffix.clone()),
        ..PlatformConfig::default()
    };
    let loopback = LoopbackOptions {
        test_root: root,
        port_file,
        origin,
    };
    service(config, |platform| {
        run_test_instance(platform, loopback, suffix, install_origin)
    })
}
