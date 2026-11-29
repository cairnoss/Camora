use anyhow::{bail, ensure, Context, Result};
use camora_core::{Device, Output, OutputKind, Source, SourceKind, Video};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::process::{Child, Command};

#[cfg(windows)]
mod windows;

pub struct MediaChild {
    pub process: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

pub fn background_command(executable: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(executable);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::DETACHED_PROCESS);
    command.stdin(Stdio::null()).kill_on_drop(true);
    command
}

fn ffmpeg() -> Command {
    background_command(std::env::var_os("CAMORA_FFMPEG_PATH").unwrap_or_else(|| "ffmpeg".into()))
}

fn dshow_video_input(input: &str) -> String {
    let name = input.strip_prefix("video=").unwrap_or(input);
    format!("video={}", name.replace(':', r"\:"))
}

fn command(source: &Source, pace: bool) -> Result<Command> {
    source.validate()?;
    let mut command = ffmpeg();
    command
        .args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-filter_threads",
            "1",
        ])
        .stderr(Stdio::null());
    let input = source.input.as_deref().unwrap_or_default();
    use SourceKind::*;
    match source.kind {
        Test => {
            if pace {
                command.arg("-re");
            }
            command.args(["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30"]);
        }
        File => {
            ensure!(
                fs::metadata(input).context("read input file")?.is_file(),
                "input must be a regular file"
            );
            if pace {
                command.arg("-re");
                if !source.play_once {
                    command.args(["-stream_loop", "-1"]);
                }
            }
            command.args(["-protocol_whitelist", "file,crypto,data", "-i", input]);
        }
        Rtsp => {
            command.args(["-rtsp_transport", "tcp", "-timeout", "5000000", "-i", input]);
        }
        Http | Rtmp | Udp | Srt => {
            let protocols = match source.kind {
                Http => "http,https,tcp,tls,crypto",
                Rtmp => "rtmp,rtmps,tcp,tls",
                Udp => "udp",
                Srt => "srt",
                _ => unreachable!(),
            };
            command.args([
                "-protocol_whitelist",
                protocols,
                "-rw_timeout",
                "5000000",
                "-i",
                input,
            ]);
        }
        Camera => {
            if cfg!(target_os = "windows") {
                command.args([
                    "-f",
                    "dshow",
                    "-rtbufsize",
                    "64M",
                    "-i",
                    &dshow_video_input(input),
                ]);
            } else if cfg!(target_os = "macos") && input.bytes().all(|b| b.is_ascii_digit()) {
                command.args(["-f", "avfoundation", "-i", &format!("{input}:none")]);
            } else if cfg!(target_os = "linux") {
                let index = input.strip_prefix("/dev/video").unwrap_or_default();
                ensure!(
                    !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()),
                    "use /dev/videoN"
                );
                command.args(["-f", "v4l2", "-i", input]);
            } else {
                bail!("use a numeric AVFoundation camera index on macOS");
            }
        }
        Screen => {
            command.args(["-framerate", "30"]);
            if cfg!(target_os = "windows") && input == "desktop" {
                command.args(["-f", "gdigrab", "-i", "desktop"]);
            } else if cfg!(target_os = "linux") && input.starts_with(':') {
                command.args(["-f", "x11grab", "-i", input]);
            } else if cfg!(target_os = "macos") && input.bytes().all(|b| b.is_ascii_digit()) {
                command.args(["-f", "avfoundation", "-i", &format!("{input}:none")]);
            } else {
                bail!("use desktop on Windows, an X11 display on Linux or an AVFoundation screen index on macOS");
            }
        }
    }
    Ok(command)
}

pub fn start(
    source: &Source,
    output: Option<&Output>,
    device: Option<&str>,
    video: &Video,
    local_hls_playlist: Option<&Path>,
) -> Result<MediaChild> {
    let mut command = command(source, true)?;
    command.args([
        "-map", "0:v:0", "-an", "-vf",
        &format!("scale={}:{}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={}:{}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={}",
            video.width, video.height, video.width, video.height, video.fps),
        "-progress", "pipe:2", "-nostats",
    ]);
    if let Some(device) = device {
        camora_virtual_camera::validate_device(device)?;
        camora_virtual_camera::validate_video(video.width, video.height, video.fps)?;
        #[cfg(all(windows, target_env = "msvc"))]
        command.stdout(Stdio::piped()).args([
            "-c:v", "rawvideo", "-pix_fmt", "nv12", "-threads", "1", "-f", "rawvideo", "pipe:1",
        ]);
        #[cfg(not(all(windows, target_env = "msvc")))]
        command.args([
            "-c:v", "rawvideo", "-pix_fmt", "yuv420p", "-threads", "1", "-f", "v4l2", device,
        ]);
    } else if let Some(output) = output {
        output.validate()?;
        let destination = output.destination.as_deref().unwrap_or_default();
        if output.kind == OutputKind::Null {
            command.args(["-f", "null", "-"]);
        } else {
            command.args([
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-tune",
                "zerolatency",
                "-pix_fmt",
                "yuv420p",
                "-threads",
                "2",
                "-g",
                &(video.fps * 2).to_string(),
            ]);
            match output.kind {
                OutputKind::File => {
                    let file = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(destination)
                        .context("create recording at a fresh .ts destination")?;
                    command
                        .stdout(Stdio::from(file))
                        .args(["-f", "mpegts", "pipe:1"]);
                }
                OutputKind::Udp | OutputKind::Srt => {
                    command.args(["-f", "mpegts", destination]);
                }
                OutputKind::Rtmp => {
                    command.args(["-f", "flv", destination]);
                }
                OutputKind::Rtsp => {
                    command.args(["-f", "rtsp", "-rtsp_transport", "tcp", destination]);
                }
                OutputKind::Hls => {
                    command.args([
                        "-sc_threshold",
                        "0",
                        "-f",
                        "hls",
                        "-hls_time",
                        "2",
                        "-hls_list_size",
                        "5",
                    ]);
                    if let Some(playlist) = local_hls_playlist {
                        let directory = playlist.parent().context("HLS playlist directory")?;
                        let segment = directory.join("seg_%05d.ts");
                        command.args([
                            "-hls_delete_threshold",
                            "2",
                            "-hls_flags",
                            "delete_segments+independent_segments+temp_file",
                            "-hls_segment_filename",
                            segment.to_str().context("HLS segment path")?,
                            playlist.to_str().context("HLS playlist path")?,
                        ]);
                    } else {
                        command.args([
                            "-method",
                            "PUT",
                            "-hls_flags",
                            "delete_segments+independent_segments",
                            destination,
                        ]);
                    }
                }
                OutputKind::Null => unreachable!(),
            }
        }
    } else {
        bail!("missing media destination");
    }
    command.stderr(Stdio::piped());
    spawn_managed(command).context("start FFmpeg")
}

pub fn spawn_managed(mut command: Command) -> Result<MediaChild> {
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id();
        // SAFETY: the child calls only async-signal-safe functions before exec.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(std::io::Error::other(
                        "Camora exited before its service started",
                    ));
                }
                Ok(())
            });
        }
    }
    let process = command.spawn()?;
    #[cfg(windows)]
    let _job = windows::contain(&process).context("assign child to the Camora process job")?;
    Ok(MediaChild {
        process,
        #[cfg(windows)]
        _job,
    })
}

pub async fn snapshot(source: &Source) -> Result<Vec<u8>> {
    let mut command = command(source, false)?;
    let output = tokio::time::timeout(
        Duration::from_secs(8),
        command
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-vf",
                "scale=640:360:force_original_aspect_ratio=decrease:force_divisible_by=2",
                "-frames:v",
                "1",
                "-c:v",
                "mjpeg",
                "-threads",
                "1",
                "-f",
                "image2pipe",
                "pipe:1",
            ])
            .output(),
    )
    .await
    .context("preview timed out")??;
    ensure!(
        output.status.success() && !output.stdout.is_empty(),
        "FFmpeg could not read a video frame"
    );
    Ok(output.stdout)
}

pub async fn available() -> bool {
    tokio::time::timeout(Duration::from_secs(3), ffmpeg().arg("-version").output())
        .await
        .is_ok_and(|result| result.is_ok_and(|output| output.status.success()))
}

fn quoted_token(line: &str) -> Option<&str> {
    let (_, tail) = line.split_once('"')?;
    let (value, _) = tail.split_once('"')?;
    Some(value)
}

fn parse_dshow_devices(stderr: &str) -> Vec<Device> {
    let mut entries: Vec<(String, Option<String>)> = Vec::new();
    let mut expecting_alt = false;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with("(video)") {
            expecting_alt = false;
            if let Some(name) = quoted_token(trimmed) {
                entries.push((name.into(), None));
            }
        } else if expecting_alt && trimmed.contains("Alternative name ") {
            expecting_alt = false;
            if let Some(alt) = quoted_token(trimmed) {
                if let Some(last) = entries.last_mut() {
                    last.1 = Some(alt.into());
                }
            }
            continue;
        } else {
            expecting_alt = false;
        }
        if trimmed.ends_with("(video)") && !entries.is_empty() {
            expecting_alt = true;
        }
    }
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for (name, _) in &entries {
        *counts.entry(name.clone()).or_default() += 1;
    }
    entries
        .into_iter()
        .map(|(name, alt)| {
            let input = if counts.get(&name).copied().unwrap_or(0) > 1 {
                alt.unwrap_or_else(|| name.clone())
            } else {
                name.clone()
            };
            Device {
                kind: "camera".into(),
                virtual_camera: false,
                input,
                name,
            }
        })
        .collect()
}

pub async fn discover() -> Vec<Device> {
    if cfg!(target_os = "linux") {
        let mut devices: Vec<_> = fs::read_dir("/sys/class/video4linux")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let input = format!("/dev/{}", entry.file_name().to_str()?);
                if !Path::new(&input).exists() {
                    return None;
                }
                let name =
                    fs::read_to_string(entry.path().join("name")).unwrap_or_else(|_| input.clone());
                Some(Device {
                    kind: "camera".into(),
                    virtual_camera: camora_virtual_camera::validate_device(&input).is_ok(),
                    input,
                    name: name.trim().into(),
                })
            })
            .collect();
        if let Ok(display) = std::env::var("DISPLAY") {
            if display.starts_with(':') {
                devices.push(Device {
                    kind: "screen".into(),
                    name: format!("X11 display {display}"),
                    input: display,
                    virtual_camera: false,
                });
            }
        }
        return devices;
    }
    let args = if cfg!(target_os = "windows") {
        ["-f", "dshow", "-list_devices", "true", "-i", "dummy"]
    } else if cfg!(target_os = "macos") {
        ["-f", "avfoundation", "-list_devices", "true", "-i", ""]
    } else {
        return vec![];
    };
    let Ok(Ok(output)) =
        tokio::time::timeout(Duration::from_secs(5), ffmpeg().args(args).output()).await
    else {
        return vec![];
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    if cfg!(target_os = "windows") {
        let mut devices = parse_dshow_devices(&stderr);
        devices.push(Device {
            kind: "screen".into(),
            virtual_camera: false,
            input: "desktop".into(),
            name: "Desktop".into(),
        });
        return devices;
    }
    let mut devices = Vec::new();
    let mut av_video = false;
    for line in stderr.lines() {
        if cfg!(target_os = "macos") && line.contains("AVFoundation video devices:") {
            av_video = true;
        } else if line.contains("AVFoundation audio devices:") {
            av_video = false;
        } else if av_video {
            if let Some((_, tail)) = line.split_once("] [") {
                if let Some((index, name)) = tail.split_once("] ") {
                    let kind = if name.starts_with("Capture screen") {
                        "screen"
                    } else {
                        "camera"
                    };
                    devices.push(Device {
                        kind: kind.into(),
                        virtual_camera: false,
                        input: index.into(),
                        name: name.into(),
                    });
                }
            }
        }
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dshow_video_input_escapes_colons() {
        assert_eq!(
            dshow_video_input("ASUS FHD webcam"),
            "video=ASUS FHD webcam"
        );
        assert_eq!(
            dshow_video_input("USB Camera: HD 1080p"),
            r"video=USB Camera\: HD 1080p"
        );
        assert_eq!(
            dshow_video_input("video=@device_pnp_usb"),
            "video=@device_pnp_usb"
        );
    }

    #[test]
    fn dshow_discovery_disambiguates_duplicate_names() {
        let sample = concat!(
            "[in#0 @ 0] \"ASUS FHD webcam\" (video)\n",
            "[in#0 @ 0]   Alternative name \"@device_pnp_1\"\n",
            "[in#0 @ 0] \"USB Capture\" (video)\n",
            "[in#0 @ 0]   Alternative name \"@device_pnp_2\"\n",
            "[in#0 @ 0] \"USB Capture\" (video)\n",
            "[in#0 @ 0]   Alternative name \"@device_pnp_3\"\n",
            "[in#0 @ 0] \"Microphone\" (audio)\n",
        );
        let devices = parse_dshow_devices(sample);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].input, "ASUS FHD webcam");
        assert_eq!(devices[1].input, "@device_pnp_2");
        assert_eq!(devices[1].name, "USB Capture");
        assert_eq!(devices[2].input, "@device_pnp_3");
        assert_eq!(devices[2].name, "USB Capture");
    }
}
