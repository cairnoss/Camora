mod local_hls;
mod local_rtsp;

use camora_core::{Config, Output, ServiceStatus, Source, Video, WorkerStatus};
use camora_media::MediaChild;
use std::net::SocketAddr;
use std::path::Path;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Clone, PartialEq, Eq)]
struct Job {
    source: Source,
    output: Option<Output>,
    local_rtsp: Option<SocketAddr>,
    local_hls: Option<local_hls::HlsTarget>,
    device: Option<String>,
    #[cfg(all(windows, target_env = "msvc"))]
    camera_name: Option<String>,
    video: Video,
}

struct Worker {
    job: Job,
    child: Option<MediaChild>,
    #[cfg(all(windows, target_env = "msvc"))]
    camera: Option<camora_virtual_camera::windows::Publisher>,
    progress: Arc<Mutex<Option<Instant>>>,
    started: Instant,
    retry_at: Instant,
    error: Option<String>,
    completed: bool,
}

impl Worker {
    fn new(job: Job) -> Self {
        let now = Instant::now();
        Self {
            job,
            child: None,
            #[cfg(all(windows, target_env = "msvc"))]
            camera: None,
            progress: Arc::default(),
            started: now,
            retry_at: now,
            error: None,
            completed: false,
        }
    }

    async fn stop(&mut self) {
        #[cfg(all(windows, target_env = "msvc"))]
        if let Some(camera) = self.camera.take() {
            camera.stop().await;
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.process.kill().await;
        }
    }

    fn fail(&mut self, message: String) {
        self.child = None;
        self.error = Some(message);
        self.retry_at = Instant::now() + Duration::from_secs(5);
    }

    async fn tick(&mut self, local_hls_playlist: Option<&Path>) {
        if self.completed {
            return;
        }
        #[cfg(all(windows, target_env = "msvc"))]
        if self
            .camera
            .as_ref()
            .is_some_and(|camera| !camera.is_alive())
        {
            self.stop().await;
            self.fail("The Windows virtual camera frame pipe closed".into());
            return;
        }
        if let Some(child) = &mut self.child {
            match child.process.try_wait() {
                Ok(None) => {
                    let last_frame = self.progress.lock().unwrap().unwrap_or(self.started);
                    if last_frame.elapsed() >= Duration::from_secs(20) {
                        self.stop().await;
                        self.fail("FFmpeg produced no new frames for 20 seconds".into());
                    }
                    return;
                }
                Ok(Some(status)) if self.job.source.play_once && status.success() => {
                    self.stop().await;
                    self.completed = true;
                    return;
                }
                Ok(Some(status)) => {
                    self.stop().await;
                    self.fail(format!("FFmpeg exited ({status}). Check the source, destination and FFmpeg codecs."));
                }
                Err(_) => {
                    self.stop().await;
                    self.fail("Camora could not query the FFmpeg process".into());
                }
            }
        }
        if Instant::now() < self.retry_at {
            return;
        }
        let job = &self.job;
        match camora_media::start(
            &job.source,
            job.output.as_ref(),
            job.device.as_deref(),
            &job.video,
            local_hls_playlist,
        ) {
            Ok(mut child) => {
                #[cfg(all(windows, target_env = "msvc"))]
                if let Some((device, name)) = job.device.as_deref().zip(job.camera_name.as_ref()) {
                    let stdout = child
                        .process
                        .stdout
                        .take()
                        .expect("Windows camera uses a frame pipe");
                    match camora_virtual_camera::windows::Publisher::start(
                        stdout,
                        device,
                        name.clone(),
                        job.video.width,
                        job.video.height,
                        job.video.fps,
                    )
                    .await
                    {
                        Ok(publisher) => self.camera = Some(publisher),
                        Err(error) => {
                            let _ = child.process.kill().await;
                            self.fail(format!("{error:#}"));
                            return;
                        }
                    }
                }
                self.started = Instant::now();
                self.progress = Arc::default();
                if let Some(stderr) = child.process.stderr.take() {
                    let progress = self.progress.clone();
                    tokio::spawn(async move {
                        let mut lines = BufReader::new(stderr).lines();
                        let mut last_frame = 0;
                        while let Ok(Some(line)) = lines.next_line().await {
                            if let Some(frame) = line
                                .strip_prefix("frame=")
                                .and_then(|n| n.trim().parse::<u64>().ok())
                            {
                                if frame > last_frame {
                                    last_frame = frame;
                                    *progress.lock().unwrap() = Some(Instant::now());
                                }
                            }
                        }
                    });
                }
                self.child = Some(child);
                self.error = None;
            }
            Err(error) => self.fail(error.to_string()),
        }
    }

    fn status(&self) -> WorkerStatus {
        let state = if self.completed {
            "completed"
        } else if self.error.is_some() {
            "error"
        } else if self.progress.lock().unwrap().is_some() {
            "running"
        } else {
            "starting"
        };
        WorkerStatus {
            state: state.into(),
            pid: self.child.as_ref().and_then(|child| child.process.id()),
            error: self.error.clone(),
        }
    }
}

#[derive(Default)]
pub struct Router {
    workers: BTreeMap<String, Worker>,
    rtsp: local_rtsp::LocalRtsp,
    hls: local_hls::LocalHls,
}

impl Router {
    pub async fn reconcile(&mut self, config: &Config) {
        let mut desired = BTreeMap::new();
        for (id, route) in config.routes.iter().filter(|(_, route)| route.enabled) {
            let mut output = config.outputs[&route.output].clone();
            output.playback_url = None;
            let local_rtsp = local_rtsp::endpoint(&mut output);
            let local_hls = local_hls::endpoint(&output);
            desired.insert(
                format!("route/{id}"),
                Job {
                    source: config.sources[&route.source].clone(),
                    output: Some(output),
                    local_rtsp,
                    local_hls,
                    device: None,
                    #[cfg(all(windows, target_env = "msvc"))]
                    camera_name: None,
                    video: route.video.clone(),
                },
            );
        }
        for (id, camera) in config.cameras.iter().filter(|(_, camera)| camera.enabled) {
            desired.insert(
                format!("camera/{id}"),
                Job {
                    source: config.sources[&camera.source].clone(),
                    output: None,
                    local_rtsp: None,
                    local_hls: None,
                    device: Some(camera.device.clone()),
                    #[cfg(all(windows, target_env = "msvc"))]
                    camera_name: config.camera_name(id),
                    video: camera.video.clone(),
                },
            );
        }
        let replaced: Vec<_> = self
            .workers
            .iter()
            .filter(|(id, worker)| desired.get(*id) != Some(&worker.job))
            .map(|(id, _)| id.clone())
            .collect();
        for id in replaced {
            if let Some(mut worker) = self.workers.remove(&id) {
                worker.stop().await;
            }
        }
        self.rtsp
            .reconcile(desired.values().filter_map(|job| job.local_rtsp).collect())
            .await;
        self.hls
            .reconcile(
                desired
                    .values()
                    .filter_map(|job| job.local_hls.clone())
                    .collect(),
            )
            .await;
        for (id, job) in desired {
            self.workers.entry(id).or_insert_with(|| Worker::new(job));
        }
        self.tick().await;
    }

    pub async fn tick(&mut self) {
        self.rtsp.tick().await;
        self.hls.tick().await;
        for worker in self.workers.values_mut() {
            let rtsp_ready = worker
                .job
                .local_rtsp
                .is_none_or(|address| self.rtsp.ready(address));
            let hls_ready = worker
                .job
                .local_hls
                .as_ref()
                .is_none_or(|target| self.hls.ready(target.address));
            if rtsp_ready && hls_ready {
                let hls_playlist = worker
                    .job
                    .local_hls
                    .as_ref()
                    .and_then(|target| self.hls.playlist_path(target));
                worker.tick(hls_playlist.as_deref()).await;
            } else if worker.child.is_some() {
                worker.stop().await;
                worker.progress = Arc::default();
            }
        }
    }

    pub fn services(&self) -> Vec<ServiceStatus> {
        let mut services = self.rtsp.status();
        services.extend(self.hls.status());
        services
    }

    pub fn status(&self) -> BTreeMap<String, WorkerStatus> {
        self.workers
            .iter()
            .map(|(id, worker)| (id.clone(), worker.status()))
            .collect()
    }

    pub async fn stop(&mut self) {
        for worker in self.workers.values_mut() {
            worker.stop().await;
        }
        self.workers.clear();
        self.rtsp.stop().await;
        self.hls.stop().await;
    }
}
