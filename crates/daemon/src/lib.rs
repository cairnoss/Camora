use anyhow::{ensure, Context, Result};
use camora_api::App;
use std::{
    env, fs,
    net::{IpAddr, SocketAddr},
};
use tokio::net::TcpListener;

#[tokio::main]
pub async fn run() -> Result<()> {
    let host: IpAddr = env::var("CAMORA_HOST")
        .unwrap_or_else(|_| "127.0.0.1".into())
        .parse()
        .context("CAMORA_HOST must be an IP address")?;
    let port = match env::var("CAMORA_PORT") {
        Ok(port) => port.parse().context("CAMORA_PORT must be a port number")?,
        Err(_) => camora_config::DEFAULT_PORT,
    };
    ensure!(port != 0, "CAMORA_PORT must be nonzero");
    let token = env::var("CAMORA_API_TOKEN").ok().filter(|v| !v.is_empty());
    if let Some(token) = &token {
        ensure!(
            token.len() >= 24 && token.bytes().all(|b| b.is_ascii_graphic()),
            "CAMORA_API_TOKEN must be at least 24 printable ASCII characters with no spaces"
        );
    }
    ensure!(
        host.is_loopback() || token.is_some(),
        "a non-loopback listener requires CAMORA_API_TOKEN"
    );
    let path = camora_config::config_path()?;
    fs::create_dir_all(
        path.parent()
            .context("configuration has no parent directory")?,
    )?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension(format!(
            "{}.lock",
            path.extension().unwrap_or_default().to_string_lossy()
        )))?;
    lock.try_lock()
        .with_context(|| format!("another daemon holds the lock for {}", path.display()))?;
    let config = camora_config::load(&path)?;
    let listener = TcpListener::bind(SocketAddr::new(host, port))
        .await
        .context("bind Camora listener")?;
    let (app, mut stop) = App::new(path, config, token).await;
    let supervisor = tokio::spawn({
        let app = app.clone();
        let stop = stop.clone();
        async move { app.supervise(stop).await }
    });
    eprintln!("Camora listening on http://{}", listener.local_addr()?);
    let result = axum::serve(listener, app.clone().router())
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = async { let _ = stop.wait_for(|stopped| *stopped).await; } => {},
                _ = shutdown_signal() => {},
            }
        })
        .await;
    supervisor.abort();
    let _ = supervisor.await;
    app.shutdown().await;
    result.context("Camora listener")
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        if let Ok(mut terminate) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! {
                _ = terminate.recv() => {},
                _ = tokio::signal::ctrl_c() => {},
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
