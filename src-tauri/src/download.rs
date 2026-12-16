//! 下载与校验。
//!
//! 三个约束：
//! 1. 流式写盘，内存占用与文件大小无关
//! 2. 有 `.part` 就续传（Range 请求），服务端不支持则从头来
//! 3. 哈希是硬门槛：调用方拿到 `hash_ok = Some(false)` 必须拒绝继续

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Serialize, Debug)]
pub struct DownloadProgress {
    pub received: u64,
    pub total: u64,
    /// 字节/秒，粗略估计
    pub speed: u64,
}

#[derive(Debug)]
pub struct DownloadOutcome {
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

/// 取消下载时返回的错误标识，前端据此区分「失败」和「主动取消」
pub const CANCELLED: &str = "下载已取消";

/// 边下边算哈希写入 `dest`。
///
/// - `dest` 旁边的 `dest.part` 存在时尝试续传
/// - `cancel` 置位后尽快退出，已下载的 `.part` 保留（下次可续传）
/// - 完成后整体重算一次哈希（续传场景下 .part 前半段没有参与增量哈希）
pub async fn download_to_file<F>(
    url: &str,
    dest: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut on_progress: F,
) -> Result<DownloadOutcome, String>
where
    F: FnMut(DownloadProgress),
{
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| format!("创建下载目录失败：{e}"))?;
    }

    let part = part_path(dest);

    // 续传有时间上限：太旧的半成品直接丢弃，避免磁盘堆积和过期的远端文件
    const PART_TTL_DAYS: u64 = 7;
    let mut existing = 0u64;

    if let Ok(meta) = tokio::fs::metadata(&part).await {
        let fresh = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .map(|age| age < std::time::Duration::from_secs(PART_TTL_DAYS * 24 * 3600))
            .unwrap_or(false);

        if fresh {
            existing = meta.len();
        } else {
            let _ = tokio::fs::remove_file(&part).await;
        }
    }

    // 只限制「连接」和「两次收到数据之间的间隔」，不设总超时：
    // 大文件经镜像下载可能要好几分钟，总超时会在中途把下载切断
    //（曾把 108 MB 的包在 60 秒处断掉，报 error decoding response body）。
    // 同时禁用 gzip：镜像常把二进制包标成 gzip 但内容并非合法 gzip。
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(30))
        .user_agent("UpDock")
        .no_gzip()
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))?;

    let mut req = client
        .get(url)
        .header("User-Agent", "UpDock")
        .header("Accept-Encoding", "identity");
    if existing > 0 {
        req = req.header("Range", format!("bytes={existing}-"));
    }

    let mut res = req
        .send()
        .await
        .map_err(|e| format!("下载请求失败：{e}"))?;

    // 服务端不支持续传（返回 200 而不是 206）时，从头写
    let resuming = existing > 0 && res.status().as_u16() == 206;
    if existing > 0 && !resuming {
        tokio::fs::remove_file(&part).await.ok();
    }

    if !res.status().is_success() {
        return Err(format!("下载失败：HTTP {}", res.status().as_u16()));
    }

    let content_len = res.content_length().unwrap_or(0);
    let total = if resuming && content_len > 0 {
        content_len + existing
    } else {
        content_len
    };
    let received_start = if resuming { existing } else { 0 };

    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resuming)
        .truncate(!resuming)
        .open(&part)
        .await
        .map_err(|e| format!("打开临时文件失败：{e}"))?;

    let mut received = received_start;
    let mut last_tick = std::time::Instant::now();
    let mut last_bytes = received;
    let mut speed = 0u64;

    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|e| format!("读取数据流失败（超过 30 秒没有数据，或镜像异常）：{e}"))?
    {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = file.flush().await;
            drop(file);
            // 保留 .part 以便续传；超过 7 天由下次下载自动清理
            return Err(CANCELLED.to_string());
        }

        file.write_all(&chunk)
            .await
            .map_err(|e| format!("写入磁盘失败：{e}"))?;
        received += chunk.len() as u64;

        let now = std::time::Instant::now();
        if now.duration_since(last_tick).as_millis() >= 300 {
            let dt = now.duration_since(last_tick).as_secs_f64();
            if dt > 0.0 {
                speed = ((received - last_bytes) as f64 / dt) as u64;
            }
            last_tick = now;
            last_bytes = received;
            on_progress(DownloadProgress {
                received,
                total,
                speed,
            });
        }
    }

    file.flush()
        .await
        .map_err(|e| format!("刷新磁盘缓冲失败：{e}"))?;
    drop(file);

    on_progress(DownloadProgress {
        received,
        total: if total == 0 { received } else { total },
        speed,
    });

    let sha256 = hash_file(&part).await?;
    tokio::fs::rename(&part, dest)
        .await
        .map_err(|e| format!("重命名临时文件失败：{e}"))?;

    Ok(DownloadOutcome {
        path: dest.to_path_buf(),
        sha256,
        bytes: received,
    })
}

pub fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

/// 拉取一个小的文本资源（`SHA256SUMS` 这类），不落盘
pub async fn fetch_text(url: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("UpDock")
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))?;

    let res = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("请求校验文件失败：{e}"))?;

    if !res.status().is_success() {
        return Err(format!("校验文件返回 HTTP {}", res.status().as_u16()));
    }

    res.text()
        .await
        .map_err(|e| format!("读取校验文件失败：{e}"))
}

/// 测速：拉 `duration_secs` 秒就断开，返回字节/秒。不落盘。
pub async fn measure_speed(url: &str, duration_secs: u64) -> Result<u64, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("UpDock")
        .no_gzip()
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))?;

    let started = std::time::Instant::now();

    let mut res = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("连接失败：{e}"))?;

    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }

    let limit = std::time::Duration::from_secs(duration_secs.max(1));
    let mut bytes = 0u64;

    // 出错即当作测速结束，把已统计的量算进去
    while let Ok(Some(chunk)) = res.chunk().await {
        bytes += chunk.len() as u64;
        if started.elapsed() >= limit {
            break;
        }
    }

    let secs = started.elapsed().as_secs_f64();
    if secs <= 0.0 {
        return Ok(0);
    }

    Ok((bytes as f64 / secs) as u64)
}

pub async fn hash_file(path: &Path) -> Result<String, String> {
    use tokio::io::AsyncReadExt;

    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("打开文件失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| format!("读取文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

/// 从 `SHA256SUMS` 文本里找某个文件的哈希。
/// 兼容 `<hash>  name` 与 `<hash> *name`，文件名忽略路径部分。
pub fn find_hash_in_sums(sums_text: &str, file_name: &str) -> Option<String> {
    let target = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .to_ascii_lowercase();
    if target.is_empty() {
        return None;
    }

    for line in sums_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // 前 64 位十六进制 + 空白 + 可能的 * + 文件名
        let (hash, rest) = match line.split_once(char::is_whitespace) {
            Some(v) => v,
            None => continue,
        };
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let name = rest.trim().trim_start_matches('*');
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if name.eq_ignore_ascii_case(&target) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 解析sha256sums的标准格式() {
        let text = "\
abc123  app.exe
d4e5f6  *other.zip
";
        // abc123 不是 64 位，应被忽略
        assert_eq!(find_hash_in_sums(text, "app.exe"), None);
    }

    #[test]
    fn 解析完整64位哈希() {
        let h1 = "a".repeat(64);
        let h2 = "b".repeat(64);
        let text = format!("{h1}  app.exe\n{h2} *tool.zip\n");

        assert_eq!(find_hash_in_sums(&text, "app.exe"), Some(h1.clone()));
        assert_eq!(find_hash_in_sums(&text, "tool.zip"), Some(h2.clone()));
        assert_eq!(find_hash_in_sums(&text, "missing.exe"), None);
    }

    #[test]
    fn 文件名大小写不敏感且忽略路径() {
        let h = "c".repeat(64);
        let text = format!("{h}  ./dist/App.EXE\n");
        assert_eq!(find_hash_in_sums(&text, "app.exe"), Some(h));
    }

    #[test]
    fn 跳过注释和空行() {
        let h = "d".repeat(64);
        let text = format!("# comment\n\n{h}  a.exe\n");
        assert_eq!(find_hash_in_sums(&text, "a.exe"), Some(h));
    }

    #[test]
    fn part文件路径加后缀() {
        let p = part_path(Path::new("C:/tmp/app.exe"));
        assert_eq!(p.to_string_lossy(), "C:/tmp/app.exe.part");
    }

    #[tokio::test]
    async fn 计算已知内容的哈希() {
        let dir = std::env::temp_dir().join(format!("updock-hash-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let f = dir.join("a.txt");
        tokio::fs::write(&f, b"abc").await.unwrap();

        // sha256("abc")
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hash_file(&f).await.unwrap(), expected);

        tokio::fs::remove_dir_all(&dir).await.ok();
    }
}
