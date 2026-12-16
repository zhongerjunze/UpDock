use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// 更新动作。默认「下载并打开」：最安全，兼容所有安装包。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateMode {
    /// 仅下载，不打开
    DownloadOnly,
    /// 下载后唤起安装器（默认）
    #[default]
    DownloadOpen,
    /// 下载后用静默参数安装
    Silent,
    /// 下载 → 校验 → 静默安装 → 重开
    Auto,
}

/// 资产筛选方式
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PatternMode {
    #[default]
    Exact,
    Regex,
}

/// 目标架构
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Arch {
    #[default]
    Any,
    X64,
    Arm64,
}

/// 一个被跟踪的软件
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TrackedApp {
    pub id: String,
    /// owner/repo
    pub repo: String,
    pub display_name: String,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub launch_path: Option<String>,
    /// 资产筛选：精确文件名或正则
    #[serde(default)]
    pub asset_pattern: Option<String>,
    #[serde(default)]
    pub pattern_mode: PatternMode,
    #[serde(default)]
    pub arch: Arch,
    #[serde(default)]
    pub extension: Option<String>,
    #[serde(default)]
    pub update_mode: UpdateMode,
    /// 静默安装参数，如 /S 或 /quiet /norestart
    #[serde(default)]
    pub silent_args: Option<String>,
    #[serde(default)]
    pub skip_version: Option<String>,
    #[serde(default)]
    pub ignored_until: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    /// 上次检查到的版本号，用于启动时先显示缓存
    #[serde(default)]
    pub last_tag: Option<String>,
    /// 上次下载的资产名（推荐资产时优先考虑它）
    #[serde(default)]
    pub last_asset: Option<String>,
}

impl TrackedApp {
    /// 新建一条最简记录，其余字段用默认值
    pub fn new(id: impl Into<String>, repo: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            repo: repo.into(),
            display_name: display_name.into(),
            installed_version: None,
            launch_path: None,
            asset_pattern: None,
            pattern_mode: PatternMode::default(),
            arch: Arch::default(),
            extension: None,
            update_mode: UpdateMode::default(),
            silent_args: None,
            skip_version: None,
            ignored_until: None,
            last_checked_at: None,
            last_tag: None,
            last_asset: None,
        }
    }
}

/// 用户自己维护的镜像节点
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MirrorNode {
    pub name: String,
    pub prefix: String,
}

fn default_mirror() -> String {
    "https://gh-proxy.com".to_string()
}

fn default_true() -> bool {
    true
}

/// 便携数据目录：exe 同目录的 `data`。目录不存在就尝试创建；建不了返回 None。
fn portable_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("data");

    if dir.is_dir() {
        return Some(dir);
    }

    if fs::create_dir_all(&dir).is_ok() {
        Some(dir)
    } else {
        None
    }
}

/// 旧位置：`%APPDATA%\UpDock`
fn legacy_data_dir() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|p| PathBuf::from(p).join("UpDock"))
}

/// 数据目录指针文件的位置。放在固定的 `%APPDATA%\UpDock\location.txt`，
/// 不随数据本身移动，否则改目录后就读不到了。
fn location_file() -> Option<PathBuf> {
    legacy_data_dir().map(|p| p.join("location.txt"))
}

/// 全局设置
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppSettings {
    /// GitHub PAT，可选，只用于提高 API 限额
    #[serde(default)]
    pub token: String,
    /// 安装包保存目录，空表示用系统下载目录
    #[serde(default)]
    pub download_dir: String,
    /// 镜像前缀，空字符串表示直连
    #[serde(default = "default_mirror")]
    pub mirror_prefix: String,
    #[serde(default = "default_true")]
    pub auto_check_on_start: bool,
    /// 定时检查间隔（分钟），0 表示关闭
    #[serde(default)]
    pub check_interval_minutes: u32,
    /// 用户添加的镜像节点（不内置任何第三方地址）
    #[serde(default)]
    pub mirrors: Vec<MirrorNode>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            token: String::new(),
            download_dir: String::new(),
            mirror_prefix: default_mirror(),
            auto_check_on_start: true,
            check_interval_minutes: 0,
            mirrors: Vec::new(),
        }
    }
}

/// 落盘的全部数据
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct StoreData {
    #[serde(default)]
    pub apps: Vec<TrackedApp>,
    #[serde(default)]
    pub settings: AppSettings,
}

/// 配置文件读写：`%APPDATA%\UpDock\apps.json`
pub struct Store {
    file: PathBuf,
}

impl Store {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: data_dir.join("apps.json"),
        }
    }

    /// 数据位置优先级：
    /// 1. 用户在设置里指定的目录（记在 `%APPDATA%\UpDock\location.txt`）
    /// 2. exe 同目录的 `data` 文件夹（便携模式，默认）
    /// 3. `%APPDATA%\UpDock`（exe 目录不可写时的回退）
    ///
    /// 首次启用便携模式时会尝试把旧位置的数据搬过来，避免升级后列表变空。
    pub fn default_location() -> Self {
        if let Some(dir) = Self::configured_data_dir() {
            return Self::new(&dir);
        }

        if let Some(portable) = portable_data_dir() {
            let target = portable.join("apps.json");
            if !target.exists() {
                if let Some(old) = legacy_data_dir() {
                    let old_file = old.join("apps.json");
                    if old_file.exists() {
                        let _ = fs::copy(&old_file, &target);
                    }
                }
            }
            return Self::new(&portable);
        }

        if let Some(old) = legacy_data_dir() {
            return Self::new(&old);
        }

        Self::new(&std::env::temp_dir().join("UpDock"))
    }

    /// 用户自定义的数据目录（未配置或目录已失效时返回 None）
    pub fn configured_data_dir() -> Option<PathBuf> {
        let file = location_file()?;
        let text = fs::read_to_string(file).ok()?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let p = PathBuf::from(trimmed);
        if p.is_dir() {
            Some(p)
        } else {
            None
        }
    }

    /// 记录/清除自定义数据目录
    pub fn set_configured_data_dir(dir: Option<&Path>) -> Result<(), String> {
        let Some(file) = location_file() else {
            return Err("找不到配置目录".to_string());
        };

        match dir {
            Some(d) => {
                if let Some(parent) = file.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
                }
                fs::write(&file, d.display().to_string())
                    .map_err(|e| format!("保存数据目录设置失败：{e}"))
            }
            None => {
                let _ = fs::remove_file(&file);
                Ok(())
            }
        }
    }

    /// 默认（便携）数据目录：exe 同目录的 `data`
    pub fn default_portable_dir() -> Option<PathBuf> {
        portable_data_dir()
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// 读取。文件不存在、无读权限、JSON 损坏，一律回退到默认数据，绝不 panic。
    pub fn load(&self) -> StoreData {
        match fs::read_to_string(&self.file) {
            Ok(text) => match serde_json::from_str::<StoreData>(&text) {
                Ok(data) => data,
                Err(err) => {
                    log::warn!("apps.json 解析失败，按空数据启动: {err}");
                    StoreData::default()
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => StoreData::default(),
            Err(err) => {
                log::warn!("apps.json 读取失败: {err}");
                StoreData::default()
            }
        }
    }

    /// 原子写入：先写临时文件，再 rename 覆盖。
    /// 断电或崩溃时最多丢掉这次修改，不会留下半个 JSON。
    pub fn save(&self, data: &StoreData) -> io::Result<()> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }

        let json = serde_json::to_string_pretty(data)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, json.as_bytes())?;

        // Windows 上 rename 会替换已存在的目标（内部用 MOVEFILE_REPLACE_EXISTING）
        fs::rename(&tmp, &self.file)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "updock-test-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn 保存后能原样读回() {
        let dir = temp_dir("roundtrip");
        let store = Store::new(&dir);

        let mut data = StoreData::default();
        data.apps
            .push(TrackedApp::new("a1", "livrasand/Updainium", "Updainium"));
        data.settings.token = "ghp_xxx".into();
        data.settings.check_interval_minutes = 30;

        store.save(&data).unwrap();
        let back = store.load();

        assert_eq!(back, data);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 文件不存在时返回默认值() {
        let dir = temp_dir("missing");
        let store = Store::new(&dir);
        let data = store.load();

        assert!(data.apps.is_empty());
        assert_eq!(data.settings.mirror_prefix, "https://gh-proxy.com");
        assert!(data.settings.auto_check_on_start);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 损坏的json不崩_回退到空数据() {
        let dir = temp_dir("corrupt");
        let store = Store::new(&dir);
        fs::write(store.file(), b"{ this is not json ").unwrap();

        let data = store.load();
        assert!(data.apps.is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 缺字段时用默认值补齐() {
        let dir = temp_dir("partial");
        let store = Store::new(&dir);
        fs::write(
            store.file(),
            br#"{"apps":[{"id":"x","repo":"a/b","display_name":"A"}]}"#,
        )
        .unwrap();

        let data = store.load();
        assert_eq!(data.apps.len(), 1);
        assert_eq!(data.apps[0].update_mode, UpdateMode::DownloadOpen);
        assert_eq!(data.apps[0].arch, Arch::Any);
        assert_eq!(data.settings.mirror_prefix, "https://gh-proxy.com");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 目录不存在时保存会自动创建() {
        let dir = temp_dir("mkdir");
        let nested = dir.join("deep").join("UpDock");
        let store = Store::new(&nested);

        store.save(&StoreData::default()).unwrap();
        assert!(store.file().exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 原子写不留下临时文件() {
        let dir = temp_dir("atomic");
        let store = Store::new(&dir);
        store.save(&StoreData::default()).unwrap();

        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".tmp"))
            .collect();

        assert!(leftovers.is_empty(), "残留临时文件: {leftovers:?}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn 空文件视为损坏但可恢复() {
        let dir = temp_dir("empty");
        let store = Store::new(&dir);
        fs::write(store.file(), b"").unwrap();

        assert!(store.load().apps.is_empty());
        // 能重新写回
        store.save(&StoreData::default()).unwrap();
        assert_eq!(store.load(), StoreData::default());
        fs::remove_dir_all(&dir).ok();
    }
}
