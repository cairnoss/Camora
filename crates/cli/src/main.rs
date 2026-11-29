use anyhow::{bail, ensure, Context, Result};
use camora_client::Client;
use camora_core::{Camera, Change, Output, OutputKind, Route, Source, SourceKind, Video};
use clap::{Args, Parser, Subcommand};
use std::{
    env, fs,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(
    name = "camora",
    version,
    about = "Camora — Any Camera. Any Protocol. Any Destination."
)]
struct Cli {
    #[arg(long, global = true)]
    server: Option<String>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    Version,
    Doctor,
    Status {
        #[arg(long)]
        json: bool,
    },
    Discover,
    Agent {
        #[command(subcommand)]
        command: AgentAction,
    },
    Tui,
    /// Open the native Windows control window
    Desktop,
    /// Print notices for bundled runtime components
    Notices,
    #[command(hide = true)]
    Bundle {
        #[arg(long)]
        ffmpeg: PathBuf,
        #[arg(long)]
        mediamtx: PathBuf,
        #[arg(long)]
        notices: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    Daemon {
        #[command(subcommand)]
        command: DaemonAction,
    },
    Source {
        #[command(subcommand)]
        command: SourceAction,
    },
    Output {
        #[command(subcommand)]
        command: OutputAction,
    },
    Route {
        #[command(subcommand)]
        command: RouteAction,
    },
    Camera {
        #[command(subcommand)]
        command: CameraAction,
    },
    Config {
        #[command(subcommand)]
        command: ConfigAction,
    },
    Logs {
        #[arg(long)]
        follow: bool,
    },
}

#[derive(Subcommand)]
enum DaemonAction {
    Start,
    Stop,
    Restart,
    /// Run the daemon in the foreground
    Run,
}

#[derive(Subcommand)]
enum SourceAction {
    List,
    Add {
        id: String,
        #[arg(long = "type", value_enum)]
        kind: SourceKind,
        #[arg(long, visible_aliases = ["url", "path", "device"])]
        input: Option<String>,
        /// Stop at the end of a media file
        #[arg(long)]
        no_loop: bool,
    },
    Remove {
        id: String,
    },
}

#[derive(Subcommand)]
enum OutputAction {
    List,
    Create {
        id: String,
        #[arg(long = "type", value_enum)]
        kind: OutputKind,
        #[arg(long, visible_alias = "url")]
        destination: Option<String>,
        /// Address that viewers use to access this output
        #[arg(long)]
        playback_url: Option<String>,
    },
    Remove {
        id: String,
    },
}

#[derive(Args)]
struct VideoOptions {
    #[arg(long, default_value = "1280x720")]
    resolution: String,
    #[arg(long, default_value_t = 30)]
    fps: u32,
}

impl VideoOptions {
    fn video(self) -> Result<Video> {
        Video::parse(&self.resolution, self.fps)
    }
}

#[derive(Subcommand)]
enum RouteAction {
    List,
    Create {
        id: String,
        #[arg(long)]
        source: String,
        #[arg(long)]
        output: String,
        #[arg(long)]
        paused: bool,
        #[command(flatten)]
        video: VideoOptions,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    Remove {
        id: String,
    },
}

#[derive(Subcommand)]
enum CameraAction {
    List,
    /// Register the native Windows virtual-camera provider (Administrator)
    Install,
    Create {
        id: String,
        #[arg(long)]
        source: String,
        #[arg(long, default_value = camora_virtual_camera::default_device())]
        device: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        paused: bool,
        #[command(flatten)]
        video: VideoOptions,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    Switch {
        id: String,
        #[arg(long)]
        source: String,
    },
    Remove {
        id: String,
    },
}

#[derive(Subcommand)]
enum AgentAction {
    List,
    /// Publish a selected source over SRT
    Capture(camora_agent::Options),
}

#[derive(Subcommand)]
enum ConfigAction {
    Export { path: PathBuf },
    Import { path: PathBuf },
}

fn print_json(data: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(data)?);
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.command, Action::Version) {
        println!("Camora {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let action = match cli.command {
        Action::Daemon {
            command: DaemonAction::Run,
        } => {
            camora_runtime::prepare()?;
            return camora_daemon::run();
        }
        Action::Agent {
            command: AgentAction::Capture(options),
        } => {
            let server = cli
                .server
                .or_else(|| env::var("CAMORA_SERVER_URL").ok())
                .context("set --server or CAMORA_SERVER_URL for the capture agent")?;
            camora_runtime::prepare()?;
            return camora_agent::run(options, server);
        }
        Action::Bundle {
            ffmpeg,
            mediamtx,
            notices,
            output,
        } => {
            return camora_runtime::package(&output, [&ffmpeg, &mediamtx, &notices]);
        }
        Action::Notices => return camora_runtime::notices(),
        Action::Camera {
            command: CameraAction::Install,
        } => {
            camora_virtual_camera::install()?;
            println!("Camora Windows virtual-camera provider installed.");
            return Ok(());
        }
        action => action,
    };
    if matches!(action, Action::Doctor) {
        camora_runtime::prepare()?;
    }
    let client = Client::new(cli.server.clone())?;
    match action {
        Action::Version | Action::Bundle { .. } | Action::Notices => unreachable!(),
        Action::Desktop => return desktop(&client, &cli.server),
        Action::Doctor => {
            println!(
                "Camora {} on {}",
                env!("CARGO_PKG_VERSION"),
                env::consts::OS
            );
            match client.capabilities() {
                Ok(info) => {
                    println!("Daemon: reachable at {}", client.url());
                    println!(
                        "FFmpeg on daemon: {}",
                        if info.ffmpeg {
                            "available"
                        } else {
                            "unavailable"
                        }
                    );
                    println!("{}", info.virtual_camera_detail);
                }
                Err(error) => {
                    println!("Daemon: {error:#}");
                    let available = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?
                        .block_on(camora_media::available());
                    println!(
                        "FFmpeg on this machine: {}",
                        if available {
                            "available"
                        } else {
                            "unavailable"
                        }
                    );
                    println!("{}", camora_virtual_camera::details().1);
                }
            }
        }
        Action::Status { json } => {
            let status = client.status()?;
            if json {
                return print_json(&status);
            }
            println!(
                "Camora {} · {} sources · {} outputs · {} cameras · {} routes",
                status.version, status.sources, status.outputs, status.cameras, status.routes
            );
            for service in status.services {
                println!("{}: {} ({})", service.name, service.state, service.detail);
            }
            for (id, worker) in status.workers {
                println!(
                    "{id}: {}{}",
                    worker.state,
                    worker.error.map(|e| format!(" ({e})")).unwrap_or_default()
                );
            }
        }
        Action::Discover => return print_json(&client.devices()?),
        Action::Agent {
            command: AgentAction::List,
        } => return print_json(&client.agents()?),
        Action::Agent {
            command: AgentAction::Capture(_),
        } => unreachable!(),
        Action::Tui => return camora_tui::run(&client),
        Action::Daemon { command } => match command {
            DaemonAction::Run => unreachable!(),
            DaemonAction::Start => start_local(&cli.server)?,
            DaemonAction::Stop => stop_daemon(&client)?,
            DaemonAction::Restart => {
                ensure_local(&cli.server)?;
                stop_daemon(&client)?;
                start_local(&cli.server)?;
            }
        },
        Action::Source { command } => {
            return match command {
                SourceAction::List => print_json(&client.config()?.sources),
                SourceAction::Add {
                    id,
                    kind,
                    input,
                    no_loop,
                } => client.change(Change::PutSource {
                    id,
                    source: Source {
                        kind,
                        input,
                        play_once: no_loop,
                    },
                }),
                SourceAction::Remove { id } => client.change(Change::RemoveSource { id }),
            }
        }
        Action::Output { command } => {
            return match command {
                OutputAction::List => print_json(&client.config()?.outputs),
                OutputAction::Create {
                    id,
                    kind,
                    destination,
                    playback_url,
                } => client.change(Change::PutOutput {
                    id,
                    output: Output {
                        kind,
                        destination,
                        playback_url,
                    },
                }),
                OutputAction::Remove { id } => client.change(Change::RemoveOutput { id }),
            }
        }
        Action::Route { command } => {
            return match command {
                RouteAction::List => print_json(&client.config()?.routes),
                RouteAction::Create {
                    id,
                    source,
                    output,
                    paused,
                    video,
                } => client.change(Change::PutRoute {
                    id,
                    route: Route {
                        source,
                        output,
                        video: video.video()?,
                        enabled: !paused,
                    },
                }),
                RouteAction::Enable { id } => {
                    client.change(Change::SetRouteEnabled { id, enabled: true })
                }
                RouteAction::Disable { id } => {
                    client.change(Change::SetRouteEnabled { id, enabled: false })
                }
                RouteAction::Remove { id } => client.change(Change::RemoveRoute { id }),
            }
        }
        Action::Camera { command } => {
            return match command {
                CameraAction::Install => unreachable!(),
                CameraAction::List => {
                    let config = client.config()?;
                    let cameras = config.cameras.iter().map(|(id, c)| (id, serde_json::json!({
                    "source": c.source, "display_name": config.camera_name(id), "device": c.device,
                    "video": c.video, "enabled": c.enabled
                }))).collect::<std::collections::BTreeMap<_, _>>();
                    print_json(&cameras)
                }
                CameraAction::Create {
                    id,
                    source,
                    device,
                    name,
                    paused,
                    video,
                } => client.change(Change::PutCamera {
                    id,
                    camera: Camera {
                        source,
                        device,
                        display_name: name,
                        video: video.video()?,
                        enabled: !paused,
                    },
                }),
                CameraAction::Enable { id } => {
                    client.change(Change::SetCameraEnabled { id, enabled: true })
                }
                CameraAction::Disable { id } => {
                    client.change(Change::SetCameraEnabled { id, enabled: false })
                }
                CameraAction::Switch { id, source } => {
                    client.change(Change::SwitchCamera { id, source })
                }
                CameraAction::Remove { id } => client.change(Change::RemoveCamera { id }),
            }
        }
        Action::Config { command } => match command {
            ConfigAction::Export { path } => {
                camora_config::export(&path, &client.config()?)?;
            }
            ConfigAction::Import { path } => client.replace(&camora_config::read(&path)?)?,
        },
        Action::Logs { follow } => {
            let mut previous = Vec::new();
            loop {
                let current = client.logs()?;
                let overlap = (0..=previous.len().min(current.len()))
                    .rev()
                    .find(|&count| previous[previous.len() - count..] == current[..count])
                    .unwrap_or(0);
                for line in &current[overlap..] {
                    println!("{line}");
                }
                if !follow {
                    break;
                }
                previous = current;
                thread::sleep(Duration::from_secs(1));
            }
        }
    }
    Ok(())
}

fn ensure_local(server: &Option<String>) -> Result<()> {
    ensure!(
        server.is_none() && env::var_os("CAMORA_SERVER_URL").is_none(),
        "daemon start and restart operate on the local installation; unset the server override"
    );
    Ok(())
}

fn start_local(server: &Option<String>) -> Result<()> {
    ensure_local(server)?;
    let client = Client::new(None)?;
    if client.health().is_ok() {
        println!("Camora is running at {}", client.url());
        return Ok(());
    }
    let config = camora_config::config_path()?;
    let directory = config
        .parent()
        .context("configuration has no parent directory")?;
    fs::create_dir_all(directory)?;
    let log_path = directory.join("camora.log");
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["daemon", "run"])
        .env("CAMORA_CONFIG", config)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x00000008 | 0x00000200);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().context("start Camora background server")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            bail!("camorad exited ({status}); see {}", log_path.display());
        }
        if client.health().is_ok() {
            println!("Camora is running at {}", client.url());
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    let _ = child.kill();
    let _ = child.wait();
    bail!("camorad did not become ready; see {}", log_path.display())
}

#[cfg(windows)]
fn desktop(client: &Client, server: &Option<String>) -> Result<()> {
    use std::os::windows::process::CommandExt;

    if client.health().is_err() && server.is_none() && env::var_os("CAMORA_SERVER_URL").is_none() {
        start_local(server)?;
    }
    let directory = tempfile::tempdir()?;
    let script = directory.path().join("camora-desktop.ps1");
    fs::write(
        &script,
        include_bytes!("../../../apps/desktop/camora-desktop.ps1"),
    )?;
    fs::write(
        directory.path().join("camora.ico"),
        include_bytes!("../../../assets/branding/camora.ico"),
    )?;
    let status = Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .args(["-Server", client.url()])
        .creation_flags(0x08000000)
        .status()
        .context("open the Camora desktop window")?;
    ensure!(status.success(), "Camora desktop exited ({status})");
    Ok(())
}

#[cfg(not(windows))]
fn desktop(_: &Client, _: &Option<String>) -> Result<()> {
    bail!("the native desktop window is available on Windows; open the Camora dashboard")
}

fn stop_daemon(client: &Client) -> Result<()> {
    client.stop()?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if client.health().is_err() {
            println!("Camora daemon stopped");
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    bail!("Camora is still shutting down")
}
