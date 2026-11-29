use anyhow::{bail, ensure, Result};

#[cfg(all(windows, target_env = "msvc"))]
pub mod windows;

pub fn default_device() -> &'static str {
    if cfg!(windows) {
        "windows-1"
    } else {
        "/dev/video10"
    }
}

pub fn validate_video(width: u32, height: u32, fps: u32) -> Result<()> {
    ensure!(
        (16..=7680).contains(&width)
            && width.is_multiple_of(2)
            && (16..=4320).contains(&height)
            && height.is_multiple_of(2),
        "virtual camera resolution must have even dimensions between 16x16 and 7680x4320"
    );
    ensure!(
        (1..=120).contains(&fps),
        "virtual camera fps must be between 1 and 120"
    );
    Ok(())
}

pub fn install() -> Result<()> {
    #[cfg(all(windows, target_env = "msvc"))]
    {
        windows::install()
    }
    #[cfg(not(all(windows, target_env = "msvc")))]
    bail!("the virtual camera installer is available in the Windows MSVC build");
}

pub fn details() -> (bool, &'static str) {
    #[cfg(all(windows, target_env = "msvc"))]
    {
        windows::details()
    }
    #[cfg(target_os = "linux")]
    {
        (
            true,
            "Linux v4l2loopback is supported. Provision a writable /dev/videoN device first.",
        )
    }
    #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "linux")))]
    {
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
    #[cfg(all(windows, target_env = "msvc"))]
    {
        windows::slot(device).map(|_| ())
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::FileTypeExt;
        let index = device.strip_prefix("/dev/video").unwrap_or_default();
        ensure!(
            !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()),
            "use /dev/videoN for the virtual device"
        );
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
        Ok(())
    }
    #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "linux")))]
    {
        bail!("virtual camera device {device} is unavailable on this platform")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_validation_accepts_even_nv12_formats() {
        assert!(validate_video(1280, 720, 30).is_ok());
        assert!(validate_video(640, 360, 24).is_ok());
        assert!(validate_video(1920, 1080, 60).is_ok());
        assert!(validate_video(3840, 2160, 120).is_ok());
    }

    #[test]
    fn video_validation_rejects_odd_or_out_of_range_formats() {
        assert!(validate_video(1281, 720, 30).is_err());
        assert!(validate_video(1280, 721, 30).is_err());
        assert!(validate_video(14, 16, 30).is_err());
        assert!(validate_video(7682, 4320, 30).is_err());
        assert!(validate_video(1280, 720, 0).is_err());
        assert!(validate_video(1280, 720, 121).is_err());
    }
}
