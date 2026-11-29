use axum::{
    body::Body,
    extract::{Path as AxumPath, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use camora_core::{Output, OutputKind, ServiceStatus};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{watch, RwLock},
    task::JoinHandle,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HlsTarget {
    pub address: SocketAddr,
    pub mount: String,
    pub playlist: String,
}

type RouteMap = Arc<RwLock<BTreeMap<String, (PathBuf, String)>>>;

#[derive(Default)]
pub struct LocalHls {
    mounts: BTreeMap<(SocketAddr, String), Mount>,
    servers: BTreeMap<SocketAddr, Server>,
}

struct Mount {
    dir: tempfile::TempDir,
    playlist: String,
}

struct Server {
    routes: RouteMap,
    shutdown: Option<watch::Sender<bool>>,
    task: Option<JoinHandle<()>>,
    state: &'static str,
    detail: String,
    retry_at: Instant,
}

pub fn endpoint(output: &Output) -> Option<HlsTarget> {
    if output.kind != OutputKind::Hls {
        return None;
    }
    let url = url::Url::parse(output.destination.as_ref()?).ok()?;
    if url.scheme() != "http" {
        return None;
    }
    let host = url.host_str()?.trim_matches(['[', ']']);
    let address = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host.parse::<IpAddr>().ok()?
    };
    if !(address.is_loopback() || address.is_unspecified()) {
        return None;
    }
    let port = url.port_or_known_default()?;
    let (mount, playlist) = camora_core::parse_hls_path(url.path()).ok()?;
    Some(HlsTarget {
        address: SocketAddr::new(address, port),
        mount,
        playlist,
    })
}

impl LocalHls {
    pub async fn reconcile(&mut self, targets: BTreeSet<HlsTarget>) {
        let desired: BTreeMap<(SocketAddr, String), String> = targets
            .into_iter()
            .map(|target| ((target.address, target.mount), target.playlist))
            .collect();

        self.mounts
            .retain(|key, mount| desired.get(key) == Some(&mount.playlist));

        for (key, playlist) in &desired {
            if !self.mounts.contains_key(key) {
                if let Ok(dir) = tempfile::Builder::new().prefix("camora-hls-").tempdir() {
                    self.mounts.insert(
                        key.clone(),
                        Mount {
                            dir,
                            playlist: playlist.clone(),
                        },
                    );
                }
            }
        }

        let mut by_address: BTreeMap<SocketAddr, BTreeMap<String, (PathBuf, String)>> =
            BTreeMap::new();
        for ((address, mount_path), mount) in &self.mounts {
            by_address.entry(*address).or_default().insert(
                mount_path.clone(),
                (mount.dir.path().to_path_buf(), mount.playlist.clone()),
            );
        }

        let removed: Vec<_> = self
            .servers
            .keys()
            .filter(|address| !by_address.contains_key(address))
            .copied()
            .collect();
        for address in removed {
            if let Some(mut server) = self.servers.remove(&address) {
                server.stop().await;
            }
        }

        for (address, map) in by_address {
            if let Some(server) = self.servers.get_mut(&address) {
                *server.routes.write().await = map;
            } else {
                self.servers.insert(
                    address,
                    Server {
                        routes: Arc::new(RwLock::new(map)),
                        shutdown: None,
                        task: None,
                        state: "starting",
                        detail: "Preparing local HLS listener".into(),
                        retry_at: Instant::now(),
                    },
                );
            }
        }
    }

    pub async fn tick(&mut self) {
        for (address, server) in &mut self.servers {
            if let Some(task) = &server.task {
                if !task.is_finished() {
                    continue;
                }
                server.task = None;
                server.shutdown = None;
                server.state = "error";
                server.detail = "The local HLS listener stopped unexpectedly".into();
                server.retry_at = Instant::now() + Duration::from_secs(5);
            }
            if Instant::now() < server.retry_at {
                continue;
            }
            match TcpListener::bind(*address).await {
                Ok(listener) => {
                    let (tx, mut rx) = watch::channel(false);
                    let app = build_router(server.routes.clone());
                    let task = tokio::spawn(async move {
                        let _ = axum::serve(listener, app)
                            .with_graceful_shutdown(async move {
                                let _ = rx.wait_for(|stopped| *stopped).await;
                            })
                            .await;
                    });
                    server.shutdown = Some(tx);
                    server.task = Some(task);
                    server.state = "running";
                    server.detail = "Managed by Camora".into();
                }
                Err(error) => {
                    server.state = "error";
                    server.detail = format!("Cannot bind the local HLS address: {error}");
                    server.retry_at = Instant::now() + Duration::from_secs(5);
                }
            }
        }
    }

    pub fn ready(&self, address: SocketAddr) -> bool {
        self.servers
            .get(&address)
            .is_some_and(|server| server.state == "running")
    }

    pub fn playlist_path(&self, target: &HlsTarget) -> Option<PathBuf> {
        let mount = self.mounts.get(&(target.address, target.mount.clone()))?;
        Some(mount.dir.path().join(&mount.playlist))
    }

    pub fn status(&self) -> Vec<ServiceStatus> {
        if self.servers.is_empty() {
            return vec![ServiceStatus {
                name: "Local HLS".into(),
                state: "idle".into(),
                detail: "Starts when an enabled route publishes to a local HTTP HLS address".into(),
                pid: None,
            }];
        }
        self.servers
            .iter()
            .map(|(address, server)| ServiceStatus {
                name: format!("Local HLS on {address}"),
                state: server.state.into(),
                detail: server.detail.clone(),
                pid: (server.state == "running").then_some(std::process::id()),
            })
            .collect()
    }

    pub async fn stop(&mut self) {
        for (_, mut server) in std::mem::take(&mut self.servers) {
            server.stop().await;
        }
        self.mounts.clear();
    }
}

impl Server {
    async fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            tx.send_replace(true);
        }
        if let Some(mut task) = self.task.take() {
            tokio::select! {
                _ = &mut task => {}
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    task.abort();
                }
            }
        }
    }
}

fn build_router(routes: RouteMap) -> Router {
    Router::new()
        .route("/", get(serve_root).options(preflight))
        .route("/{*path}", get(serve_path).options(preflight))
        .with_state(routes)
}

async fn preflight() -> Response {
    (
        StatusCode::NO_CONTENT,
        [
            (
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            ),
            (
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, HEAD, OPTIONS"),
            ),
        ],
    )
        .into_response()
}

async fn serve_root(State(routes): State<RouteMap>) -> Response {
    serve_inner(routes, "").await
}

async fn serve_path(State(routes): State<RouteMap>, AxumPath(path): AxumPath<String>) -> Response {
    serve_inner(routes, &path).await
}

fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

async fn serve_inner(routes: RouteMap, raw_path: &str) -> Response {
    let trimmed = raw_path.trim_matches('/');
    let normalized = if trimmed.is_empty() {
        String::new()
    } else {
        format!("/{trimmed}")
    };

    let target = {
        let map = routes.read().await;
        if let Some((_, playlist)) = map.get(&normalized) {
            let location = if normalized.is_empty() {
                format!("/{playlist}")
            } else {
                format!("{normalized}/{playlist}")
            };
            return match HeaderValue::from_str(&location) {
                Ok(location) => (
                    StatusCode::TEMPORARY_REDIRECT,
                    [
                        (header::LOCATION, location),
                        (
                            header::ACCESS_CONTROL_ALLOW_ORIGIN,
                            HeaderValue::from_static("*"),
                        ),
                    ],
                )
                    .into_response(),
                Err(_) => StatusCode::NOT_FOUND.into_response(),
            };
        }
        let (mount_key, file_name) = match normalized.rsplit_once('/') {
            Some((prefix, file)) => (prefix, file),
            None => ("", normalized.as_str()),
        };
        map.get(mount_key).and_then(|(dir, playlist)| {
            if safe_file_name(file_name) && (file_name == playlist || file_name.ends_with(".ts")) {
                Some((dir.join(file_name), file_name == playlist))
            } else {
                None
            }
        })
    };

    let Some((path, is_playlist)) = target else {
        return (
            StatusCode::NOT_FOUND,
            [(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            )],
        )
            .into_response();
    };

    match tokio::task::spawn_blocking(move || std::fs::read(&path)).await {
        Ok(Ok(bytes)) => {
            let (content_type, cache_control) = if is_playlist {
                (
                    "application/vnd.apple.mpegurl; charset=utf-8",
                    "no-cache, no-store",
                )
            } else {
                ("video/mp2t", "public, max-age=10")
            };
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
                    (
                        header::CACHE_CONTROL,
                        HeaderValue::from_static(cache_control),
                    ),
                    (
                        header::ACCESS_CONTROL_ALLOW_ORIGIN,
                        HeaderValue::from_static("*"),
                    ),
                    (
                        header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    ),
                ],
                Body::from(bytes),
            )
                .into_response()
        }
        _ => (
            StatusCode::NOT_FOUND,
            [(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            )],
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn endpoint_detects_local_and_rejects_remote_hls() {
        let local = Output {
            kind: OutputKind::Hls,
            destination: Some("http://127.0.0.1:8888/live/index.m3u8".into()),
            playback_url: None,
        };
        let target = endpoint(&local).expect("local IPv4 HLS");
        assert_eq!(target.address, "127.0.0.1:8888".parse().unwrap());
        assert_eq!(target.mount, "/live");
        assert_eq!(target.playlist, "index.m3u8");

        let localhost = Output {
            kind: OutputKind::Hls,
            destination: Some("http://localhost:8888/cam".into()),
            playback_url: None,
        };
        let target = endpoint(&localhost).expect("localhost HLS");
        assert_eq!(target.address, "127.0.0.1:8888".parse().unwrap());
        assert_eq!(target.mount, "/cam");
        assert_eq!(target.playlist, "index.m3u8");

        let any = Output {
            kind: OutputKind::Hls,
            destination: Some("http://0.0.0.0:8888/stream.m3u8".into()),
            playback_url: None,
        };
        let target = endpoint(&any).expect("0.0.0.0 HLS");
        assert_eq!(target.address, "0.0.0.0:8888".parse().unwrap());
        assert_eq!(target.mount, "");
        assert_eq!(target.playlist, "stream.m3u8");

        let remote = Output {
            kind: OutputKind::Hls,
            destination: Some("https://cdn.example.com/live/index.m3u8".into()),
            playback_url: None,
        };
        assert!(endpoint(&remote).is_none());
    }

    async fn http_get(address: SocketAddr, path: &str) -> anyhow::Result<String> {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    #[tokio::test]
    async fn local_hls_serves_playlist_segments_and_rejects_traversal() -> anyhow::Result<()> {
        let probe = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = probe.local_addr()?.port();
        drop(probe);

        let address: SocketAddr = format!("127.0.0.1:{port}").parse()?;
        let target = HlsTarget {
            address,
            mount: "/smoke".into(),
            playlist: "index.m3u8".into(),
        };

        let mut hls = LocalHls::default();
        hls.reconcile(BTreeSet::from([target.clone()])).await;
        hls.tick().await;
        assert!(hls.ready(address));

        let playlist_path = hls.playlist_path(&target).expect("playlist path");
        let dir = playlist_path.parent().expect("mount dir");
        std::fs::File::create(&playlist_path)?.write_all(b"#EXTM3U\nseg_00000.ts\n")?;
        std::fs::File::create(dir.join("seg_00000.ts"))?.write_all(b"TSDATA")?;

        let playlist_resp = http_get(address, "/smoke/index.m3u8").await?;
        assert!(playlist_resp.contains("200 OK"));
        assert!(playlist_resp.contains("application/vnd.apple.mpegurl"));
        assert!(playlist_resp.contains("access-control-allow-origin: *"));
        assert!(playlist_resp.contains("#EXTM3U"));

        let seg_resp = http_get(address, "/smoke/seg_00000.ts").await?;
        assert!(seg_resp.contains("200 OK"));
        assert!(seg_resp.contains("video/mp2t"));
        assert!(seg_resp.contains("TSDATA"));

        let redirect_resp = http_get(address, "/smoke").await?;
        assert!(redirect_resp.contains("307 Temporary Redirect"));
        assert!(redirect_resp.contains("location: /smoke/index.m3u8"));

        let bad_resp = http_get(address, "/smoke/../secret.txt").await?;
        assert!(bad_resp.contains("404 Not Found"));

        hls.stop().await;
        Ok(())
    }
}
