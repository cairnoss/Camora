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
    Hls,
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
                    let destination = if output.kind == OutputKind::Hls {
                        normalized_hls_key(destination)?
                    } else if cfg!(windows) && output.kind == OutputKind::File {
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
            Hls => {
                let raw = required(&self.destination)?;
                checked_url(raw, &["http", "https"])?;
                let url = Url::parse(raw).context("expected an HLS URL")?;
                ensure!(
                    url.query().is_none() && url.fragment().is_none(),
                    "HLS output URL must not include a query or fragment"
                );
                parse_hls_path(url.path())?;
            }
        }
        Ok(())
    }
}

pub fn parse_hls_path(path: &str) -> Result<(String, String)> {
    ensure!(
        !path.contains(['\\', '%', '\0', '\r', '\n']) && !path.contains(".."),
        "invalid HLS path"
    );
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            continue;
        }
        ensure!(
            segment.len() <= 64
                && !segment.starts_with('.')
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
            "invalid HLS path segment"
        );
        segments.push(segment);
    }
    if let Some(last) = segments.last().copied() {
        if last.len() > 5 && last.to_ascii_lowercase().ends_with(".m3u8") {
            let prefix = if segments.len() == 1 {
                String::new()
            } else {
                format!("/{}", segments[..segments.len() - 1].join("/"))
            };
            return Ok((prefix, last.to_owned()));
        }
    }
    let prefix = if segments.is_empty() {
        String::new()
    } else {
        format!("/{}", segments.join("/"))
    };
    Ok((prefix, "index.m3u8".to_owned()))
}

fn normalized_hls_key(input: &str) -> Result<String> {
    let url = Url::parse(input).context("expected an HLS URL")?;
    let host = url.host_str().context("HLS URL requires a host")?;
    let bare = host.trim_matches(['[', ']']);
    let normalized_host = if bare.eq_ignore_ascii_case("localhost") {
        "127.0.0.1".to_owned()
    } else if bare.contains(':') {
        format!("[{}]", bare.to_ascii_lowercase())
    } else {
        bare.to_ascii_lowercase()
    };
    let port = url
        .port_or_known_default()
        .context("HLS URL requires a port")?;
    let (mount_prefix, _) = parse_hls_path(url.path())?;
    Ok(format!(
        "{}://{normalized_host}:{port}{mount_prefix}",
        url.scheme()
    ))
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
    SetCameraEnabled { id: String, enabled: bool },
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
            Self::SetCameraEnabled { id, enabled } => {
                config
                    .cameras
                    .get_mut(&id)
                    .context("unknown camera")?
                    .enabled = enabled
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> Config {
        let mut config = Config::default();
        config.sources.insert(
            "test-pattern".into(),
            Source {
                kind: SourceKind::Test,
                input: None,
                play_once: false,
            },
        );
        config
    }

    #[test]
    fn camera_changes_apply_and_validate() -> Result<()> {
        let mut config = test_config();
        Change::PutCamera {
            id: "cam-1".into(),
            camera: Camera {
                source: "test-pattern".into(),
                display_name: Some("Studio Cam".into()),
                device: "windows-1".into(),
                video: Video {
                    width: 1920,
                    height: 1080,
                    fps: 60,
                },
                enabled: true,
            },
        }
        .apply(&mut config)?;
        assert_eq!(config.camera_name("cam-1").as_deref(), Some("Studio Cam"));
        assert!(config.cameras["cam-1"].enabled);

        Change::SetCameraEnabled {
            id: "cam-1".into(),
            enabled: false,
        }
        .apply(&mut config)?;
        assert!(!config.cameras["cam-1"].enabled);

        Change::SwitchCamera {
            id: "cam-1".into(),
            source: "test-pattern".into(),
        }
        .apply(&mut config)?;

        Change::RemoveCamera { id: "cam-1".into() }.apply(&mut config)?;
        assert!(config.cameras.is_empty());
        Ok(())
    }

    #[test]
    fn camera_validation_rejects_unknown_source_and_duplicate_device() {
        let mut config = test_config();
        let err = Change::PutCamera {
            id: "cam-1".into(),
            camera: Camera {
                source: "missing".into(),
                display_name: None,
                device: "windows-1".into(),
                video: Video::default(),
                enabled: true,
            },
        }
        .apply(&mut config)
        .unwrap_err();
        assert!(err.to_string().contains("unknown source"));

        Change::PutCamera {
            id: "cam-1".into(),
            camera: Camera {
                source: "test-pattern".into(),
                display_name: None,
                device: "windows-1".into(),
                video: Video::default(),
                enabled: true,
            },
        }
        .apply(&mut config)
        .unwrap();

        let err = Change::PutCamera {
            id: "cam-2".into(),
            camera: Camera {
                source: "test-pattern".into(),
                display_name: None,
                device: "windows-1".into(),
                video: Video::default(),
                enabled: true,
            },
        }
        .apply(&mut config)
        .unwrap_err();
        assert!(err.to_string().contains("virtual device"));
    }

    #[test]
    fn hls_output_validation_and_collisions() -> Result<()> {
        assert_eq!(
            parse_hls_path("/live/index.m3u8")?,
            ("/live".into(), "index.m3u8".into())
        );
        assert_eq!(
            parse_hls_path("/live")?,
            ("/live".into(), "index.m3u8".into())
        );
        assert_eq!(
            parse_hls_path("/stream.m3u8")?,
            (String::new(), "stream.m3u8".into())
        );
        assert!(parse_hls_path("/live/../secret.m3u8").is_err());

        let mut config = test_config();
        Change::PutOutput {
            id: "hls-a".into(),
            output: Output {
                kind: OutputKind::Hls,
                destination: Some("http://127.0.0.1:8888/live".into()),
                playback_url: None,
            },
        }
        .apply(&mut config)?;
        Change::PutOutput {
            id: "hls-b".into(),
            output: Output {
                kind: OutputKind::Hls,
                destination: Some("http://localhost:8888/live/index.m3u8".into()),
                playback_url: None,
            },
        }
        .apply(&mut config)?;
        Change::PutOutput {
            id: "hls-c".into(),
            output: Output {
                kind: OutputKind::Hls,
                destination: Some("http://127.0.0.1:8888/other/index.m3u8".into()),
                playback_url: None,
            },
        }
        .apply(&mut config)?;

        Change::PutRoute {
            id: "route-a".into(),
            route: Route {
                source: "test-pattern".into(),
                output: "hls-a".into(),
                video: Video::default(),
                enabled: true,
            },
        }
        .apply(&mut config)?;

        // Same mount on localhost:8888/live collides with 127.0.0.1:8888/live.
        let mut candidate = config.clone();
        let collision = Change::PutRoute {
            id: "route-b".into(),
            route: Route {
                source: "test-pattern".into(),
                output: "hls-b".into(),
                video: Video::default(),
                enabled: true,
            },
        }
        .apply(&mut candidate);
        assert!(collision.is_err());

        // Different mount on same host/port is allowed.
        Change::PutRoute {
            id: "route-c".into(),
            route: Route {
                source: "test-pattern".into(),
                output: "hls-c".into(),
                video: Video::default(),
                enabled: true,
            },
        }
        .apply(&mut config)?;

        // Query strings and fragments are rejected.
        assert!(Output {
            kind: OutputKind::Hls,
            destination: Some("http://127.0.0.1:8888/live/index.m3u8?token=1".into()),
            playback_url: None,
        }
        .validate()
        .is_err());
        Ok(())
    }
}
