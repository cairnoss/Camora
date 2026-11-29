use anyhow::{bail, ensure, Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use url::Url;

pub const NAME: &str = "Camora";
pub const TAGLINE: &str = "Any Camera. Any Protocol. Any Destination.";
pub const DEFAULT_CAMERA_NAME: &str = "Camora Virtual Camera";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub sources: BTreeMap<String, Source>,
    pub outputs: BTreeMap<String, Output>,
    pub cameras: BTreeMap<String, Camera>,
    pub routes: BTreeMap<String, Route>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    Test,
    File,
    Rtsp,
    Rtmp,
    Http,
    Udp,
    Srt,
    Camera,
    Screen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub kind: SourceKind,
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub play_once: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum OutputKind {
    Udp,
    Srt,
    Rtmp,
    Rtsp,
    File,
    Null,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub kind: OutputKind,
    pub destination: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Video {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: 30,
        }
    }
}

impl Video {
    pub fn parse(resolution: &str, fps: u32) -> Result<Self> {
        let (width, height) = resolution
            .split_once('x')
            .context("use WIDTHxHEIGHT for resolution")?;
        let video = Self {
            width: width.parse()?,
            height: height.parse()?,
            fps,
        };
        video.validate()?;
        Ok(video)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (16..=7680).contains(&self.width)
                && self.width.is_multiple_of(2)
                && (16..=4320).contains(&self.height)
                && self.height.is_multiple_of(2),
            "resolution must have even dimensions between 16x16 and 7680x4320"
        );
        ensure!(
            (1..=120).contains(&self.fps),
            "fps must be between 1 and 120"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    pub source: String,
    pub display_name: Option<String>,
    pub device: String,
    #[serde(default)]
    pub video: Video,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub source: String,
    pub output: String,
    #[serde(default)]
    pub video: Video,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

fn checked_path(input: &str) -> Result<()> {
    let path = Path::new(input);
    ensure!(
        path.is_absolute(),
        "media file paths must be absolute on the daemon host"
    );
    ensure!(
        !input.contains(['%', '\0', '\r', '\n']),
        "invalid media file path"
    );
    #[cfg(windows)]
    ensure!(
        !input[2..].contains(':'),
        "alternate data streams are unsupported"
    );
    Ok(())
}

fn checked_url(input: &str, schemes: &[&str]) -> Result<()> {
    let url = Url::parse(input).context("expected a media URL")?;
    ensure!(
        schemes.contains(&url.scheme()) && url.host().is_some(),
        "invalid media URL scheme or host"
    );
    Ok(())
}

fn required(value: &Option<String>) -> Result<&str> {
    value
        .as_deref()
        .filter(|v| !v.trim().is_empty() && !v.contains(['\0', '\r', '\n']))
        .context("a nonempty input or destination is required")
}

pub fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "IDs must be 1–64 ASCII letters, digits, hyphens or underscores"
    );
    Ok(())
}

impl Config {
    pub fn camera_name(&self, id: &str) -> Option<String> {
        let (index, (_, camera)) = self
            .cameras
            .iter()
            .enumerate()
            .find(|(_, (key, _))| *key == id)?;
        Some(camera.display_name.clone().unwrap_or_else(|| {
            if self.cameras.len() == 1 {
                DEFAULT_CAMERA_NAME.to_owned()
            } else {
                format!("{DEFAULT_CAMERA_NAME} {}", index + 1)
            }
        }))
    }

    pub fn validate(&self) -> Result<()> {
        for id in self
            .sources
            .keys()
            .chain(self.outputs.keys())
            .chain(self.routes.keys())
            .chain(self.cameras.keys())
        {
            validate_id(id)?;
        }
        for (id, source) in &self.sources {
            source.validate().with_context(|| format!("source {id}"))?;
        }
        for (id, output) in &self.outputs {
            output.validate().with_context(|| format!("output {id}"))?;
        }
        let mut output_ids = BTreeSet::new();
        let mut destinations = BTreeSet::new();
        for (id, route) in &self.routes {
            ensure!(
                self.sources.contains_key(&route.source),
                "route {id} references an unknown source"
            );
            let output = self
                .outputs
                .get(&route.output)
                .with_context(|| format!("route {id} references an unknown output"))?;
            if route.enabled {
                ensure!(
                    output_ids.insert(&route.output),
                    "output {} already has an enabled route",
                    route.output
                );
                if let Some(destination) = output.destination.as_deref() {
                    let destination = if cfg!(windows) && output.kind == OutputKind::File {
                        destination.replace('/', "\\").to_lowercase()
                    } else {
                        destination.to_owned()
                    };
                    ensure!(
                        destinations.insert(destination),
                        "multiple active routes share a destination"
                    );
                }
            }
            route
                .video
                .validate()
                .with_context(|| format!("route {id}"))?;
        }
        let mut devices = BTreeSet::new();
        for (id, camera) in &self.cameras {
            ensure!(
                self.sources.contains_key(&camera.source),
                "camera {id} references an unknown source"
            );
            ensure!(
                !camera.device.is_empty() && !camera.device.contains(['\0', '\r', '\n']),
                "camera {id} requires a device"
            );
            ensure!(
                devices.insert(&camera.device),
                "multiple cameras share a virtual device"
            );
            if let Some(name) = &camera.display_name {
                ensure!(
                    !name.trim().is_empty()
                        && name.chars().count() <= 128
                        && !name.chars().any(char::is_control),
                    "invalid display name for camera {id}"
                );
            }
            camera
                .video
                .validate()
                .with_context(|| format!("camera {id}"))?;
        }
        Ok(())
    }
}

impl Source {
    pub fn validate(&self) -> Result<()> {
        use SourceKind::*;
        ensure!(
            !self.play_once || self.kind == File,
            "play-once mode requires a media file source"
        );
        match self.kind {
            Test => ensure!(self.input.is_none(), "test sources take no input"),
            File => checked_path(required(&self.input)?)?,
            Rtsp => checked_url(required(&self.input)?, &["rtsp", "rtsps"])?,
            Rtmp => checked_url(required(&self.input)?, &["rtmp", "rtmps"])?,
            Http => checked_url(required(&self.input)?, &["http", "https"])?,
            Udp => checked_url(required(&self.input)?, &["udp"])?,
            Srt => checked_url(required(&self.input)?, &["srt"])?,
            Camera | Screen => {
                required(&self.input)?;
            }
        }
        Ok(())
    }
}

impl Output {
    pub fn validate(&self) -> Result<()> {
        use OutputKind::*;
        if let Some(url) = &self.playback_url {
            ensure!(
                !matches!(self.kind, File | Null),
                "only network outputs take a playback URL"
            );
            checked_url(
                url,
                &[
                    "http", "https", "rtsp", "rtsps", "rtmp", "rtmps", "udp", "srt",
                ],
            )
            .context("invalid playback URL")?;
        }
        match self.kind {
            Null => {
                if self.destination.is_some() {
                    bail!("null outputs take no destination");
                }
            }
            File => {
                let path = required(&self.destination)?;
                checked_path(path)?;
                ensure!(
                    Path::new(path)
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("ts")),
                    "file output must use the .ts extension"
                );
            }
            Udp => checked_url(required(&self.destination)?, &["udp"])?,
            Srt => checked_url(required(&self.destination)?, &["srt"])?,
            Rtmp => checked_url(required(&self.destination)?, &["rtmp", "rtmps"])?,
            Rtsp => checked_url(required(&self.destination)?, &["rtsp"])?,
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Change {
    PutSource { id: String, source: Source },
    RemoveSource { id: String },
    PutOutput { id: String, output: Output },
    RemoveOutput { id: String },
    PutRoute { id: String, route: Route },
    RemoveRoute { id: String },
    SetRouteEnabled { id: String, enabled: bool },
    PutCamera { id: String, camera: Camera },
    RemoveCamera { id: String },
    SwitchCamera { id: String, source: String },
}

impl Change {
    pub fn apply(self, config: &mut Config) -> Result<()> {
        match self {
            Self::PutSource { id, source } => {
                config.sources.insert(id, source);
            }
            Self::RemoveSource { id } => {
                config.sources.remove(&id).context("unknown source")?;
            }
            Self::PutOutput { id, output } => {
                config.outputs.insert(id, output);
            }
            Self::RemoveOutput { id } => {
                config.outputs.remove(&id).context("unknown output")?;
            }
            Self::PutRoute { id, route } => {
                config.routes.insert(id, route);
            }
            Self::RemoveRoute { id } => {
                config.routes.remove(&id).context("unknown route")?;
            }
            Self::SetRouteEnabled { id, enabled } => {
                config.routes.get_mut(&id).context("unknown route")?.enabled = enabled
            }
            Self::PutCamera { id, camera } => {
                config.cameras.insert(id, camera);
            }
            Self::RemoveCamera { id } => {
                config.cameras.remove(&id).context("unknown camera")?;
            }
            Self::SwitchCamera { id, source } => {
                config
                    .cameras
                    .get_mut(&id)
                    .context("unknown camera")?
                    .source = source
            }
        }
        config.validate()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Starting,
    Running,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub sources: usize,
    pub outputs: usize,
    pub cameras: usize,
    pub routes: usize,
    pub workers: BTreeMap<String, WorkerStatus>,
    #[serde(default)]
    pub services: Vec<ServiceStatus>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub name: String,
    pub state: String,
    pub detail: String,
    pub pid: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerStatus {
    pub state: String,
    pub pid: Option<u32>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Device {
    pub kind: String,
    pub input: String,
    pub name: String,
    #[serde(default)]
    pub virtual_camera: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capabilities {
    pub platform: String,
    pub ffmpeg: bool,
    pub virtual_camera: bool,
    pub virtual_camera_detail: String,
}
