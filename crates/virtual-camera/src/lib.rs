use anyhow::{bail, ensure, Result};

pub fn details() -> (bool, &'static str) {
    if cfg!(target_os = "linux") {
        (
            true,
            "Linux v4l2loopback is supported. Provision a writable /dev/videoN device first.",
        )
    } else {
        (
            false,
            "This build has no native virtual camera provider for the current operating system.",
        )
    }
}

pub fn validate_device(device: &str) -> Result<()> {
    if !details().0 {
        bail!("{}", details().1);
    }
    let index = device.strip_prefix("/dev/video").unwrap_or_default();
    ensure!(
        !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()),
        "use /dev/videoN for the virtual device"
    );
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::FileTypeExt;
        let path = std::fs::canonicalize(format!("/sys/class/video4linux/video{index}"))
            .map_err(|_| anyhow::anyhow!("provision a v4l2loopback device at {device}"))?;
        ensure!(
            path.starts_with("/sys/devices/virtual/video4linux"),
            "{device} must be a virtual V4L2 device"
        );
        ensure!(
            std::fs::symlink_metadata(device)?
                .file_type()
                .is_char_device(),
            "{device} must be a character device"
        );
    }
    Ok(())
}
