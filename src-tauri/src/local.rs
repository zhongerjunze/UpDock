//! 读取本机已安装软件的版本。
//!
//! 优先级：注册表 `DisplayVersion` → exe 版本资源 → 未知。
//! **读不到就返回 None，绝不猜**——界面上显示「未知」比显示一个错版本更安全。

#[cfg(windows)]
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
#[cfg(windows)]
use winreg::RegKey;

#[derive(Debug, Clone, PartialEq)]
pub struct UninstallEntry {
    pub display_name: String,
    pub display_version: Option<String>,
    pub install_location: Option<String>,
    pub display_icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstalledVersion {
    pub version: Option<String>,
    /// `registry` / `exe` / `none`
    pub source: &'static str,
}

/// 按名称模糊查卸载表（大小写不敏感），最多返回若干条。
#[cfg(windows)]
pub fn find_uninstall_entries(keyword: &str) -> Vec<UninstallEntry> {
    let kw = keyword.trim().to_lowercase();
    if kw.is_empty() {
        return Vec::new();
    }

    // 64 位程序、32 位程序（WOW6432Node）、当前用户安装，三处都要看
    let roots = [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];

    let mut out: Vec<UninstallEntry> = Vec::new();

    for (root, path) in roots {
        let Ok(key) = RegKey::predef(root).open_subkey_with_flags(path, KEY_READ) else {
            continue;
        };

        for sub_name in key.enum_keys().flatten() {
            let Ok(sub) = key.open_subkey(&sub_name) else {
                continue;
            };

            let display_name: String = sub.get_value("DisplayName").unwrap_or_default();
            if display_name.is_empty() || !display_name.to_lowercase().contains(&kw) {
                continue;
            }

            out.push(UninstallEntry {
                display_name,
                display_version: non_empty(sub.get_value("DisplayVersion").ok()),
                install_location: non_empty(sub.get_value("InstallLocation").ok()),
                display_icon: non_empty(sub.get_value("DisplayIcon").ok()),
            });
        }
    }

    // 有版本号的排前面
    out.sort_by_key(|e| e.display_version.is_none());
    out.truncate(20);
    out
}

#[cfg(not(windows))]
pub fn find_uninstall_entries(_keyword: &str) -> Vec<UninstallEntry> {
    Vec::new()
}

fn non_empty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// 按优先级推断已装版本。
pub fn detect_installed_version(display_name: Option<&str>, exe_path: Option<&str>) -> InstalledVersion {
    // 1. 注册表 DisplayVersion —— 最接近「发布时的版本号」
    if let Some(name) = display_name {
        if let Some(entry) = find_uninstall_entries(name)
            .into_iter()
            .find(|e| e.display_version.is_some())
        {
            return InstalledVersion {
                version: entry.display_version,
                source: "registry",
            };
        }
    }

    // 2. exe 版本资源：路径存在时再读（未实现前不猜）
    if let Some(path) = exe_path {
        if let Some(v) = read_exe_version(path) {
            return InstalledVersion {
                version: Some(v),
                source: "exe",
            };
        }
    }

    InstalledVersion {
        version: None,
        source: "none",
    }
}

/// 读 exe 的 `VERSIONINFO` 资源。
///
/// 暂未实现：需要走 `GetFileVersionInfoW` + `VerQueryValueW` 一整套 unsafe，
/// 而注册表已经覆盖绝大多数安装型软件。等遇到「绿色版/便携版」需求时再补。
fn read_exe_version(_path: &str) -> Option<String> {
    None
}

/// 系统真实的下载文件夹，再拼一层 `UpDock` 子目录。
///
/// 不走 `%USERPROFILE%\Downloads`：很多人的下载文件夹被重定向到了别的盘（比如 D 盘），
/// 真实位置记在 `User Shell Folders` 的 `{374DE290-123F-4565-9164-39C4925E467B}`。
#[cfg(windows)]
pub fn default_download_dir() -> std::path::PathBuf {
    if let Some(dir) = registry_downloads_dir() {
        return dir.join("UpDock");
    }

    let home = std::env::var("USERPROFILE").unwrap_or_default();
    std::path::PathBuf::from(home).join("Downloads").join("UpDock")
}

#[cfg(not(windows))]
pub fn default_download_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("UpDock")
}

#[cfg(windows)]
fn registry_downloads_dir() -> Option<std::path::PathBuf> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
        .ok()?;

    let raw = key
        .get_raw_value("{374DE290-123F-4565-9164-39C4925E467B}")
        .ok()?;

    // REG_SZ / REG_EXPAND_SZ 都是 UTF-16LE，末尾带 NUL
    let mut u16s: Vec<u16> = raw
        .bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    while u16s.last() == Some(&0) {
        u16s.pop();
    }

    let text = String::from_utf16(&u16s).ok()?;
    let expanded = expand_env(&text);
    let trimmed = expanded.trim();

    if trimmed.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(trimmed))
    }
}

/// 展开 `%VAR%` 形式的环境变量
#[cfg(windows)]
fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '%' {
            let mut name = String::new();
            let mut closed = false;

            while let Some(&n) = chars.peek() {
                if n == '%' {
                    chars.next();
                    closed = true;
                    break;
                }
                name.push(n);
                chars.next();
            }

            if closed && !name.is_empty() {
                if let Ok(v) = std::env::var(&name) {
                    out.push_str(&v);
                    continue;
                }
            }

            out.push('%');
            out.push_str(&name);
            if closed {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 空关键字返回空列表() {
        assert!(find_uninstall_entries("").is_empty());
        assert!(find_uninstall_entries("   ").is_empty());
    }

    #[test]
    fn 不存在的软件返回空列表() {
        let entries = find_uninstall_entries("__updock_definitely_not_installed__");
        assert!(entries.is_empty());
    }

    #[test]
    fn 什么都不给时版本未知() {
        let v = detect_installed_version(None, None);
        assert_eq!(v.version, None);
        assert_eq!(v.source, "none");
    }

    /// 手动验证：`cargo test -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn 读取系统下载目录() {
        let d = default_download_dir();
        println!("默认下载目录: {}", d.display());
        assert!(d.ends_with("UpDock"));
    }

    /// 手动验证：`cargo test -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn 读取本机git版本作为冒烟测试() {
        let entries = find_uninstall_entries("git");
        println!("找到 {} 条含 Git 的卸载项", entries.len());
        for e in &entries {
            println!("  {} | {:?}", e.display_name, e.display_version);
        }
        assert!(!entries.is_empty(), "本机应装有 Git");
    }
}
