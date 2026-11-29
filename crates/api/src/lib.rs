use axum::{
    extract::{Path, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use camora_core::{AgentState, Capabilities, Change, Config, Device, ServiceStatus, Status};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::sync::{watch, Mutex, Semaphore};

#[derive(Clone)]
pub struct App {
    inner: Arc<Mutex<Engine>>,
    token: Option<Arc<str>>,
    stop: watch::Sender<bool>,
    snapshots: Arc<Semaphore>,
}

struct Engine {
    config: Config,
    path: PathBuf,
    router: camora_routing::Router,
    logs: VecDeque<String>,
    worker_states: BTreeMap<String, String>,
    agents: BTreeMap<String, (AgentState, Instant)>,
    media_available: bool,
}

impl Engine {
    fn log(&mut self, text: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if self.logs.len() == 200 {
            self.logs.pop_front();
        }
        self.logs.push_back(format!("{now} {text}"));
        eprintln!("Camora {now} {text}");
    }

    async fn save(&mut self, config: Config) -> Result<(), ApiError> {
        let path = self.path.clone();
        let persisted = tokio::task::spawn_blocking(move || {
            camora_config::write(&path, &config)?;
            Ok::<_, anyhow::Error>(config)
        })
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
        self.config = persisted;
        self.router.reconcile(&self.config).await;
        self.log("Configuration saved");
        Ok(())
    }
}

impl App {
    pub async fn new(
        path: PathBuf,
        config: Config,
        token: Option<String>,
    ) -> (Self, watch::Receiver<bool>) {
        let (stop, receiver) = watch::channel(false);
        let mut engine = Engine {
            config,
            path,
            router: Default::default(),
            logs: VecDeque::new(),
            worker_states: BTreeMap::new(),
            agents: BTreeMap::new(),
            media_available: camora_media::available().await,
        };
        engine.router.reconcile(&engine.config).await;
        engine.log("Daemon started");
        (
            Self {
                inner: Arc::new(Mutex::new(engine)),
                token: token.map(Into::into),
                stop,
                snapshots: Arc::new(Semaphore::new(2)),
            },
            receiver,
        )
    }

    pub async fn supervise(&self, mut stop: watch::Receiver<bool>) {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    let mut engine = self.inner.lock().await;
                    engine.agents.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(25));
                    engine.router.tick().await;
                    let states: BTreeMap<_, _> = engine.router.status().into_iter()
                        .map(|(id, worker)| (id, worker.state)).collect();
                    for (id, state) in &states {
                        if engine.worker_states.get(id) != Some(state) {
                            engine.log(&format!("{id}: {state}"));
                        }
                    }
                    engine.worker_states = states;
                },
                _ = async { let _ = stop.wait_for(|stopped| *stopped).await; } => break,
            }
        }
    }

    pub async fn shutdown(&self) {
        let mut engine = self.inner.lock().await;
        engine.router.stop().await;
        engine.log("Daemon stopped");
    }

    pub fn router(self) -> Router {
        let api = Router::new()
            .route(
                "/health",
                get(|| async { Json(json!({"name":"Camora","ready":true})) }),
            )
            .route("/status", get(status))
            .route("/config", get(config).put(replace))
            .route("/changes", post(change))
            .route("/devices", get(devices))
            .route("/capabilities", get(capabilities))
            .route("/logs", get(logs))
            .route("/agents", get(agents))
            .route("/agents/{id}/heartbeat", post(heartbeat))
            .route("/sources/{id}/snapshot", get(snapshot))
            .route("/shutdown", post(stop))
            .route_layer(middleware::from_fn_with_state(self.clone(), authorize));
        Router::new()
            .nest("/api/v1", api)
            .route(
                "/",
                get(|| async { Html(include_str!("../../../apps/web/index.html")) }),
            )
            .route(
                "/camora.css",
                get(|| async {
                    asset(
                        "text/css; charset=utf-8",
                        include_str!("../../../apps/web/camora.css"),
                    )
                }),
            )
            .route(
                "/camora.js",
                get(|| async {
                    asset(
                        "text/javascript; charset=utf-8",
                        include_str!("../../../apps/web/camora.js"),
                    )
                }),
            )
            .route(
                "/icons.svg",
                get(|| async {
                    asset("image/svg+xml", include_str!("../../../apps/web/icons.svg"))
                }),
            )
            .route(
                "/camora.svg",
                get(|| async {
                    asset(
                        "image/svg+xml",
                        include_str!("../../../assets/branding/camora.svg"),
                    )
                }),
            )
            .with_state(self)
            .layer(middleware::from_fn(protect_browser))
    }
}

fn asset(content_type: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, content_type)], body)
}

async fn authorize(State(app): State<App>, request: Request, next: Next) -> Response {
    if let Some(token) = &app.token {
        let provided = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        if !provided.is_some_and(|v| bool::from(v.as_bytes().ct_eq(token.as_bytes()))) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"A valid Camora API token is required"})),
            )
                .into_response();
        }
    } else if !request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(is_local_host)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Configure CAMORA_API_TOKEN for remote access"})),
        )
            .into_response();
    }
    next.run(request).await
}

fn is_local_host(host: &str) -> bool {
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    matches!(authority.host(), "localhost" | "127.0.0.1" | "[::1]")
}

async fn protect_browser(request: Request, next: Next) -> Response {
    let headers = request.headers();
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
        || headers
            .get(header::ORIGIN)
            .is_some_and(|origin| !same_origin(origin, headers))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = match tokio::time::timeout(Duration::from_secs(20), next.run(request)).await
    {
        Ok(response) => response,
        Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
}

fn same_origin(origin: &axum::http::HeaderValue, headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(uri) = origin
        .to_str()
        .ok()
        .and_then(|v| v.parse::<axum::http::Uri>().ok())
    else {
        return false;
    };
    matches!(uri.scheme_str(), Some("http" | "https"))
        && uri
            .authority()
            .is_some_and(|a| a.as_str().eq_ignore_ascii_case(host))
}

struct ApiError(StatusCode, String);

impl ApiError {
    fn invalid(error: anyhow::Error) -> Self {
        Self(StatusCode::BAD_REQUEST, format!("{error:#}"))
    }
    fn internal(error: impl std::fmt::Display) -> Self {
        eprintln!("Camora configuration persistence failed: {error}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Camora could not save the configuration".into(),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

async fn status(State(app): State<App>) -> Json<Status> {
    let engine = app.inner.lock().await;
    let c = &engine.config;
    let bundled = std::env::var_os("CAMORA_BUNDLED_RUNTIME").is_some();
    let mut services = vec![
        ServiceStatus {
            name: "Camora daemon".into(),
            state: "running".into(),
            detail: "Control API and web dashboard".into(),
            pid: Some(std::process::id()),
        },
        ServiceStatus {
            name: "Media engine".into(),
            state: if engine.media_available {
                "ready"
            } else {
                "unavailable"
            }
            .into(),
            detail: if bundled {
                "Bundled FFmpeg"
            } else {
                "System FFmpeg"
            }
            .into(),
            pid: None,
        },
    ];
    services.extend(engine.router.services());
    let (virtual_camera, detail) = camora_virtual_camera::details();
    services.push(ServiceStatus {
        name: "Virtual camera provider".into(),
        state: if virtual_camera {
            "available"
        } else {
            "unavailable"
        }
        .into(),
        detail: detail.into(),
        pid: None,
    });
    if engine.agents.is_empty() {
        services.push(ServiceStatus {
            name: "Capture agents".into(),
            state: "idle".into(),
            detail: "No agents connected".into(),
            pid: None,
        });
    }
    for (id, (state, _)) in &engine.agents {
        let state = match state {
            AgentState::Starting => "starting",
            AgentState::Running => "running",
            AgentState::Error => "error",
        };
        services.push(ServiceStatus {
            name: format!("Capture agent {id}"),
            state: state.into(),
            detail: "Remote capture".into(),
            pid: None,
        });
    }
    Json(Status {
        version: env!("CARGO_PKG_VERSION").into(),
        sources: c.sources.len(),
        outputs: c.outputs.len(),
        cameras: c.cameras.len(),
        routes: c.routes.len(),
        workers: engine.router.status(),
        services,
    })
}

async fn config(State(app): State<App>) -> Json<Config> {
    Json(app.inner.lock().await.config.clone())
}

async fn replace(
    State(app): State<App>,
    Json(config): Json<Config>,
) -> Result<StatusCode, ApiError> {
    config.validate().map_err(ApiError::invalid)?;
    for camera in config.cameras.values().filter(|camera| camera.enabled) {
        camora_virtual_camera::validate_device(&camera.device)
            .and_then(|()| {
                camora_virtual_camera::validate_video(
                    camera.video.width,
                    camera.video.height,
                    camera.video.fps,
                )
            })
            .map_err(ApiError::invalid)?;
    }
    tokio::spawn(async move { app.inner.lock().await.save(config).await })
        .await
        .map_err(ApiError::internal)??;
    Ok(StatusCode::NO_CONTENT)
}

async fn change(
    State(app): State<App>,
    headers: HeaderMap,
    Json(change): Json<Change>,
) -> Result<StatusCode, ApiError> {
    if let Change::PutCamera { camera, .. } = &change {
        if camera.enabled {
            camora_virtual_camera::validate_device(&camera.device)
                .and_then(|()| {
                    camora_virtual_camera::validate_video(
                        camera.video.width,
                        camera.video.height,
                        camera.video.fps,
                    )
                })
                .map_err(ApiError::invalid)?;
        }
    }
    let create_only = headers
        .get("camora-create-only")
        .is_some_and(|value| value == "true");
    tokio::spawn(async move {
        let mut engine = app.inner.lock().await;
        if create_only {
            let config = &engine.config;
            let exists = match &change {
                Change::PutSource { id, .. } => config.sources.contains_key(id),
                Change::PutOutput { id, .. } => config.outputs.contains_key(id),
                Change::PutRoute { id, .. } => config.routes.contains_key(id),
                Change::PutCamera { id, .. } => config.cameras.contains_key(id),
                _ => false,
            };
            if exists {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "This ID already exists. Choose a different ID.".into(),
                ));
            }
        }
        let mut config = engine.config.clone();
        if let Change::SetCameraEnabled { id, enabled: true } = &change {
            if let Some(camera) = config.cameras.get(id) {
                camora_virtual_camera::validate_device(&camera.device)
                    .and_then(|()| {
                        camora_virtual_camera::validate_video(
                            camera.video.width,
                            camera.video.height,
                            camera.video.fps,
                        )
                    })
                    .map_err(ApiError::invalid)?;
            }
        }
        change.apply(&mut config).map_err(ApiError::invalid)?;
        engine.save(config).await
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(StatusCode::NO_CONTENT)
}

async fn devices() -> Json<Vec<Device>> {
    Json(camora_media::discover().await)
}

async fn capabilities(State(app): State<App>) -> Json<Capabilities> {
    let mut ffmpeg = app.inner.lock().await.media_available;
    if !ffmpeg {
        ffmpeg = camora_media::available().await;
        if ffmpeg {
            app.inner.lock().await.media_available = true;
        }
    }
    let (virtual_camera, detail) = camora_virtual_camera::details();
    Json(Capabilities {
        platform: std::env::consts::OS.into(),
        ffmpeg,
        virtual_camera,
        virtual_camera_detail: detail.into(),
    })
}

async fn agents(State(app): State<App>) -> Json<BTreeMap<String, AgentState>> {
    let engine = app.inner.lock().await;
    Json(
        engine
            .agents
            .iter()
            .map(|(id, (status, _))| (id.clone(), *status))
            .collect(),
    )
}

async fn heartbeat(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(status): Json<AgentState>,
) -> Result<StatusCode, ApiError> {
    if app.token.is_none() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Configure an API token to register Camora agents".into(),
        ));
    }
    camora_core::validate_id(&id).map_err(ApiError::invalid)?;
    let mut engine = app.inner.lock().await;
    if engine.agents.len() >= 256 && !engine.agents.contains_key(&id) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Camora agent capacity reached".into(),
        ));
    }
    engine.agents.insert(id, (status, Instant::now()));
    Ok(StatusCode::NO_CONTENT)
}

async fn logs(State(app): State<App>) -> Json<Vec<String>> {
    Json(app.inner.lock().await.logs.iter().cloned().collect())
}

async fn snapshot(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let _permit = app.snapshots.try_acquire().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "All preview workers are busy".into(),
        )
    })?;
    let source = app
        .inner
        .lock()
        .await
        .config
        .sources
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Unknown source".into()))?;
    let image = camora_media::snapshot(&source)
        .await
        .map_err(ApiError::invalid)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], image))
}

async fn stop(State(app): State<App>) -> Json<Value> {
    app.stop.send_replace(true);
    Json(json!({"stopping": true}))
}
