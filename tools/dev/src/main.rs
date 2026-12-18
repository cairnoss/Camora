use std::{
    collections::BTreeMap,
    env, fs, io,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, SystemTime},
};

static EXIT: AtomicBool = AtomicBool::new(false);
const ENGINE: u8 = 1;
const DESKTOP: u8 = 2;
const BOTH: u8 = ENGINE | DESKTOP;
const CLI: &str = ".build/dev/camora.exe";
const UI: &str = ".build/dev/native/camora-desktop.exe";
type Snapshot = BTreeMap<PathBuf, (SystemTime, u64)>;

fn scan(path: &Path, files: &mut Snapshot) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if !matches!(
                entry.file_name().to_str(),
                Some("target" | "bin" | "obj" | ".vs")
            ) {
                scan(&entry.path(), files)?;
            }
        }
    } else if meta.is_file() {
        files.insert(path.into(), (meta.modified()?, meta.len()));
    }
    Ok(())
}

fn snapshot() -> io::Result<Snapshot> {
    let mut files = Snapshot::new();
    for root in [
        "Cargo.toml",
        "Cargo.lock",
        "crates",
        "apps/Camora",
        "apps/web",
        "assets/branding",
    ] {
        scan(Path::new(root), &mut files)?;
    }
    Ok(files)
}

fn affected(path: &Path) -> u8 {
    if path.starts_with("apps/Camora") {
        DESKTOP
    } else if [
        "Cargo.toml",
        "crates/core",
        "crates/client",
        "crates/config",
    ]
    .iter()
    .any(|dir| path.starts_with(dir))
    {
        BOTH
    } else {
        ENGINE
    }
}

fn changes(old: &Snapshot, new: &Snapshot) -> u8 {
    old.keys()
        .chain(new.keys())
        .filter(|p| old.get(*p) != new.get(*p))
        .fold(0, |mask, p| mask | affected(p))
}

fn build(target: u8) -> io::Result<bool> {
    let status = if target == DESKTOP {
        Command::new("dotnet")
            .args([
                "build",
                "apps/Camora/Camora.csproj",
                "-o",
                "target/winui-dev",
                "-v:q",
            ])
            .status()?
    } else {
        Command::new(env!("CARGO"))
            .args(["build", "--target-dir", "target/dev", "-p", "camora"])
            .status()?
    };
    Ok(status.success())
}

// Stage the native app and its WinUI runtime together so rebuilds never write
// through a binary in use by the running desktop process.
fn stage(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            stage(&entry.path(), &dest)?;
        } else if entry.file_type()?.is_file() {
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}
#[derive(Default)]
struct Session {
    engine: Option<Child>,
    desktop: Option<Child>,
}

impl Session {
    fn stop_engine(&mut self) -> io::Result<()> {
        if let Some(child) = &mut self.engine {
            // Desktop can restart the daemon after the original child exits.
            let _ = Command::new(CLI)
                .args(["daemon", "stop"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if child.try_wait()?.is_none() {
                for _ in 0..50 {
                    if child.try_wait()?.is_some() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                if child.try_wait()?.is_none() {
                    child.kill()?;
                    child.wait()?;
                }
            }
        }
        self.engine = None;
        Ok(())
    }

    fn stop_desktop(&mut self) -> io::Result<()> {
        if let Some(mut child) = self.desktop.take() {
            if child.try_wait()?.is_none() {
                child.kill()?;
                child.wait()?;
            }
        }
        Ok(())
    }

    fn reload(&mut self, dirty: u8, address: &str) -> io::Result<bool> {
        for target in [ENGINE, DESKTOP] {
            if dirty & target != 0 && !build(target)? {
                eprintln!("Build failed. Waiting for an edit.");
                return Ok(false);
            }
        }
        if EXIT.load(Ordering::Relaxed) {
            return Ok(false);
        }
        if dirty & ENGINE != 0 {
            self.stop_engine()?;
            drop(TcpListener::bind(address)?);
            fs::copy("target/dev/debug/camora.exe", CLI)?;
            self.engine = Some(
                Command::new(CLI)
                    .args(["daemon", "run"])
                    .stdin(Stdio::null())
                    .spawn()?,
            );
            let mut ready = false;
            for _ in 0..100 {
                if EXIT.load(Ordering::Relaxed)
                    || self.engine.as_mut().unwrap().try_wait()?.is_some()
                {
                    return Ok(false);
                }
                if Command::new(CLI)
                    .arg("status")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()?
                    .success()
                {
                    ready = true;
                    break;
                }
                thread::sleep(Duration::from_millis(200));
            }
            if !ready {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Engine did not become ready",
                ));
            }
            eprintln!("Engine started at http://{address}");
        }
        if dirty & DESKTOP != 0 {
            self.stop_desktop()?;
            stage(
                Path::new("target/winui-dev"),
                Path::new(".build/dev/native"),
            )?;
            self.desktop = Some(Command::new(UI).spawn()?);
            eprintln!("Desktop started");
        }
        Ok(true)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop_desktop();
        let _ = self.stop_engine();
    }
}

#[cfg(windows)]
fn handle_ctrl_c() -> io::Result<()> {
    extern "system" fn handler(event: u32) -> i32 {
        if event > 1 {
            return 0;
        }
        EXIT.store(true, Ordering::Relaxed);
        1
    }
    #[link(name = "Kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(callback: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    // The static callback only signals the main loop to clean up its children.
    if unsafe { SetConsoleCtrlHandler(handler, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    handle_ctrl_c()?;
    if !cfg!(windows) {
        return Err("Camora Desktop development requires Windows".into());
    }
    env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;
    fs::create_dir_all(".build/dev")?;
    let lock = fs::File::create(".build/dev/session.lock")?;
    lock.try_lock()
        .map_err(|_| "cargo dev is already running")?;
    let port = env::var("CAMORA_DEV_PORT")
        .unwrap_or_else(|_| "18765".into())
        .parse::<u16>()?;
    if port == 0 {
        return Err("Choose a nonzero CAMORA_DEV_PORT".into());
    }
    let address = format!("127.0.0.1:{port}");
    drop(
        TcpListener::bind(&address)
            .map_err(|_| format!("{address} unavailable. Set CAMORA_DEV_PORT."))?,
    );
    env::remove_var("CAMORA_SERVER_URL");
    env::set_var("CAMORA_HOST", "127.0.0.1");
    env::set_var("CAMORA_PORT", port.to_string());
    env::set_var(
        "CAMORA_CONFIG",
        env::current_dir()?.join(".build/dev/camora.toml"),
    );
    for (key, name) in [
        ("CAMORA_FFMPEG_PATH", "ffmpeg.exe"),
        ("CAMORA_MEDIAMTX_PATH", "mediamtx.exe"),
    ] {
        let path = env::current_dir()?.join(".build/release-inputs").join(name);
        if env::var_os(key).is_none() && path.is_file() {
            env::set_var(key, path);
        }
    }
    eprintln!("Watching Camora. Press Ctrl+C or enter q to quit.");
    thread::spawn(|| {
        for line in io::stdin().lines().map_while(Result::ok) {
            if line.trim() == "q" {
                EXIT.store(true, Ordering::Relaxed);
                break;
            }
        }
    });
    let mut session = Session::default();
    let mut old = snapshot()?;
    let mut pending = BOTH;
    let mut retry = 0;
    while !EXIT.load(Ordering::Relaxed) {
        // Exit from the tray ends both children. A hidden desktop stays alive.
        if let (Some(ui), Some(engine)) = (&mut session.desktop, &mut session.engine) {
            if ui.try_wait()?.is_some() && engine.try_wait()?.is_some() {
                break;
            }
        }
        let Ok(new) = snapshot() else {
            thread::sleep(Duration::from_millis(300));
            continue;
        };
        let changed = changes(&old, &new);
        old = new;
        pending |= changed;
        if changed == 0 && pending != 0 {
            let targets = pending | retry;
            retry = if session.reload(targets, &address)? {
                0
            } else {
                targets
            };
            pending = 0;
        }
        thread::sleep(Duration::from_millis(400));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_rebuilds() {
        assert_eq!(affected(Path::new("apps/Camora/MainPage.xaml")), DESKTOP);
        assert_eq!(affected(Path::new("apps/web/index.html")), ENGINE);
        assert_eq!(affected(Path::new("crates/daemon/src/lib.rs")), ENGINE);
        assert_eq!(affected(Path::new("crates/client/src/lib.rs")), BOTH);
    }

    #[test]
    fn additions_deletions_and_combined_changes() {
        let empty = Snapshot::new();
        let ui = Snapshot::from([("apps/Camora/src/new.rs".into(), (SystemTime::now(), 1))]);
        let web = Snapshot::from([("apps/web/a.js".into(), (SystemTime::now(), 1))]);
        assert_eq!(changes(&ui, &ui), 0);
        assert_eq!(changes(&empty, &ui), DESKTOP);
        assert_eq!(changes(&web, &empty), ENGINE);
        assert_eq!(changes(&web, &ui), BOTH);
    }
}
