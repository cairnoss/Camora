use camora_core::{Output, OutputKind, ServiceStatus};
use camora_media::MediaChild;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::net::TcpStream;

#[derive(Default)]
pub struct LocalRtsp {
    listeners: BTreeMap<SocketAddr, Listener>,
}

struct Listener {
    worker: Option<MediaChild>,
    config: Option<tempfile::NamedTempFile>,
    state: &'static str,
    detail: String,
    deadline: Instant,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            worker: None,
            config: None,
            state: "starting",
            detail: "Preparing local listener".into(),
            deadline: Instant::now(),
        }
    }
}

fn executable() -> Option<PathBuf> {
    env::var_os("CAMORA_MEDIAMTX_PATH")
        .filter(|value| !value.is_empty())
        .map(Into::into)
}

pub fn endpoint(output: &mut Output) -> Option<SocketAddr> {
    if output.kind != OutputKind::Rtsp || executable().is_none() {
        return None;
    }
    let mut url = url::Url::parse(output.destination.as_ref()?).ok()?;
    let host = url.host_str()?.trim_matches(['[', ']']);
    let address = if host.eq_ignore_ascii_case("localhost") {
        url.set_host(Some("127.0.0.1")).ok()?;
        output.destination = Some(url.to_string());
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host.parse::<IpAddr>().ok()?
    };
    // Probe an ephemeral port so a server already listening on the requested
    // port does not affect whether this address belongs to the Camora host.
    let local_interface = address.is_loopback()
        || (!address.is_unspecified()
            && !address.is_multicast()
            && TcpListener::bind(SocketAddr::new(address, 0)).is_ok());
    local_interface.then(|| SocketAddr::new(address, url.port().unwrap_or(554)))
}

impl LocalRtsp {
    pub async fn reconcile(&mut self, addresses: BTreeSet<SocketAddr>) {
        let removed: Vec<_> = self
            .listeners
            .keys()
            .filter(|address| !addresses.contains(address))
            .copied()
            .collect();
        for address in removed {
            if let Some(mut listener) = self.listeners.remove(&address) {
                listener.stop().await;
            }
        }
        for address in addresses {
            self.listeners.entry(address).or_default();
        }
    }

    pub async fn tick(&mut self) {
        if let Some(executable) = executable() {
            for (address, listener) in &mut self.listeners {
                listener.tick(*address, &executable).await;
            }
        }
    }

    pub fn ready(&self, address: SocketAddr) -> bool {
        self.listeners
            .get(&address)
            .is_some_and(|listener| matches!(listener.state, "running" | "external"))
    }

    pub fn status(&self) -> Vec<ServiceStatus> {
        if self.listeners.is_empty() {
            let available = executable().is_some();
            return vec![ServiceStatus {
                name: "Local RTSP".into(),
                state: if available { "idle" } else { "unavailable" }.into(),
                detail: if available {
                    "Starts when an enabled route publishes to a local RTSP address"
                } else {
                    "Use the bundled release for automatic local RTSP hosting"
                }
                .into(),
                pid: None,
            }];
        }
        self.listeners
            .iter()
            .map(|(address, listener)| ServiceStatus {
                name: format!("Local RTSP on {address}"),
                state: listener.state.into(),
                detail: listener.detail.clone(),
                pid: listener
                    .worker
                    .as_ref()
                    .and_then(|worker| worker.process.id()),
            })
            .collect()
    }

    pub async fn stop(&mut self) {
        for listener in self.listeners.values_mut() {
            listener.stop().await;
        }
        self.listeners.clear();
    }
}

impl Listener {
    async fn stop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            let _ = worker.process.kill().await;
        }
        self.config = None;
    }

    fn retry(&mut self, state: &'static str, detail: String) {
        self.state = state;
        self.detail = detail;
        self.deadline = Instant::now() + Duration::from_secs(5);
    }

    async fn tick(&mut self, address: SocketAddr, executable: &Path) {
        if let Some(worker) = &mut self.worker {
            match worker.process.try_wait() {
                Ok(None) if self.state == "running" => return,
                Ok(None) => {
                    if tokio::time::timeout(Duration::from_millis(100), TcpStream::connect(address))
                        .await
                        .is_ok_and(|result| result.is_ok())
                    {
                        self.state = "running";
                        self.detail = "Managed by Camora".into();
                    } else if Instant::now() >= self.deadline {
                        self.stop().await;
                        self.retry(
                            "error",
                            "The local RTSP listener did not become ready".into(),
                        );
                    }
                }
                Ok(Some(status)) => {
                    self.stop().await;
                    self.retry(
                        "error",
                        format!("The local RTSP listener exited ({status})"),
                    );
                }
                Err(error) => {
                    self.stop().await;
                    self.retry(
                        "error",
                        format!("Could not check the local RTSP listener: {error}"),
                    );
                }
            }
            return;
        }
        if Instant::now() < self.deadline {
            return;
        }
        match TcpListener::bind(address) {
            Ok(listener) => drop(listener),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                self.retry(
                    "external",
                    "Using the existing listener on this address".into(),
                );
                return;
            }
            Err(error) => {
                self.retry(
                    "error",
                    format!("Cannot bind the local RTSP address: {error}"),
                );
                return;
            }
        }
        match start(executable, address) {
            Ok((worker, config)) => {
                self.worker = Some(worker);
                self.config = Some(config);
                self.state = "starting";
                self.detail = "Waiting for the local RTSP listener".into();
                self.deadline = Instant::now() + Duration::from_secs(8);
            }
            Err(error) => self.retry(
                "error",
                format!("Could not start the local RTSP listener: {error}"),
            ),
        }
    }
}

fn start(
    executable: &Path,
    address: SocketAddr,
) -> anyhow::Result<(MediaChild, tempfile::NamedTempFile)> {
    let mut config = tempfile::Builder::new()
        .prefix("camora-rtsp-")
        .suffix(".yml")
        .tempfile()?;
    writeln!(
        config,
        "rtsp: true\nrtspAddress: \"{address}\"\nrtspTransports: [tcp]"
    )?;
    writeln!(
        config,
        "rtmp: false\nhls: false\nwebrtc: false\nsrt: false\nmoq: false"
    )?;
    if !address.ip().is_loopback() {
        writeln!(
            config,
            "authInternalUsers:\n- user: any\n  ips: [\"{}\"]\n  permissions:\n  - action: publish\n- user: any\n  permissions:\n  - action: read",
            address.ip()
        )?;
    }
    writeln!(config, "paths:\n  all_others:\n    source: publisher")?;
    config.flush()?;
    let mut command = camora_media::background_command(executable);
    for (key, _) in env::vars_os().filter(|(key, _)| {
        key.to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("MTX_")
    }) {
        command.env_remove(key);
    }
    command
        .arg(config.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok((camora_media::spawn_managed(command)?, config))
}
