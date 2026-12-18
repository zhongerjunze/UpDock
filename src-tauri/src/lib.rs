pub mod download;
mod github;
pub mod local;
mod secret;
mod store;
mod version;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use store::Arch;
use tauri::Emitter;

#[derive(Serialize)]
pub struct AppInfo {
    /// 应用版本，来自 Cargo.toml
    pub version: String,
    /// 编译用到的 rustc 版本，由 build.rs 写入
    pub rustc: String,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        rustc: option_env!("RUSTC_VERSION").unwrap_or("unknown").to_string(),
    }
}

#[derive(Serialize)]
pub struct StoreSummary {
    /// 已跟踪的软件数量
    pub app_count: usize,
    /// 数据文件完整路径
    pub store_path: String,
    /// 数据文件是否已存在
    pub store_exists: bool,
    /// 当前镜像前缀
    pub mirror_prefix: String,
    /// 启动时是否自动检查
    pub auto_check: bool,
}

#[tauri::command]
fn store_summary() -> StoreSummary {
    let s = store::Store::default_location();
    let data = s.load();
    StoreSummary {
        app_count: data.apps.len(),
        store_path: s.file().display().to_string(),
        store_exists: s.file().exists(),
        mirror_prefix: data.settings.mirror_prefix,
        auto_check: data.settings.auto_check_on_start,
    }
}

#[derive(Serialize)]
pub struct CheckResult {
    pub release: github::ReleaseInfo,
    /// 按默认规则挑出的最佳资产
    pub picked: Option<github::Asset>,
    /// 套上镜像前缀后的下载地址
    pub picked_url: Option<String>,
    /// 从 SHA256SUMS 里解析出的期望哈希（没有该文件时为 None）
    pub expected_sha256: Option<String>,
}

/// 把 Release 变成界面直接可用的结果：挑资产、套镜像、查哈希
async fn build_check_result(
    release: github::ReleaseInfo,
    mirror: &str,
    remembered: Option<&str>,
) -> CheckResult {
    // 优先用上次下载过的那个资产；找不到再走默认挑拣
    let mut picked: Option<github::Asset> = None;
    if let Some(name) = remembered {
        picked = release.assets.iter().find(|a| a.name == name).cloned();
    }
    if picked.is_none() {
        let criteria = github::PickCriteria {
            arch: Arch::X64,
            ..Default::default()
        };
        picked = github::pick_asset(&release.assets, &criteria).cloned();
    }
    let picked_url = picked
        .as_ref()
        .map(|a| github::apply_mirror(&a.download_url, mirror));

    let expected_sha256 = match &picked {
        Some(asset) => {
            let sums = release
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().starts_with("sha256sums"));

            match sums {
                Some(s) => match download::fetch_text(&s.download_url).await {
                    Ok(text) => download::find_hash_in_sums(&text, &asset.name),
                    Err(err) => {
                        log::warn!("拉取 SHA256SUMS 失败: {err}");
                        None
                    }
                },
                None => None,
            }
        }
        None => None,
    };

    CheckResult {
        release,
        picked,
        picked_url,
        expected_sha256,
    }
}

/// 检查一个仓库的最新 Release。Token 由后端从配置读取（已解密）。
#[tauri::command]
async fn check_repo(repo: String, mirror: Option<String>) -> Result<CheckResult, String> {
    let token = stored_token();
    let mirror_str = mirror.as_deref().unwrap_or("");
    let remembered = remembered_asset(&repo);
    let release = github::fetch_latest_release(&repo, token.as_deref(), mirror_str).await?;
    Ok(build_check_result(release, mirror_str, remembered.as_deref()).await)
}

/// 记住这个软件上次下载的资产名，下次检查时优先推荐它
#[tauri::command]
fn remember_asset(app_id: String, asset: String) -> Result<(), String> {
    let s = store::Store::default_location();
    let mut data = s.load();

    let Some(app) = data.apps.iter_mut().find(|a| a.id == app_id) else {
        return Ok(());
    };

    let name = asset.trim();
    if name.is_empty() || app.last_asset.as_deref() == Some(name) {
        return Ok(());
    }

    app.last_asset = Some(name.to_string());
    s.save(&data).map_err(|e| format!("保存失败：{e}"))
}

/// 修改单个应用的选项：skip_version / ignored_until / update_mode（仅下载 / 下载并打开）
#[tauri::command]
fn set_app_option(app_id: String, key: String, value: Option<String>) -> Result<(), String> {
    let s = store::Store::default_location();
    let mut data = s.load();

    let Some(app) = data.apps.iter_mut().find(|a| a.id == app_id) else {
        return Err("找不到这个应用".to_string());
    };

    let v = value.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());

    match key.as_str() {
        "skip_version" => app.skip_version = v,
        "ignored_until" => app.ignored_until = v,
        "update_mode" => {
            app.update_mode = match v.as_deref() {
                Some("download-only") => store::UpdateMode::DownloadOnly,
                _ => store::UpdateMode::DownloadOpen,
            };
        }
        _ => return Err(format!("未知选项：{key}")),
    }

    s.save(&data).map_err(|e| format!("保存失败：{e}"))
}

/// 一条已完成下载的记录（持久化到 downloads.json）
#[derive(Serialize, Deserialize, Clone)]
pub struct DownloadRecord {
    pub key: String,
    pub name: String,
    pub path: String,
    pub hash_ok: Option<bool>,
    #[serde(default)]
    pub time: u64,
}

fn downloads_file() -> Option<std::path::PathBuf> {
    store::Store::default_location()
        .file()
        .parent()
        .map(|d| d.join("downloads.json"))
}

#[tauri::command]
fn load_download_history() -> Vec<DownloadRecord> {
    let Some(path) = downloads_file() else {
        return Vec::new();
    };

    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<DownloadRecord>>(&s).ok())
        .unwrap_or_default()
}

#[tauri::command]
fn save_download_history(records: Vec<DownloadRecord>) -> Result<(), String> {
    let Some(path) = downloads_file() else {
        return Ok(());
    };

    let text = serde_json::to_string_pretty(&records)
        .map_err(|e| format!("序列化下载记录失败：{e}"))?;

    std::fs::write(&path, text).map_err(|e| format!("保存下载记录失败：{e}"))
}

/// 解析指定版本（用于自选版本下载）
#[tauri::command]
async fn resolve_release(
    repo: String,
    tag: String,
    mirror: Option<String>,
) -> Result<CheckResult, String> {
    let token = stored_token();
    let mirror_str = mirror.as_deref().unwrap_or("");
    let remembered = remembered_asset(&repo);
    let release = github::fetch_release_by_tag(&repo, &tag, token.as_deref(), mirror_str).await?;
    Ok(build_check_result(release, mirror_str, remembered.as_deref()).await)
}

/// 列出最近若干个版本
#[tauri::command]
async fn fetch_releases(
    repo: String,
    limit: Option<usize>,
) -> Result<Vec<github::ReleaseInfo>, String> {
    let token = stored_token();
    let mirror = stored_mirror();
    github::list_releases(&repo, token.as_deref(), limit.unwrap_or(30), &mirror).await
}

#[derive(Serialize)]
pub struct DetectedVersion {
    pub version: Option<String>,
    /// `registry` / `exe` / `none`
    pub source: String,
}

/// 推断本机某个软件的已装版本。两个参数都可选，给得越多越准。
#[tauri::command]
fn detect_version(display_name: Option<String>, exe_path: Option<String>) -> DetectedVersion {
    let r = local::detect_installed_version(display_name.as_deref(), exe_path.as_deref());
    DetectedVersion {
        version: r.version,
        source: r.source.to_string(),
    }
}

/// 正在进行的下载：task_id → 取消标志
static CANCELS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();

/// 正在写入的目标文件，防止两个任务同时写同一个 `.part`
static ACTIVE_DESTS: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();

fn active_dests() -> &'static Mutex<std::collections::HashSet<String>> {
    ACTIVE_DESTS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// 下载诊断日志：写在数据目录的 `download.log`，出问题时方便回看
fn diag(msg: &str) {
    let Some(path) = store::Store::default_location()
        .file()
        .parent()
        .map(|d| d.join("download.log"))
    else {
        return;
    };

    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    // 日志超过 200 KB 就轮转一次，避免无限增长
    const MAX_LOG_BYTES: u64 = 200 * 1024;
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let old = path.with_extension("log.old");
            let _ = std::fs::rename(&path, old);
        }
    }

    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = writeln!(f, "{secs} {msg}");
    }
}

/// 借出目标文件；离开作用域自动归还
struct ActiveDest(String);

impl Drop for ActiveDest {
    fn drop(&mut self) {
        if let Ok(mut set) = active_dests().lock() {
            set.remove(&self.0);
        }
    }
}

fn cancels() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    CANCELS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 取消一个正在进行的下载。返回是否找到了对应任务。
#[tauri::command]
fn cancel_download(task_id: String) -> bool {
    let Ok(map) = cancels().lock() else {
        return false;
    };

    if let Some(flag) = map.get(&task_id) {
        flag.store(true, Ordering::SeqCst);
        diag(&format!("cancel request task={task_id} (found)"));
        true
    } else {
        diag(&format!("cancel request task={task_id} (not found)"));
        false
    }
}

#[derive(Serialize)]
pub struct DownloadResult {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    /// `Some(true)` 校验通过，`Some(false)` 不匹配，`None` 没提供期望值
    pub hash_ok: Option<bool>,
}

/// 进度事件。带 `task_id`，前端据此把进度分派到对应的下载项，
/// 多个下载并发时互不覆盖。
#[derive(Clone, Serialize)]
pub struct ProgressEvent {
    pub task_id: String,
    pub received: u64,
    pub total: u64,
    pub speed: u64,
}

/// 下载一个资产并校验。进度通过 `download-progress` 事件推给前端。
///
/// `url` 传 GitHub 原始地址即可，镜像前缀由 `mirror` 参数在后端统一套上。
/// `task_id` 由前端生成（如 `asset:appId:assetId`），用于区分并发下载。
#[tauri::command]
async fn download_asset(
    app: tauri::AppHandle,
    url: String,
    file_name: String,
    expected_sha256: Option<String>,
    dest_dir: Option<String>,
    mirror: Option<String>,
    task_id: String,
) -> Result<DownloadResult, String> {
    // 只接受纯文件名，防止 `../` 逃出下载目录
    if file_name.trim().is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains("..")
        || file_name.contains(':')
        || file_name.contains('\0')
    {
        return Err("文件名非法".to_string());
    }

    let final_url = github::apply_mirror(&url, mirror.as_deref().unwrap_or(""));

    let dir = match dest_dir.filter(|d| !d.trim().is_empty()) {
        Some(d) => std::path::PathBuf::from(d),
        None => local::default_download_dir(),
    };

    let dest = dir.join(file_name.trim());

    // 同一个文件不允许两个任务同时写（推荐区和资产列表可能指向同一文件）
    let dest_key = dest.display().to_string();
    {
        let Ok(mut set) = active_dests().lock() else {
            return Err("内部状态异常".to_string());
        };
        if !set.insert(dest_key.clone()) {
            return Err("这个文件已经在下载了".to_string());
        }
    }
    let _dest_guard = ActiveDest(dest_key);

    diag(&format!("start task={task_id} dest={}", _dest_guard.0));

    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut map) = cancels().lock() {
        map.insert(task_id.clone(), cancel.clone());
    }

    let handle = app.clone();
    let tid = task_id.clone();
    let result = download::download_to_file(&final_url, &dest, &cancel, move |p| {
        let _ = handle.emit(
            "download-progress",
            ProgressEvent {
                task_id: tid.clone(),
                received: p.received,
                total: p.total,
                speed: p.speed,
            },
        );
    })
    .await;

    if let Ok(mut map) = cancels().lock() {
        map.remove(&task_id);
    }

    match &result {
        Ok(o) => diag(&format!("done task={task_id} bytes={}", o.bytes)),
        Err(e) => diag(&format!("fail task={task_id} err={e}")),
    }

    let outcome = result?;

    let hash_ok = expected_sha256
        .as_deref()
        .map(|exp| !exp.trim().is_empty() && exp.trim().eq_ignore_ascii_case(&outcome.sha256));

    Ok(DownloadResult {
        path: outcome.path.display().to_string(),
        sha256: outcome.sha256,
        bytes: outcome.bytes,
        hash_ok,
    })
}

/// 设置面板看到的内容。**不含 Token 明文**，只告诉前端有没有设置。
#[derive(Serialize, Deserialize)]
pub struct SettingsView {
    #[serde(default)]
    pub token_set: bool,
    #[serde(default)]
    pub download_dir: String,
    #[serde(default)]
    pub mirror_prefix: String,
    #[serde(default = "default_true")]
    pub auto_check_on_start: bool,
    #[serde(default)]
    pub check_interval_minutes: u32,
    #[serde(default)]
    pub mirrors: Vec<store::MirrorNode>,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize)]
pub struct PathsInfo {
    /// 实际生效的数据目录
    pub data_dir: String,
    /// 默认便携位置（exe 同目录 data）
    pub default_data_dir: String,
    /// 是否用户自定义
    pub custom_data_dir: bool,
    pub download_dir: String,
}

/// 当前实际使用的数据目录与默认下载目录（供设置面板显示）
#[tauri::command]
fn paths_info() -> PathsInfo {
    let store = store::Store::default_location();
    PathsInfo {
        data_dir: store
            .file()
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        default_data_dir: store::Store::default_portable_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        custom_data_dir: store::Store::configured_data_dir().is_some(),
        download_dir: local::default_download_dir().display().to_string(),
    }
}

/// 更改数据目录。`dir` 为空表示恢复默认（exe 同目录 data）。
/// 会把当前数据复制到新目录，下一次读写即生效。
#[tauri::command]
fn set_data_dir(dir: Option<String>) -> Result<PathsInfo, String> {
    let current = store::Store::default_location();
    let data = current.load();

    match dir.filter(|d| !d.trim().is_empty()) {
        Some(raw) => {
            let target = std::path::PathBuf::from(raw.trim());
            let new_store = store::Store::new(&target);
            new_store
                .save(&data)
                .map_err(|e| format!("写入新数据目录失败：{e}"))?;

            store::Store::set_configured_data_dir(Some(&target))?;
        }
        None => {
            store::Store::set_configured_data_dir(None)?;
        }
    }

    Ok(paths_info())
}

#[tauri::command]
fn load_settings() -> SettingsView {
    let s = store::Store::default_location().load().settings;
    SettingsView {
        token_set: !s.token.is_empty(),
        download_dir: s.download_dir,
        mirror_prefix: s.mirror_prefix,
        auto_check_on_start: s.auto_check_on_start,
        check_interval_minutes: s.check_interval_minutes,
        mirrors: s.mirrors,
    }
}

/// 保存除 Token 外的设置。Token 单独走 `set_token`。
#[tauri::command]
fn save_settings(view: SettingsView) -> Result<(), String> {
    let s = store::Store::default_location();
    let mut data = s.load();

    data.settings.download_dir = view.download_dir;
    data.settings.mirror_prefix = view.mirror_prefix;
    data.settings.auto_check_on_start = view.auto_check_on_start;
    data.settings.check_interval_minutes = view.check_interval_minutes;
    data.settings.mirrors = view.mirrors;

    s.save(&data).map_err(|e| format!("保存设置失败：{e}"))
}

/// 设置或清除 GitHub Token。传 `None` / 空串表示清除。
#[tauri::command]
fn set_token(token: Option<String>) -> Result<(), String> {
    let s = store::Store::default_location();
    let mut data = s.load();

    data.settings.token = match token.filter(|t| !t.trim().is_empty()) {
        Some(t) => secret::protect(t.trim())?,
        None => String::new(),
    };

    s.save(&data).map_err(|e| format!("保存 Token 失败：{e}"))
}

/// 从配置里取镜像前缀（API 直连失败时回退用）
fn stored_mirror() -> String {
    store::Store::default_location()
        .load()
        .settings
        .mirror_prefix
}

/// 这个仓库上次下载的资产名（推荐时优先考虑）
fn remembered_asset(repo: &str) -> Option<String> {
    store::Store::default_location()
        .load()
        .apps
        .iter()
        .find(|a| a.repo.eq_ignore_ascii_case(repo.trim()))
        .and_then(|a| a.last_asset.clone())
        .filter(|s| !s.is_empty())
}

/// 从配置里取 Token 并解密。解不开当作未设置，不阻塞请求。
fn stored_token() -> Option<String> {
    let raw = store::Store::default_location().load().settings.token;
    if raw.is_empty() {
        return None;
    }

    match secret::unprotect(&raw) {
        Ok(t) if !t.is_empty() => Some(t),
        Ok(_) => None,
        Err(err) => {
            log::warn!("Token 解密失败，按未设置处理: {err}");
            None
        }
    }
}

#[tauri::command]
fn list_apps() -> Vec<store::TrackedApp> {
    store::Store::default_location().load().apps
}

#[tauri::command]
fn add_app(
    repo: String,
    display_name: Option<String>,
    installed_version: Option<String>,
) -> Result<store::TrackedApp, String> {
    let (owner, name) =
        github::parse_repo_input(&repo).ok_or_else(|| "仓库地址格式不对".to_string())?;
    let canonical = format!("{owner}/{name}");

    let s = store::Store::default_location();
    let mut data = s.load();

    if data
        .apps
        .iter()
        .any(|a| a.repo.eq_ignore_ascii_case(&canonical))
    {
        return Err(format!("{canonical} 已经在列表里了"));
    }

    let mut app = store::TrackedApp::new(
        canonical.to_lowercase(),
        canonical,
        display_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(name),
    );

    // 显式传入优先，否则自动去注册表找本机已装版本
    app.installed_version = installed_version
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            let probe = app.display_name.clone();
            local::detect_installed_version(Some(&probe), None).version
        });

    data.apps.push(app.clone());
    s.save(&data).map_err(|e| format!("保存失败：{e}"))?;

    Ok(app)
}

#[tauri::command]
fn remove_app(id: String) -> Result<(), String> {
    let s = store::Store::default_location();
    let mut data = s.load();

    let before = data.apps.len();
    data.apps.retain(|a| a.id != id);
    if data.apps.len() == before {
        return Err("没找到这个软件".to_string());
    }

    s.save(&data).map_err(|e| format!("保存失败：{e}"))
}

#[tauri::command]
fn set_app_version(id: String, version: Option<String>) -> Result<(), String> {
    let s = store::Store::default_location();
    let mut data = s.load();

    let app = data
        .apps
        .iter_mut()
        .find(|a| a.id == id)
        .ok_or_else(|| "没找到这个软件".to_string())?;
    app.installed_version = version.filter(|v| !v.trim().is_empty());

    s.save(&data).map_err(|e| format!("保存失败：{e}"))
}

/// 打开资源管理器并选中文件
fn reveal_in_explorer(p: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", p.display()))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("打开文件夹失败：{e}"))?;
    }
    Ok(())
}

/// 处理下载好的文件。
///
/// - `.exe` / `.msix`：直接启动
/// - `.msi`：`msiexec /i`
/// - **压缩包或未知类型：不尝试运行，改为在资源管理器里选中**，由用户自己解压
///
/// 返回 `"run"` 或 `"reveal"`，界面据此显示不同提示。
/// 打开文件夹：目录直接用资源管理器打开，文件则定位到所在目录
#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    let p = std::path::PathBuf::from(&path);

    if !p.exists() {
        return Err("路径不存在".to_string());
    }

    if p.is_dir() {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut cmd = std::process::Command::new("explorer");
            cmd.arg(&p);
            cmd.creation_flags(0x0800_0000);
            cmd.spawn().map_err(|e| format!("打开文件夹失败：{e}"))?;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err("仅支持 Windows".to_string())
        }
    } else {
        reveal_in_explorer(&p)
    }
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show_cmd: i32,
    ) -> *mut std::ffi::c_void;
}

/// 用系统默认程序打开文件（ShellExecuteW，不经过 shell）
#[tauri::command]
fn open_file(path: String) -> Result<(), String> {
    let p = std::path::PathBuf::from(&path);

    if !p.is_file() {
        return Err("文件不存在".to_string());
    }

    #[cfg(windows)]
    {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();

        let h = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };

        // 返回值 > 32 表示成功
        if (h as isize) <= 32 {
            return Err("打开文件失败".to_string());
        }

        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("仅支持 Windows".to_string())
    }
}

#[tauri::command]
fn run_installer(path: String, app_id: Option<String>) -> Result<String, String> {
    let p = std::path::PathBuf::from(&path);
    if !p.is_file() {
        return Err("文件不存在，可能已被移动或删除".to_string());
    }

    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut cmd = match ext.as_str() {
        "msi" => {
            let mut c = std::process::Command::new("msiexec");
            c.arg("/i").arg(&p);
            c
        }
        "exe" | "msix" | "appx" | "msixbundle" => std::process::Command::new(&p),
        _ => {
            reveal_in_explorer(&p)?;
            return Ok("reveal".to_string());
        }
    };

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|e| format!("启动安装程序失败：{e}"))?;

    // 安装器是异步的：延时一段时间后回读注册表，把新版本写回去，
    // 否则装完再检查还会提示「可更新」。
    if let Some(id) = app_id {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(30));

            let s = store::Store::default_location();
            let mut data = s.load();

            let Some(app) = data.apps.iter_mut().find(|a| a.id == id) else {
                return;
            };

            let probe = app.display_name.clone();
            if let Some(v) = local::detect_installed_version(Some(&probe), None).version {
                if app.installed_version.as_deref() != Some(v.as_str()) {
                    log::info!("安装后回读版本: {} -> {v}", app.display_name);
                    app.installed_version = Some(v);
                    let _ = s.save(&data);
                }
            }
        });
    }

    Ok("run".to_string())
}

/// 用默认浏览器打开链接（仅 http/https）
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    let u = url.trim();
    if !u.starts_with("https://") && !u.starts_with("http://") {
        return Err("只允许打开 http(s) 链接".to_string());
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", u])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("打开浏览器失败：{e}"))?;
    }

    Ok(())
}

#[tauri::command]
fn is_newer(latest: String, current: Option<String>) -> bool {
    version::is_newer(&latest, current.as_deref())
}

/// 把一次成功的检查结果写进 apps.json，下次启动直接显示
#[tauri::command]
fn save_check_result(id: String, tag: String) -> Result<(), String> {
    let s = store::Store::default_location();
    let mut data = s.load();

    let app = data
        .apps
        .iter_mut()
        .find(|a| a.id == id)
        .ok_or_else(|| "没找到这个软件".to_string())?;

    app.last_tag = Some(tag);

    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    app.last_checked_at = Some(secs.to_string());

    s.save(&data).map_err(|e| format!("保存失败：{e}"))
}

/// 用真实资产测一个镜像前缀的速度（字节/秒）。
/// 只拉 `duration_secs` 秒就断开，不落盘。
#[tauri::command]
async fn test_mirror(prefix: String, url: String, seconds: Option<u64>) -> Result<u64, String> {
    let target = github::apply_mirror(&url, &prefix);
    download::measure_speed(&target, seconds.unwrap_or(3)).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            store_summary,
            check_repo,
            detect_version,
            download_asset,
            load_settings,
            save_settings,
            list_apps,
            add_app,
            remove_app,
            set_app_version,
            run_installer,
            open_url,
            resolve_release,
            fetch_releases,
            is_newer,
            test_mirror,
            save_check_result,
            set_token,
            paths_info,
            set_data_dir,
            cancel_download,
            open_folder,
            open_file,
            remember_asset,
            set_app_option,
            load_download_history,
            save_download_history
        ])
        .run(tauri::generate_context!())
        .expect("启动 Tauri 应用失败");
}
