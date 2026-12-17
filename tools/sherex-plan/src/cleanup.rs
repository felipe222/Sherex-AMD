// SPDX-License-Identifier: GPL-3.0-only
use std::{env, fs, path::Path};

use anyhow::{Result, ensure};
use serde::Serialize;

pub const CACHE_EPOCH: u32 = 2;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanCacheReport {
    pub cache_dir: String,
    pub cleaned: bool,
    pub dry_run: bool,
    pub freed_bytes: u64,
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut sum = 0u64;
    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            sum = sum.saturating_add(dir_size(&entry.path()));
        }
    }
    sum
}

fn is_unsafe_root(path: &Path) -> bool {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if canon.parent().is_none() {
        return true;
    }
    if let Some(home) = env::var_os("HOME").map(std::path::PathBuf::from)
        && let Ok(hc) = home.canonicalize()
        && canon == hc
    {
        return true;
    }
    false
}

fn clean_dir_recursive(dir: &Path, dry_run: bool, freed: &mut u64) -> Result<()> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let name = entry.file_name();
        let low = name.to_string_lossy().to_ascii_lowercase();
        if low == "settings.ini" || low == "saves" || low.contains("save") && p.is_dir() {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            clean_dir_recursive(&p, dry_run, freed)?;
            if !dry_run {
                let _ = fs::remove_dir(&p);
            }
        } else if meta.is_file() {
            *freed = freed.saturating_add(meta.len());
            if !dry_run {
                fs::remove_file(&p)?;
            }
        }
    }
    Ok(())
}

pub fn clean_cache(cache_dir: &Path, dry_run: bool) -> Result<CleanCacheReport> {
    if !cache_dir.exists() {
        return Ok(CleanCacheReport {
            cache_dir: cache_dir.display().to_string(),
            cleaned: false,
            dry_run,
            freed_bytes: 0,
        });
    }
    ensure!(
        !is_unsafe_root(cache_dir),
        "Refusing to clean top-level directory {}",
        cache_dir.display()
    );
    let mut freed = 0u64;
    if dry_run {
        clean_dir_recursive(cache_dir, true, &mut freed)?;
        return Ok(CleanCacheReport {
            cache_dir: cache_dir.display().to_string(),
            cleaned: false,
            dry_run: true,
            freed_bytes: freed,
        });
    }
    clean_dir_recursive(cache_dir, false, &mut freed)?;
    let _ = dir_size;
    Ok(CleanCacheReport {
        cache_dir: cache_dir.display().to_string(),
        cleaned: true,
        dry_run: false,
        freed_bytes: freed,
    })
}
