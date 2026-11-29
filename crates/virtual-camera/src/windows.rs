use anyhow::{ensure, Context, Result};
use std::{
    ffi::{c_void, OsStr, OsString},
    fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::{oneshot, watch},
    task::{JoinHandle, JoinSet},
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, LocalFree, HMODULE},
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES,
    },
    System::{
        Com::CoTaskMemFree,
        LibraryLoader::{
            GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        },
        Registry::{
            RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW, HKEY_LOCAL_MACHINE,
            KEY_SET_VALUE, KEY_WOW64_64KEY, REG_SZ, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
        },
    },
    UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

const DEVICE_SLOTS: u8 = 4;
const HEADER_MAGIC: u32 = 0x3146_5643;
const DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/CamoraVirtualCamera.dll"));

fn frame_header(width: u32, height: u32, fps: u32) -> [u8; 16] {
    let mut header = [0_u8; 16];
    header[..4].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
    header[4..8].copy_from_slice(&width.to_le_bytes());
    header[8..12].copy_from_slice(&height.to_le_bytes());
    header[12..16].copy_from_slice(&fps.to_le_bytes());
    header
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn result(result: i32, action: &str) -> Result<()> {
    ensure!(result >= 0, "{action} failed (0x{:08X})", result as u32);
    Ok(())
}

fn provider_path() -> Result<PathBuf> {
    let mut path = null_mut();
    // SAFETY: the folder ID is static and the out pointer receives a COM-allocated string.
    result(
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut path) },
        "locate Program Files",
    )?;
    ensure!(
        !path.is_null(),
        "Windows did not return a Program Files directory"
    );
    // SAFETY: SHGetKnownFolderPath returns a NUL-terminated UTF-16 string on success.
    let directory = unsafe {
        let length = (0..)
            .position(|i| *path.add(i) == 0)
            .expect("terminated Windows folder path");
        let path_os = OsString::from_wide(std::slice::from_raw_parts(path, length));
        CoTaskMemFree(path.cast());
        PathBuf::from(path_os)
    };
    Ok(directory
        .join("Camora")
        .join("VirtualCamera")
        .join("CamoraVirtualCamera.dll"))
}

fn key(slot: u8) -> Vec<u16> {
    wide(format!(
        r"SOFTWARE\Classes\CLSID\{{38bbb7f1-2418-4e01-9151-c273631089{slot:02x}}}\InprocServer32"
    ))
}

pub fn slot(device: &str) -> Result<u8> {
    let slot = device
        .strip_prefix("windows-")
        .and_then(|s| s.parse::<u8>().ok())
        .context("select a Windows virtual camera slot (windows-1 through windows-4)")?;
    ensure!(
        (1..=DEVICE_SLOTS).contains(&slot) && device == format!("windows-{slot}"),
        "select a Windows virtual camera slot (windows-1 through windows-4)"
    );
    Ok(slot)
}

fn reg_string_equals(slot: u8, value: Option<&str>, expected: &OsStr) -> bool {
    let expected = wide(expected);
    let name = value.map(wide);
    let mut actual = vec![0_u16; expected.len()];
    let mut size = (actual.len() * 2) as u32;
    // SAFETY: the UTF-16 key, optional value name, and writable result buffer remain valid for the call.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key(slot).as_ptr(),
            name.as_ref().map_or(null(), Vec::as_ptr),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            null_mut(),
            actual.as_mut_ptr().cast(),
            &mut size,
        ) == 0
            && actual == expected
    }
}

fn registered(slot: u8, path: &Path) -> bool {
    reg_string_equals(slot, None, path.as_os_str())
        && reg_string_equals(slot, Some("ThreadingModel"), OsStr::new("Both"))
}

fn provider_current(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.len() == DLL.len() as u64)
        && fs::read(path).is_ok_and(|bytes| bytes == DLL)
}

struct Library(HMODULE);

impl Library {
    fn open(path: impl AsRef<OsStr>, flags: u32) -> Result<Self> {
        // SAFETY: the filename is NUL-terminated and the returned module, if any, is owned.
        let module = unsafe { LoadLibraryExW(wide(path).as_ptr(), null_mut(), flags) };
        if module.is_null() {
            return Err(io::Error::last_os_error()).context("load Windows camera module");
        }
        Ok(Self(module))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this is the one reference obtained by LoadLibraryExW.
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

fn supported() -> bool {
    Library::open("mfsensorgroup.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).is_ok_and(|library| {
        // SAFETY: module is live and the name is NUL-terminated.
        unsafe { GetProcAddress(library.0, c"MFCreateVirtualCamera".as_ptr().cast()).is_some() }
    })
}

pub fn details() -> (bool, &'static str) {
    if !cfg!(target_pointer_width = "64") {
        return (
            false,
            "Install the 64-bit Camora build for Windows virtual cameras.",
        );
    }
    if !supported() {
        return (
            false,
            "Windows virtual cameras require Windows 11 and Media Foundation.",
        );
    }
    if !provider_path()
        .is_ok_and(|path| path.is_file() && (1..=DEVICE_SLOTS).all(|slot| registered(slot, &path)))
    {
        return (false, "Install the Camora virtual camera provider once with camora camera install from an Administrator terminal.");
    }
    if !provider_path().is_ok_and(|path| provider_current(&path)) {
        return (false, "Update the Camora virtual camera provider with camora camera install from an Administrator terminal.");
    }
    (
        true,
        "Windows virtual cameras are available in four slots (windows-1 through windows-4).",
    )
}

pub fn install() -> Result<()> {
    ensure!(
        cfg!(target_pointer_width = "64"),
        "install the 64-bit Camora build for Windows virtual cameras"
    );
    ensure!(
        supported(),
        "Windows virtual cameras require Windows 11 and Media Foundation"
    );
    let path = provider_path()?;
    let directory = path
        .parent()
        .context("virtual camera provider installation directory")?;
    // Verify each directory before using it as a parent for the privileged installation.
    use std::os::windows::fs::MetadataExt;
    for directory in [
        directory.parent().context("Camora installation parent")?,
        directory,
    ] {
        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error)
                    .context("install the virtual camera provider from an Administrator terminal")
            }
        }
        let metadata = fs::symlink_metadata(directory)?;
        ensure!(
            metadata.is_dir() && metadata.file_attributes() & 0x400 == 0,
            "use a regular directory in Program Files for the virtual camera provider"
        );
    }
    let existing = path.try_exists()?;
    if existing {
        ensure!(
            fs::symlink_metadata(&path)?.file_attributes() & 0x400 == 0,
            "the virtual camera provider must not be a reparse point"
        );
    }
    if !existing || fs::read(&path)? != DLL {
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        use std::io::Write;
        file.write_all(DLL)?;
        file.as_file().sync_all()?;
        file.persist(&path).context("write the camera provider in Program Files; close apps using the virtual camera before updating it")?;
    }
    let dll = wide(&path);
    let threading = wide("Both");
    for slot in 1..=DEVICE_SLOTS {
        let mut handle = null_mut();
        // SAFETY: all registry string pointers are owned by this call and its out handle is writable.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                key(slot).as_ptr(),
                0,
                null(),
                0,
                KEY_SET_VALUE | KEY_WOW64_64KEY,
                null(),
                &mut handle,
                null_mut(),
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32))
                .context("register the camera provider from an Administrator terminal");
        }
        // SAFETY: handle is live and each length includes the UTF-16 NUL terminator.
        let status = unsafe {
            let path_status = RegSetValueExW(
                handle,
                null(),
                0,
                REG_SZ,
                dll.as_ptr().cast(),
                (dll.len() * 2) as u32,
            );
            let status = if path_status == 0 {
                RegSetValueExW(
                    handle,
                    wide("ThreadingModel").as_ptr(),
                    0,
                    REG_SZ,
                    threading.as_ptr().cast(),
                    (threading.len() * 2) as u32,
                )
            } else {
                path_status
            };
            RegCloseKey(handle);
            status
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32))
                .context("save Camora camera registration");
        }
    }
    Ok(())
}

fn pipe(name: &str, first: bool, buffer_size: u32) -> io::Result<NamedPipeServer> {
    let mut descriptor = null_mut();
    // Allow the publisher owner to manage the pipe and Windows Camera Frame Server to read it.
    let acl = wide("D:P(A;;GA;;;OW)(A;;GR;;;LS)(A;;GR;;;SY)");
    // SAFETY: the input is NUL-terminated and the output receives a LocalAlloc allocation.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: CreateNamedPipe consumes these SECURITY_ATTRIBUTES synchronously.
    let server = unsafe {
        ServerOptions::new()
            .access_inbound(false)
            .reject_remote_clients(true)
            .first_pipe_instance(first)
            .out_buffer_size(buffer_size)
            .create_with_security_attributes_raw(name, std::ptr::from_mut(&mut attributes).cast())
    };
    // SAFETY: CreateNamedPipe has copied the descriptor and it must be released with LocalFree.
    unsafe {
        LocalFree(descriptor);
    }
    server
}

type Frame = Option<Arc<[u8]>>;

async fn broadcast(
    name: String,
    mut listener: NamedPipeServer,
    frames: watch::Receiver<Frame>,
    header: [u8; 16],
    buffer_size: u32,
) -> io::Result<()> {
    let mut viewers = JoinSet::new();
    loop {
        tokio::select! {
            result = listener.connect() => {
                result?;
                let client = std::mem::replace(&mut listener, pipe(&name, false, buffer_size)?);
                let mut frames = frames.clone();
                viewers.spawn(async move {
                    let mut client = client;
                    if !tokio::time::timeout(Duration::from_secs(1), client.write_all(&header))
                        .await
                        .is_ok_and(|written| written.is_ok())
                    {
                        return;
                    }
                    loop {
                        let frame = frames.borrow_and_update().clone();
                        if let Some(frame) = frame {
                            if !tokio::time::timeout(Duration::from_secs(1), client.write_all(&frame))
                                .await.is_ok_and(|written| written.is_ok()) {
                                break;
                            }
                        }
                        if frames.changed().await.is_err() { break; }
                    }
                });
            }
            _ = viewers.join_next(), if !viewers.is_empty() => {}
        }
    }
}

type Start = unsafe extern "system" fn(i32, *const u16, *mut *mut c_void) -> i32;
type Stop = unsafe extern "system" fn(*mut c_void);

fn registration(
    slot: u8,
    name: &str,
    ready: oneshot::Sender<Result<()>>,
    stop: std::sync::mpsc::Receiver<()>,
) {
    let run = || -> Result<(Library, Stop, *mut c_void)> {
        let path = provider_path()?;
        ensure!(
            registered(slot, &path) && provider_current(&path),
            "install or update the Windows virtual camera provider with camora camera install from an Administrator terminal"
        );
        let library = Library::open(
            &path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )?;
        // SAFETY: both entry points are from the Camora DLL with the matching system ABI.
        let (start, finish): (Start, Stop) = unsafe {
            let start = GetProcAddress(library.0, c"CamoraStartVirtualCamera".as_ptr().cast())
                .context("camera start entry point")?;
            let finish = GetProcAddress(library.0, c"CamoraStopVirtualCamera".as_ptr().cast())
                .context("camera stop entry point")?;
            (
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Start>(start),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Stop>(finish),
            )
        };
        let mut camera = null_mut();
        // SAFETY: this is the owning MTA thread, and the DLL copies the NUL-terminated display name.
        result(
            unsafe { start(i32::from(slot), wide(name).as_ptr(), &mut camera) },
            "register the Windows virtual camera",
        )?;
        Ok((library, finish, camera))
    };
    match run() {
        Ok((_library, finish, camera)) => {
            if ready.send(Ok(())).is_ok() {
                let _ = stop.recv();
            }
            // SAFETY: camera was returned by the same DLL on this same MTA thread.
            unsafe {
                finish(camera);
            }
        }
        Err(error) => {
            let _ = ready.send(Err(error));
        }
    }
}

pub struct Publisher {
    stop: Option<std::sync::mpsc::Sender<()>>,
    stopped: oneshot::Receiver<()>,
    pump: JoinHandle<()>,
    server: JoinHandle<io::Result<()>>,
}

impl Publisher {
    pub async fn start(
        reader: impl AsyncRead + Unpin + Send + 'static,
        device: &str,
        name: String,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self> {
        crate::validate_video(width, height, fps)?;
        let frame_size = (width as usize) * (height as usize) * 3 / 2;
        let buffer_size = frame_size.clamp(65_536, 4 * 1024 * 1024) as u32;
        let header = frame_header(width, height, fps);
        let slot = slot(device)?;
        let pipe_name = format!(r"\\.\pipe\Camora.VirtualCamera.38bbb7f1.{slot}");
        let listener = pipe(&pipe_name, true, buffer_size)
            .context("reserve the Windows virtual camera frame pipe")?;
        let (frames, viewers) = watch::channel::<Frame>(None);
        let pump = tokio::spawn(async move {
            let mut reader = reader;
            let mut buffer = vec![0; frame_size];
            while reader.read_exact(&mut buffer).await.is_ok() {
                frames.send_replace(Some(Arc::from(buffer.as_slice())));
            }
        });
        let server = tokio::spawn(broadcast(pipe_name, listener, viewers, header, buffer_size));
        let (stop, stopping) = std::sync::mpsc::channel();
        let (ready, starting) = oneshot::channel();
        let (closed, stopped) = oneshot::channel();
        let publisher = Self {
            stop: Some(stop),
            stopped,
            pump,
            server,
        };
        std::thread::Builder::new()
            .name("camora-camera-registration".into())
            .spawn(move || {
                registration(slot, &name, ready, stopping);
                let _ = closed.send(());
            })?;
        tokio::time::timeout(Duration::from_secs(8), starting)
            .await
            .context("Windows virtual camera registration timed out")???;
        Ok(publisher)
    }

    pub fn is_alive(&self) -> bool {
        !self.server.is_finished()
    }

    pub async fn stop(mut self) {
        self.stop.take();
        let _ = tokio::time::timeout(Duration::from_secs(3), &mut self.stopped).await;
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.stop.take();
        self.pump.abort();
        self.server.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::windows::named_pipe::ClientOptions;

    #[test]
    fn slot_validation_checks_bounds() {
        assert_eq!(slot("windows-1").unwrap(), 1);
        assert_eq!(slot("windows-4").unwrap(), 4);
        assert!(slot("windows-0").is_err());
        assert!(slot("windows-5").is_err());
        assert!(slot("windows-01").is_err());
        assert!(slot("/dev/video10").is_err());
    }

    #[tokio::test]
    async fn named_pipe_delivers_latest_frame() -> Result<()> {
        let width = 640_u32;
        let height = 360_u32;
        let fps = 24_u32;
        let frame_size = (width as usize) * (height as usize) * 3 / 2;
        let buffer_size = frame_size.clamp(65_536, 4 * 1024 * 1024) as u32;
        let expected_header = frame_header(width, height, fps);

        let name = format!(r"\\.\pipe\Camora.VirtualCamera.Test.{}", std::process::id());
        let listener = pipe(&name, true, buffer_size)?;
        let (frames, receiver) = watch::channel(None);
        let task = tokio::spawn(broadcast(
            name.clone(),
            listener,
            receiver,
            expected_header,
            buffer_size,
        ));
        let mut client = ClientOptions::new().write(false).open(&name)?;
        let mut header = [0_u8; 16];
        tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut header)).await??;
        assert_eq!(header, expected_header);

        frames.send_replace(Some(Arc::from(vec![78; frame_size])));
        let mut frame = vec![0; frame_size];
        tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut frame)).await??;
        assert!(frame.iter().all(|&value| value == 78));
        task.abort();
        Ok(())
    }
}
