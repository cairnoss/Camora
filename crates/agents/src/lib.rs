use anyhow::{ensure, Result};
use camora_client::Client;
use camora_core::{AgentState, Config, Output, OutputKind, Route, Source, SourceKind, Video};
use camora_routing::Router;
use clap::Args;
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct Options {
    #[arg(long)]
    id: String,
    #[arg(long = "type", value_enum)]
    kind: SourceKind,
    #[arg(long)]
    input: Option<String>,
    #[arg(long)]
    destination: String,
    #[arg(long, default_value = "1280x720")]
    resolution: String,
    #[arg(long, default_value_t = 30)]
    fps: u32,
}

#[tokio::main]
pub async fn run(options: Options, server: String) -> Result<()> {
    camora_core::validate_id(&options.id)?;
    ensure!(
        std::env::var("CAMORA_API_TOKEN").is_ok_and(|v| !v.is_empty()),
        "set CAMORA_API_TOKEN before starting the Camora capture agent"
    );
    let mut config = Config::default();
    config.sources.insert(
        "capture".into(),
        Source {
            kind: options.kind,
            input: options.input,
            play_once: false,
        },
    );
    config.outputs.insert(
        "uplink".into(),
        Output {
            kind: OutputKind::Srt,
            destination: Some(options.destination),
            playback_url: None,
        },
    );
    config.routes.insert(
        "uplink".into(),
        Route {
            source: "capture".into(),
            output: "uplink".into(),
            enabled: true,
            video: Video::parse(&options.resolution, options.fps)?,
        },
    );
    config.validate()?;

    let id = options.id;
    let mut client = Some(
        tokio::task::spawn_blocking(move || {
            let client = Client::new(Some(server))?;
            client.heartbeat(&id, AgentState::Starting)?;
            Ok::<_, anyhow::Error>((client, id))
        })
        .await??,
    );
    let mut router = Router::default();
    router.reconcile(&config).await;
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    let signal = tokio::signal::ctrl_c();
    tokio::pin!(signal);
    let mut next_heartbeat = Instant::now();
    let mut heartbeat: Option<tokio::task::JoinHandle<(Client, String)>> = None;
    loop {
        tokio::select! {
            _ = &mut signal => break,
            _ = interval.tick() => {
                router.tick().await;
                if heartbeat.as_ref().is_some_and(|task| task.is_finished()) {
                    client = Some(heartbeat.take().expect("completed heartbeat").await?);
                }
                if Instant::now() >= next_heartbeat {
                    if let Some((client, id)) = client.take() {
                        let status = router.status();
                        let state = match status.get("route/uplink").map(|worker| worker.state.as_str()) {
                            Some("running") => AgentState::Running,
                            Some("error") => AgentState::Error,
                            _ => AgentState::Starting,
                        };
                        heartbeat = Some(tokio::task::spawn_blocking(move || {
                            if let Err(error) = client.heartbeat(&id, state) {
                                eprintln!("Camora agent heartbeat failed: {error}");
                            }
                            (client, id)
                        }));
                        next_heartbeat = Instant::now() + Duration::from_secs(5);
                    }
                }
            }
        }
    }
    router.stop().await;
    Ok(())
}
