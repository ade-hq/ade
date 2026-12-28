//! Carrier only. A live part-1 gateway issues a pass through a private test socket.
#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use ade_core::gateway::{Binding, Gateway, LiveGenerations};
    use ade_platform::fake;
    use std::path::PathBuf;
    use tokio::net::UnixListener;
    use uuid::Uuid;

    let root = PathBuf::from(std::env::args_os().nth(1).ok_or("missing probe root")?);
    let (platform, _) = fake::platform(fake::FakeConfig::new(&root))?;
    let gateway = Gateway::bind(platform.paths.as_ref(), LiveGenerations::None).await?;
    let (pass, _) = gateway
        .passes()
        .issue(Binding {
            terminal_id: Uuid::now_v7(),
            generation: 1,
            account_id: Uuid::now_v7(),
        })
        .map_err(|_| "fixture could not issue a pass")?;
    let helper = UnixListener::bind(root.join("helper.sock"))?;
    println!("{}", gateway.origin());
    tokio::select! {
        result = gateway.serve() => result?,
        result = serve_helper(helper, pass.as_str()) => result?,
    }
    Ok(())
}

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
async fn serve_helper(helper: tokio::net::UnixListener, pass: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;

    loop {
        let (mut stream, _) = helper.accept().await?;
        if stream.write_all(pass.as_bytes()).await.is_ok() {
            println!("helper");
        }
    }
}
