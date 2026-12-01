//! 清单 `myriad-plugin.toml` 加载与校验、目录确定性 SHA-256 校验、安全解包拷贝与 `plugins.lock` 读写。

use crate::{PluginError, Result};
use sa_protocol::plugin::{PluginManifest, PluginsLock};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static LOCK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 插件清单文件名（02 第 6 节）。
pub const MANIFEST_FILENAME: &str = "myriad-plugin.toml";
/// 插件锁文件名（02 第 7.2 节）。
pub const LOCK_FILENAME: &str = "plugins.lock";

/// 从插件根目录读取并校验 `myriad-plugin.toml`。
pub fn load_manifest(plugin_dir: &Path) -> Result<PluginManifest> {
    let path = plugin_dir.join(MANIFEST_FILENAME);
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| PluginError::InvalidManifest(format!("无法读取 {}：{e}", path.display())))?;
    let manifest: PluginManifest = toml::from_str(&raw).map_err(|e| {
        PluginError::InvalidManifest(format!("{} TOML 格式错误：{e}", path.display()))
    })?;
    if let Err(errs) = manifest.validate() {
        return Err(PluginError::InvalidManifest(errs.join("；")));
    }
    Ok(manifest)
}

/// 读取 `<plugins_dir>/plugins.lock`；文件不存在时返回空锁表。
pub fn load_lock(plugins_dir: &Path) -> Result<PluginsLock> {
    let path = plugins_dir.join(LOCK_FILENAME);
    if !path.exists() {
        return Ok(PluginsLock::default());
    }
    let raw = std::fs::read_to_string(&path)?;
    toml::from_str(&raw)
        .map_err(|e| PluginError::InvalidManifest(format!("plugins.lock 解析失败：{e}")))
}

/// 原子写入 `<plugins_dir>/plugins.lock`（先写临时文件再替换，避免中途崩溃留半截文件）。
pub fn save_lock(plugins_dir: &Path, lock: &PluginsLock) -> Result<()> {
    std::fs::create_dir_all(plugins_dir)?;
    let content = toml::to_string_pretty(lock)
        .map_err(|e| PluginError::InvalidManifest(format!("plugins.lock 序列化失败：{e}")))?;
    let target = plugins_dir.join(LOCK_FILENAME);
    let seq = LOCK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = plugins_dir.join(format!(".{LOCK_FILENAME}.tmp.{}.{seq}", std::process::id()));
    std::fs::write(&tmp, content)?;
    if std::fs::rename(&tmp, &target).is_err() {
        // Windows 上 rename 覆盖已有目标可能失败，退回删旧再重命名。
        let _ = std::fs::remove_file(&target);
        if let Err(err2) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(PluginError::Io(err2));
        }
    }
    Ok(())
}

/// 计算插件目录的确定性 SHA-256（按相对 POSIX 路径排序，哈希每个文件的路径与字节内容；拒绝符号链接防越界）。
pub fn hash_directory(dir: &Path) -> Result<String> {
    let mut files = Vec::new();
    collect_regular_files(dir, dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    for (rel_posix, abs_path) in files {
        hasher.update(rel_posix.as_bytes());
        hasher.update([0u8]);
        let bytes = std::fs::read(&abs_path)?;
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// 将源插件目录安全复制到目标目录（拒绝符号链接与路径穿越，并保留 Unix 可执行权限位）。
pub fn copy_plugin_dir(src: &Path, dst: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_regular_files(src, src, &mut files)?;
    if dst.exists() {
        std::fs::remove_dir_all(dst)?;
    }
    std::fs::create_dir_all(dst)?;
    for (rel_posix, abs_src) in files {
        let target = dst.join(&rel_posix);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&abs_src, &target)?;
        #[cfg(unix)]
        {
            let perms = std::fs::metadata(&abs_src)?.permissions();
            std::fs::set_permissions(&target, perms)?;
        }
    }
    Ok(())
}

fn collect_regular_files(
    root: &Path,
    current: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<()> {
    for entry in std::fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            return Err(PluginError::InvalidManifest(format!(
                "插件目录不允许包含符号链接：{}",
                path.display()
            )));
        }
        if ft.is_dir() {
            collect_regular_files(root, &path, out)?;
        } else if ft.is_file() {
            let rel = path.strip_prefix(root).map_err(|_| {
                PluginError::InvalidManifest(format!("非法相对路径：{}", path.display()))
            })?;
            let rel_posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel_posix, path));
        }
    }
    Ok(())
}
