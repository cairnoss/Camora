use anyhow::{ensure, Context, Result};
use ring::digest::{self, SHA256};
use std::{
    env, fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"CAMORART";
const ENTRY_SIZE: usize = 8 + digest::SHA256_OUTPUT_LEN;
const ENTRY_COUNT: usize = 3;
const FOOTER_SIZE: usize = MAGIC.len() + ENTRY_SIZE * ENTRY_COUNT;

struct Entry {
    offset: u64,
    size: u64,
    checksum: [u8; digest::SHA256_OUTPUT_LEN],
}

fn entries(binary: &mut fs::File) -> Result<Option<[Entry; ENTRY_COUNT]>> {
    let length = binary.metadata()?.len();
    if length < FOOTER_SIZE as u64 {
        return Ok(None);
    }
    binary.seek(SeekFrom::End(-(FOOTER_SIZE as i64)))?;
    let mut footer = [0; FOOTER_SIZE];
    binary.read_exact(&mut footer)?;
    if &footer[..MAGIC.len()] != MAGIC {
        return Ok(None);
    }
    let mut offset = length - FOOTER_SIZE as u64;
    let mut found = Vec::with_capacity(ENTRY_COUNT);
    for bytes in footer[MAGIC.len()..]
        .as_chunks::<ENTRY_SIZE>()
        .0
        .iter()
        .rev()
    {
        let size = u64::from_le_bytes(bytes[..8].try_into()?);
        ensure!(size > 0 && size < offset, "invalid Camora runtime bundle");
        offset -= size;
        found.push(Entry {
            offset,
            size,
            checksum: bytes[8..].try_into()?,
        });
    }
    found.reverse();
    Ok(Some(
        found
            .try_into()
            .ok()
            .context("invalid Camora runtime table")?,
    ))
}

fn copy_and_hash(input: &mut impl Read, output: &mut impl Write) -> io::Result<digest::Digest> {
    let mut hash = digest::Context::new(&SHA256);
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
    }
    Ok(hash.finish())
}

fn extract(binary: &mut fs::File, entry: &Entry, base: &Path, name: &str) -> Result<PathBuf> {
    let version: String = entry
        .checksum
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let directory = base.join(version);
    fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{name}{}", env::consts::EXE_SUFFIX));
    if let Ok(mut cached) = fs::File::open(&path) {
        ensure!(
            cached.metadata()?.len() == entry.size
                && copy_and_hash(&mut cached, &mut io::sink())?.as_ref() == entry.checksum,
            "the cached {name} runtime is damaged at {}",
            path.display()
        );
        return Ok(path);
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    binary.seek(SeekFrom::Start(entry.offset))?;
    let checksum = copy_and_hash(&mut binary.take(entry.size), &mut temporary)?;
    ensure!(
        checksum.as_ref() == entry.checksum,
        "{name} runtime checksum mismatch"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(&path) {
        Ok(_) => {}
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            let mut cached = fs::File::open(&path)?;
            ensure!(
                copy_and_hash(&mut cached, &mut io::sink())?.as_ref() == entry.checksum,
                "{name} runtime checksum mismatch"
            );
        }
        Err(error) => return Err(error.into()),
    }
    Ok(path)
}

/// Run before starting any worker threads or the async runtime.
pub fn prepare() -> Result<()> {
    let mut binary = fs::File::open(env::current_exe()?)?;
    let Some([ffmpeg, rtsp, _]) = entries(&mut binary)? else {
        return Ok(());
    };
    let config = camora_config::config_path()?;
    let base = config
        .parent()
        .context("configuration has no parent directory")?
        .join("runtime");
    let ffmpeg = extract(&mut binary, &ffmpeg, &base, "ffmpeg")?;
    let rtsp = extract(&mut binary, &rtsp, &base, "mediamtx")?;
    env::set_var("CAMORA_FFMPEG_PATH", ffmpeg);
    env::set_var("CAMORA_MEDIAMTX_PATH", rtsp);
    env::set_var("CAMORA_BUNDLED_RUNTIME", "1");
    Ok(())
}

pub fn notices() -> Result<()> {
    let mut binary = fs::File::open(env::current_exe()?)?;
    let [_, _, entry] = entries(&mut binary)?.context("this build has no embedded runtime")?;
    binary.seek(SeekFrom::Start(entry.offset))?;
    let mut notice = Vec::new();
    let checksum = copy_and_hash(&mut binary.take(entry.size), &mut notice)?;
    ensure!(
        checksum.as_ref() == entry.checksum,
        "embedded notices checksum mismatch"
    );
    io::stdout().write_all(&notice)?;
    Ok(())
}

pub fn package(output: &Path, payload: [&Path; ENTRY_COUNT]) -> Result<()> {
    let mut executable = fs::File::open(env::current_exe()?)?;
    ensure!(
        entries(&mut executable)?.is_none(),
        "package from the original Camora build"
    );
    executable.seek(SeekFrom::Start(0))?;
    let directory = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(directory)?;
    let mut bundle = tempfile::NamedTempFile::new_in(directory)?;
    io::copy(&mut executable, &mut bundle)?;
    let mut footer = MAGIC.to_vec();
    for path in payload {
        let mut input = fs::File::open(path).with_context(|| format!("read {}", path.display()))?;
        let length = input.metadata()?.len();
        ensure!(length > 0, "empty payload at {}", path.display());
        footer.extend_from_slice(&length.to_le_bytes());
        footer.extend_from_slice(copy_and_hash(&mut input, &mut bundle)?.as_ref());
    }
    bundle.write_all(&footer)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        bundle
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    bundle.as_file().sync_all()?;
    bundle
        .persist(output)
        .context("save the packaged Camora executable")?;
    Ok(())
}
