use anyhow::{Context, Result};
use camora_core::Config;
use directories::ProjectDirs;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

pub const DEFAULT_PORT: u16 = 8765;

pub fn config_path() -> Result<PathBuf> {
    if let Some(path) = env::var_os("CAMORA_CONFIG") {
        return Ok(std::path::absolute(path)?);
    }
    if let Some(path) = env::var_os("CAMORA_DATA_DIR") {
        return Ok(std::path::absolute(path)?.join("camora.toml"));
    }
    #[cfg(windows)]
    if let Some(path) = env::var_os("LOCALAPPDATA") {
        return Ok(PathBuf::from(path).join("Camora").join("camora.toml"));
    }
    #[cfg(target_os = "macos")]
    if let Some(path) = env::var_os("HOME") {
        return Ok(PathBuf::from(path).join("Library/Application Support/Camora/camora.toml"));
    }
    let dirs =
        ProjectDirs::from("", "", "Camora").context("could not locate configuration directory")?;
    Ok(dirs.config_dir().join("camora.toml"))
}

pub fn read(path: &Path) -> Result<Config> {
    let contents = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let config: Config = if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
        serde_json::from_str(&contents).context("parse JSON configuration")?
    } else {
        toml::from_str(&contents).context("parse TOML configuration")?
    };
    config.validate()?;
    Ok(config)
}

pub fn load(path: &Path) -> Result<Config> {
    if path.try_exists()? {
        read(path)
    } else {
        Ok(Config::default())
    }
}

pub fn write(path: &Path, config: &Config) -> Result<()> {
    save(path, config, true)
}

pub fn export(path: &Path, config: &Config) -> Result<()> {
    save(path, config, false)
}

fn save(path: &Path, config: &Config, overwrite: bool) -> Result<()> {
    config.validate()?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
        serde_json::to_writer_pretty(&mut file, config)?;
        writeln!(file)?;
    } else {
        file.write_all(toml::to_string_pretty(config)?.as_bytes())?;
    }
    file.as_file().sync_all()?;
    if overwrite {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    }
    .with_context(|| format!("save {}", path.display()))?;
    Ok(())
}
