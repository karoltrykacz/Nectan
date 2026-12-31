//! Simple LRU cache
//! Used for caching thumbnails

use anyhow::{Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};
use tempfile::NamedTempFile;
use xxhash_rust::xxh3::xxh3_64;

const GIB: u64 = 1024 * 1024 * 1024;
const DEFAULT_MAX_SIZE: u64 = 2 * GIB;

static MAX_SIZE: AtomicU64 = AtomicU64::new(DEFAULT_MAX_SIZE);
static LOAD_SETTINGS: Once = Once::new();

pub struct Cache;

struct Entry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

impl Cache {
    fn dir() -> Result<PathBuf> {
        let dir = dirs::cache_dir()
            .context("No cache directory available")?
            .join("Nectan");

        fs::create_dir_all(&dir)?;

        Ok(dir)
    }

    fn hash(id: &str) -> u64 {
        xxh3_64(id.as_bytes())
    }

    fn path(id: &str) -> Result<PathBuf> {
        Ok(Self::dir()?.join(format!("{:016x}", Self::hash(id))))
    }

    fn touch(path: &Path) -> Result<()> {
        let file = OpenOptions::new().write(true).open(path)?;
        file.set_modified(SystemTime::now())?;
        Ok(())
    }

    fn settings_path() -> Result<PathBuf> {
        Ok(dirs::data_dir()
            .context("No config directory available")?
            .join("Nectan")
            .join("thumbnail_cache_max_size"))
    }

    fn ensure_loaded() {
        LOAD_SETTINGS.call_once(|| {
            let loaded = Self::settings_path()
                .ok()
                .and_then(|p| fs::read_to_string(p).ok())
                .and_then(|s| s.trim().parse::<u64>().ok());

            if let Some(size) = loaded {
                MAX_SIZE.store(size, Ordering::Relaxed);
            }
        });
    }

    fn save_max_size(size: u64) -> Result<()> {
        let path = Self::settings_path()?;
        let dir = path.parent().context("Invalid settings path")?;

        fs::create_dir_all(dir)?;

        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(size.to_string().as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(&path)?;

        Ok(())
    }

    pub fn set_max_size(size: u64) -> Result<()> {
        Self::ensure_loaded();

        MAX_SIZE.store(size, Ordering::Relaxed);
        Self::save_max_size(size)?;

        std::thread::spawn(|| {
            let _ = Self::run_collector();
        });

        Ok(())
    }

    pub fn max_size() -> u64 {
        Self::ensure_loaded();
        MAX_SIZE.load(Ordering::Relaxed)
    }

    pub fn get(id: &str) -> Result<Option<Vec<u8>>> {
        let path = Self::path(id)?;

        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err.into()),
        };

        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;

        Self::touch(&path)?;

        Ok(Some(bytes))
    }

    pub fn put(id: &str, bytes: &[u8]) -> Result<u64> {
        let dir = Self::dir()?;
        let hash = Self::hash(id);
        let path = dir.join(format!("{hash:016x}"));

        let mut temp = NamedTempFile::new_in(&dir)?;

        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(&path)?;

        Self::touch(&path)?;

        if Self::size()? > Self::max_size() {
            std::thread::spawn(move || {
                let _ = Self::run_collector();
            });
        }

        Ok(hash)
    }

    pub fn size() -> Result<u64> {
        Ok(Self::entries()?.iter().map(|e| e.size).sum())
    }

    pub fn run_collector() -> Result<usize> {
        Self::collect()
    }

    fn collect() -> Result<usize> {
        let mut entries = Self::entries()?;
        let max_size = Self::max_size();

        let mut total: u64 = entries.iter().map(|e| e.size).sum();

        if total <= max_size {
            return Ok(0);
        }

        entries.sort_by_key(|e| e.modified);

        let mut removed = 0;

        for entry in entries {
            if total <= max_size {
                break;
            }

            match fs::remove_file(&entry.path) {
                Ok(()) => {}
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }

            total = total.saturating_sub(entry.size);
            removed += 1;
        }

        Ok(removed)
    }

    fn entries() -> Result<Vec<Entry>> {
        let dir = Self::dir()?;
        let mut entries = Vec::new();

        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();

            let Some(name) =
                path.file_name().and_then(|n| n.to_str())
            else {
                continue;
            };

            if name.len() != 16
                || !name.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }

            let metadata = entry.metadata()?;
            if !metadata.is_file() {
                continue;
            }

            entries.push(Entry {
                path,
                size: metadata.len(),
                modified: metadata
                    .modified()
                    .unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }

        Ok(entries)
    }
}
