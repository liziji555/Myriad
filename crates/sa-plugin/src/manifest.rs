//! 清单 `myriad-plugin.toml` 加载与校验、目录确定性 SHA-256 校验、安全解包拷贝与 `plugins.lock` 读写。

use crate::{PluginError, Result};
use sa_protocol::plugin::{PluginManifest, PluginsLock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static LOCK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 插件清单文件名（02 第 6 节）。
pub const MANIFEST_FILENAME: &str = "myriad-plugin.toml";
/// 插件锁文件名（02 第 7.2 节）。
pub const LOCK_FILENAME: &str = "plugins.lock";
/// 单插件已安装各版本元数据文件名（放在 `<plugins_dir>/<name>/` 下，不进入具体版本目录哈希）。
pub const INSTALLED_VERSIONS_FILENAME: &str = ".installed.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledVersionRecord {
    pub source: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledVersions {
    #[serde(default)]
    pub versions: BTreeMap<String, InstalledVersionRecord>,
}

pub fn load_installed_versions(plugin_root: &Path) -> Result<InstalledVersions> {
    let path = plugin_root.join(INSTALLED_VERSIONS_FILENAME);
    if !path.exists() {
        return Ok(InstalledVersions::default());
    }
    let raw = std::fs::read_to_string(&path)?;
    toml::from_str(&raw)
        .map_err(|e| PluginError::InvalidManifest(format!("{} 解析失败：{e}", path.display())))
}

pub fn save_installed_versions(plugin_root: &Path, versions: &InstalledVersions) -> Result<()> {
    std::fs::create_dir_all(plugin_root)?;
    let content = toml::to_string_pretty(versions)
        .map_err(|e| PluginError::InvalidManifest(format!("版本记录序列化失败：{e}")))?;
    let target = plugin_root.join(INSTALLED_VERSIONS_FILENAME);
    let seq = LOCK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = plugin_root.join(format!(
        ".{INSTALLED_VERSIONS_FILENAME}.tmp.{}.{seq}",
        std::process::id()
    ));
    std::fs::write(&tmp, content)?;
    if std::fs::rename(&tmp, &target).is_err() {
        let _ = std::fs::remove_file(&target);
        if let Err(err2) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(PluginError::Io(err2));
        }
    }
    Ok(())
}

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

/// 将路径解析为绝对路径（优先 `canonicalize`，不存在的尾部组件基于最近已有祖先拼接）。
pub fn resolve_absolute_path(path: &Path) -> Result<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Ok(canon);
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut existing = abs.as_path();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent;
    }
    let mut base = std::fs::canonicalize(existing).unwrap_or_else(|_| normalize_lexical(existing));
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    Ok(normalize_lexical(&base))
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 将源插件目录安全复制到目标目录：
/// - 拒绝符号链接（源目录内部文件及目标目录本身均不得为符号链接，防删改插件仓外目录）；
/// - 拒绝源目录与目标目录相同或互相包含（防止原地重装误删源码包）；
/// - 先拷贝至同级临时暂存目录，再原子替换目标目录，失败时不破坏原有版本目录。
pub fn copy_plugin_dir(src: &Path, dst: &Path) -> Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(dst) {
        if meta.file_type().is_symlink() {
            return Err(PluginError::InvalidManifest(format!(
                "安装目标路径不允许是符号链接：{}",
                dst.display()
            )));
        }
    }

    let src_abs = resolve_absolute_path(src)?;
    // 仅规范化目标父目录并保留最终路径分量，避免跟随末尾符号链接。
    let dst_file_name = dst.file_name().ok_or_else(|| {
        PluginError::InvalidManifest(format!("非法安装目标目录：{}", dst.display()))
    })?;
    let dst_parent_raw = dst.parent().ok_or_else(|| {
        PluginError::InvalidManifest(format!("非法安装目标目录：{}", dst.display()))
    })?;
    let dst_parent_abs = resolve_absolute_path(dst_parent_raw)?;
    let dst_abs = dst_parent_abs.join(dst_file_name);

    if src_abs == dst_abs || dst_abs.starts_with(&src_abs) || src_abs.starts_with(&dst_abs) {
        return Err(PluginError::InvalidManifest(format!(
            "安装源目录「{}」与目标目录「{}」不能相同或互相包含",
            src_abs.display(),
            dst_abs.display()
        )));
    }
    if let Ok(dst_canon) = std::fs::canonicalize(dst) {
        if src_abs == dst_canon
            || dst_canon.starts_with(&src_abs)
            || src_abs.starts_with(&dst_canon)
        {
            return Err(PluginError::InvalidManifest(format!(
                "安装源目录「{}」与目标目录「{}」不能相同或互相包含",
                src_abs.display(),
                dst_canon.display()
            )));
        }
    }

    let mut files = Vec::new();
    collect_regular_files(&src_abs, &src_abs, &mut files)?;

    let parent = &dst_parent_abs;
    std::fs::create_dir_all(parent)?;

    let seq = LOCK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let staging = parent.join(format!(".staging.{pid}.{seq}"));
    let backup = parent.join(format!(".backup.{pid}.{seq}"));

    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    std::fs::create_dir_all(&staging)?;

    let copy_res: Result<()> = (|| {
        for (rel_posix, abs_src) in files {
            let target = staging.join(&rel_posix);
            if let Some(p) = target.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::copy(&abs_src, &target)?;
            #[cfg(unix)]
            {
                let perms = std::fs::metadata(&abs_src)?.permissions();
                std::fs::set_permissions(&target, perms)?;
            }
        }
        Ok(())
    })();

    if let Err(err) = copy_res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }

    let had_existing = dst_abs.exists();
    if had_existing {
        if backup.exists() {
            let _ = std::fs::remove_dir_all(&backup);
        }
        if let Err(err) = std::fs::rename(&dst_abs, &backup) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(PluginError::Io(err));
        }
    }

    if let Err(err) = std::fs::rename(&staging, &dst_abs) {
        let _ = std::fs::remove_dir_all(&staging);
        if had_existing && backup.exists() {
            let _ = std::fs::rename(&backup, &dst_abs);
        }
        return Err(PluginError::Io(err));
    }

    if had_existing && backup.exists() {
        let _ = std::fs::remove_dir_all(&backup);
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
