//! GitHub Release 访问与资产筛选。
//!
//! 只用公开 API（`/repos/{owner}/{repo}/releases/latest`），
//! 带可选 Token 提高限额。不做 clone，不做搜索。

use crate::store::{Arch, PatternMode};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const DEFAULT_API: &str = "https://api.github.com";

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Asset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub content_type: String,
    pub download_url: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub published_at: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct RawAsset {
    id: u64,
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    browser_download_url: String,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

fn is_valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// 从各种写法里解析出 `(owner, repo)`
pub fn parse_repo_input(input: &str) -> Option<(String, String)> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }

    // 剥掉协议与域名，只留路径
    let path = match s.find("github.com/") {
        Some(idx) => &s[idx + "github.com/".len()..],
        None => s,
    };

    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let owner = parts.next()?;
    let repo = parts.next()?.trim_end_matches(".git");

    if !is_valid_segment(owner) || !is_valid_segment(repo) {
        return None;
    }

    Some((owner.to_string(), repo.to_string()))
}

impl From<RawAsset> for Asset {
    fn from(raw: RawAsset) -> Self {
        Self {
            id: raw.id,
            name: raw.name,
            size: raw.size,
            content_type: raw.content_type.unwrap_or_default(),
            download_url: raw.browser_download_url,
        }
    }
}

/// 拉取最新 Release。错误信息面向用户，可直接显示。
pub async fn fetch_latest_release(
    repo: &str,
    token: Option<&str>,
    mirror: &str,
) -> Result<ReleaseInfo, String> {
    let (owner, name) = parse_repo_input(repo)
        .ok_or_else(|| "仓库地址格式不对，应为 owner/repo 或 GitHub 链接".to_string())?;

    let url = format!("{DEFAULT_API}/repos/{owner}/{name}/releases/latest");

    let raw: RawRelease = request_json(&url, token, mirror).await?;
    Ok(into_release(raw))
}

/// 拉取指定 tag 的 Release
pub async fn fetch_release_by_tag(
    repo: &str,
    tag: &str,
    token: Option<&str>,
    mirror: &str,
) -> Result<ReleaseInfo, String> {
    let (owner, name) = parse_repo_input(repo)
        .ok_or_else(|| "仓库地址格式不对，应为 owner/repo 或 GitHub 链接".to_string())?;

    let tag = tag.trim();
    if tag.is_empty() {
        return Err("版本号为空".to_string());
    }

    let url = format!("{DEFAULT_API}/repos/{owner}/{name}/releases/tags/{tag}");

    let raw: RawRelease = request_json(&url, token, mirror).await?;
    Ok(into_release(raw))
}

/// 列出最近若干个 Release（含预发布），用于自选版本下载
pub async fn list_releases(
    repo: &str,
    token: Option<&str>,
    limit: usize,
    mirror: &str,
) -> Result<Vec<ReleaseInfo>, String> {
    let (owner, name) = parse_repo_input(repo)
        .ok_or_else(|| "仓库地址格式不对，应为 owner/repo 或 GitHub 链接".to_string())?;

    let limit = limit.clamp(1, 50);
    let url = format!(
        "{DEFAULT_API}/repos/{owner}/{name}/releases?per_page={limit}"
    );

    let raw: Vec<RawRelease> = request_json(&url, token, mirror).await?;
    Ok(raw.into_iter().map(into_release).collect())
}

fn into_release(raw: RawRelease) -> ReleaseInfo {
    ReleaseInfo {
        tag: raw.tag_name,
        name: raw.name.unwrap_or_default(),
        notes: raw.body.unwrap_or_default(),
        published_at: raw.published_at.unwrap_or_default(),
        prerelease: raw.prerelease,
        assets: raw.assets.into_iter().map(Asset::from).collect(),
    }
}

/// API 请求失败的类型：只有网络层失败才值得走镜像重试
enum ApiError {
    Network(String),
    Logic(String),
}

impl ApiError {
    fn message(self) -> String {
        match self {
            ApiError::Network(m) | ApiError::Logic(m) => m,
        }
    }
}

/// 发起一次 GitHub API 请求
async fn request_once<T: serde::de::DeserializeOwned>(
    url: &str,
    token: Option<&str>,
    timeout_secs: u64,
) -> Result<T, ApiError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("UpDock")
        .build()
        .map_err(|e| ApiError::Network(format!("初始化网络客户端失败：{e}")))?;

    let mut req = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");

    if let Some(t) = token {
        if !t.trim().is_empty() {
            req = req.bearer_auth(t.trim());
        }
    }

    let res = req
        .send()
        .await
        .map_err(|e| ApiError::Network(format!("连接 GitHub 失败：{e}。可检查网络或换 API 地址。")))?;

    match res.status().as_u16() {
        200 => {}
        404 => return Err(ApiError::Logic("仓库或版本不存在".to_string())),
        401 => return Err(ApiError::Logic("GitHub Token 无效或已过期".to_string())),
        403 => {
            return Err(ApiError::Logic(
                "GitHub API 限流（匿名 60 次/小时），请到设置里填一个 Token".to_string(),
            ))
        }
        429 => return Err(ApiError::Logic("请求过于频繁，请稍后再试".to_string())),
        code => return Err(ApiError::Logic(format!("GitHub 返回 HTTP {code}"))),
    }

    res.json()
        .await
        .map_err(|e| ApiError::Network(format!("解析 GitHub 响应失败：{e}")))
}

/// 请求 GitHub API。直连失败或超时（8 秒）时，自动用选中节点前缀重试一次；
/// API 明确返回了业务错误（404/401/403 等）则不再重试。
async fn request_json<T: serde::de::DeserializeOwned>(
    url: &str,
    token: Option<&str>,
    mirror: &str,
) -> Result<T, String> {
    match request_once::<T>(url, token, 8).await {
        Ok(v) => Ok(v),
        Err(ApiError::Network(first)) if !mirror.trim().is_empty() => {
            let proxied = format!("{}/{}", mirror.trim().trim_end_matches('/'), url);
            request_once::<T>(&proxied, token, 30)
                .await
                .map_err(|e| format!("{first}；走镜像也失败：{}", e.message()))
        }
        Err(e) => Err(e.message()),
    }
}

pub struct PickCriteria {
    pub extension: Option<String>,
    pub arch: Arch,
    pub pattern: Option<String>,
    pub pattern_mode: PatternMode,
}

impl Default for PickCriteria {
    fn default() -> Self {
        Self {
            extension: None,
            arch: Arch::Any,
            pattern: None,
            pattern_mode: PatternMode::Exact,
        }
    }
}

/// 明显不是安装包的资产
fn is_bad_asset(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const BAD_EXT: [&str; 10] = [
        ".sha256", ".sha512", ".sig", ".asc", ".txt", ".json", ".yml", ".yaml", ".blockmap",
        ".zsync",
    ];
    BAD_EXT.iter().any(|e| lower.ends_with(e))
        || lower.contains("sha256sums")
        || lower.contains("checksums")
        || lower.contains("source code")
}

fn arch_score(name: &str, arch: Arch) -> i32 {
    let n = name.to_ascii_lowercase();
    let is_arm64 = n.contains("aarch64") || n.contains("arm64");
    let is_x64 = n.contains("x86_64") || n.contains("amd64") || n.contains("x64") || n.contains("win64");
    // x86 / i686 / win32 / armv7，但要排除 x86_64 已被算作 x64 的情况
    let is_x86 = !is_x64
        && (n.contains("i686") || n.contains("ia32") || n.contains("win32") || n.contains("armv7"));

    match arch {
        Arch::Any => 0,
        Arch::X64 => {
            if is_arm64 {
                -500
            } else if is_x86 {
                -300
            } else if is_x64 {
                50
            } else {
                0
            }
        }
        Arch::Arm64 => {
            if is_x64 {
                -500
            } else if is_x86 {
                -300
            } else if is_arm64 {
                50
            } else {
                0
            }
        }
    }
}

fn extension_score(name: &str, extension: Option<&str>) -> i32 {
    let lower = name.to_ascii_lowercase();

    match extension {
        Some(ext) => {
            if lower.ends_with(&ext.to_ascii_lowercase()) {
                120
            } else {
                -400
            }
        }
        None => {
            // 未指定扩展名时，按 Windows 安装包偏好排序
            if lower.ends_with(".exe") {
                100
            } else if lower.ends_with(".msi") {
                80
            } else if lower.ends_with(".zip") {
                60
            } else if lower.ends_with(".7z") {
                50
            } else {
                -200
            }
        }
    }
}

/// 从资产列表里挑最像「Windows 安装包」的一个。
///
/// 打分制而不是「第一个命中」：Release 里经常混着源码包、校验文件、多架构产物。
pub fn pick_asset<'a>(assets: &'a [Asset], criteria: &PickCriteria) -> Option<&'a Asset> {
    let mut best: Option<&Asset> = None;
    let mut best_score = 0i32;

    for asset in assets {
        if asset.name.is_empty() {
            continue;
        }

        let mut score = 0i32;

        // 1) 用户指定的筛选条件优先，不匹配直接跳过
        if let Some(pattern) = criteria.pattern.as_deref() {
            match criteria.pattern_mode {
                PatternMode::Exact => {
                    if asset.name != pattern {
                        continue;
                    }
                    score += 1200;
                }
                PatternMode::Regex => {
                    let matched = regex::RegexBuilder::new(pattern)
                        .case_insensitive(true)
                        .build()
                        .map(|re| re.is_match(&asset.name))
                        // 正则写错时不筛除，退回到扩展名/架构规则
                        .unwrap_or(true);
                    if !matched {
                        continue;
                    }
                    score += 1000;
                }
            }
        }

        // 2) 排除明显不是安装包的
        if is_bad_asset(&asset.name) {
            score -= 1000;
        }

        // 3) 扩展名
        score += extension_score(&asset.name, criteria.extension.as_deref());

        // 4) 架构
        score += arch_score(&asset.name, criteria.arch);

        // 5) 体积为 0 的多半是空壳指针文件
        if asset.size == 0 {
            score -= 200;
        }

        if score > best_score {
            best_score = score;
            best = Some(asset);
        }
    }

    best
}

/// 给下载 URL 套上镜像前缀；空前缀表示直连
pub fn apply_mirror(url: &str, mirror_prefix: &str) -> String {
    let prefix = mirror_prefix.trim();
    if prefix.is_empty() || !url.starts_with("https://github.com/") {
        return url.to_string();
    }
    format!("{}/{}", prefix.trim_end_matches('/'), url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, size: u64) -> Asset {
        Asset {
            id: name.len() as u64,
            name: name.to_string(),
            size,
            content_type: "application/octet-stream".into(),
            download_url: format!("https://github.com/o/r/releases/download/v1/{name}"),
        }
    }

    #[test]
    fn 解析仓库输入的多种写法() {
        assert_eq!(
            parse_repo_input("https://github.com/livrasand/Updainium"),
            Some(("livrasand".into(), "Updainium".into()))
        );
        assert_eq!(
            parse_repo_input("livrasand/Updainium"),
            Some(("livrasand".into(), "Updainium".into()))
        );
        assert_eq!(
            parse_repo_input("https://github.com/a/b.git"),
            Some(("a".into(), "b".into()))
        );
        assert_eq!(
            parse_repo_input("https://github.com/a/b/releases/latest"),
            Some(("a".into(), "b".into()))
        );
        assert_eq!(parse_repo_input(""), None);
        assert_eq!(parse_repo_input("随便一段文字"), None);
    }

    #[test]
    fn 优先选windows安装包而不是源码包() {
        let assets = vec![
            asset("Source code (zip)", 1),
            asset("Source code (tar.gz)", 1),
            asset("app-1.0.0.tar.gz", 1),
            asset("app-1.0.0-win-x64.exe", 5_000_000),
        ];
        let picked = pick_asset(
            &assets,
            &PickCriteria {
                arch: Arch::X64,
                ..Default::default()
            },
        );
        assert_eq!(picked.unwrap().name, "app-1.0.0-win-x64.exe");
    }

    #[test]
    fn 排除校验文件() {
        let assets = vec![
            asset("app-sha256sums.txt", 100),
            asset("app.exe.sha256", 100),
            asset("setup.exe", 9_000_000),
        ];
        let picked = pick_asset(
            &assets,
            &PickCriteria {
                arch: Arch::X64,
                ..Default::default()
            },
        );
        assert_eq!(picked.unwrap().name, "setup.exe");
    }

    #[test]
    fn 架构冲突时选对的() {
        let assets = vec![asset("app-arm64.exe", 1), asset("app-x64.exe", 1)];

        let x64 = pick_asset(
            &assets,
            &PickCriteria {
                arch: Arch::X64,
                ..Default::default()
            },
        );
        assert_eq!(x64.unwrap().name, "app-x64.exe");

        let arm = pick_asset(
            &assets,
            &PickCriteria {
                arch: Arch::Arm64,
                ..Default::default()
            },
        );
        assert_eq!(arm.unwrap().name, "app-arm64.exe");
    }

    #[test]
    fn x86_64不会被误判成32位() {
        let assets = vec![asset("app-i686.exe", 1), asset("app-x86_64.exe", 1)];
        let picked = pick_asset(
            &assets,
            &PickCriteria {
                arch: Arch::X64,
                ..Default::default()
            },
        );
        assert_eq!(picked.unwrap().name, "app-x86_64.exe");
    }

    #[test]
    fn 指定扩展名时严格匹配() {
        let assets = vec![asset("app.msi", 1), asset("app.zip", 1)];
        let picked = pick_asset(
            &assets,
            &PickCriteria {
                extension: Some(".zip".into()),
                ..Default::default()
            },
        );
        assert_eq!(picked.unwrap().name, "app.zip");
    }

    #[test]
    fn 精确文件名模式() {
        let assets = vec![asset("a.exe", 1), asset("b.exe", 1)];

        let picked = pick_asset(
            &assets,
            &PickCriteria {
                pattern: Some("b.exe".into()),
                pattern_mode: PatternMode::Exact,
                ..Default::default()
            },
        );
        assert_eq!(picked.unwrap().name, "b.exe");

        let none = pick_asset(
            &assets,
            &PickCriteria {
                pattern: Some("c.exe".into()),
                pattern_mode: PatternMode::Exact,
                ..Default::default()
            },
        );
        assert!(none.is_none());
    }

    #[test]
    fn 正则模式筛选便携版() {
        let assets = vec![asset("app-setup.exe", 1), asset("app-portable.zip", 1)];
        let picked = pick_asset(
            &assets,
            &PickCriteria {
                pattern: Some("portable".into()),
                pattern_mode: PatternMode::Regex,
                ..Default::default()
            },
        );
        assert_eq!(picked.unwrap().name, "app-portable.zip");
    }

    #[test]
    fn 没有合适资产时返回none() {
        assert!(pick_asset(&[asset("readme.md", 1), asset("build.log", 1)], &PickCriteria::default())
            .is_none());
        assert!(pick_asset(&[], &PickCriteria::default()).is_none());
    }

    #[test]
    fn 镜像前缀只加在github地址上() {
        let u = "https://github.com/o/r/releases/download/v1/a.exe";
        assert_eq!(
            apply_mirror(u, "https://gh-proxy.com"),
            format!("https://gh-proxy.com/{u}")
        );
        assert_eq!(
            apply_mirror(u, "https://gh-proxy.com/"),
            format!("https://gh-proxy.com/{u}")
        );
        assert_eq!(apply_mirror(u, ""), u);
        assert_eq!(
            apply_mirror("https://example.com/a.exe", "https://gh-proxy.com"),
            "https://example.com/a.exe"
        );
    }
}
