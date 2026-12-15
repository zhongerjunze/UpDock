//! 真实下载冒烟测试：拉一个几 KB 的 SHA256SUMS。
//!
//! 运行：`cargo run --example download_probe`
//! 想测镜像：`cargo run --example download_probe -- https://gh-proxy.com/https://github.com/...`

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let default_url =
        "https://github.com/livrasand/Updainium/releases/download/v1.6.5/SHA256SUMS";
    let url = std::env::args().nth(1).unwrap_or_else(|| default_url.to_string());

    let dest = std::env::temp_dir().join("updock-probe-SHA256SUMS");

    println!("URL : {url}");
    println!("目标: {}", dest.display());

    let mut last_print = std::time::Instant::now();
    let cancel = std::sync::atomic::AtomicBool::new(false);

    let result = updock_lib::download::download_to_file(&url, &dest, &cancel, |p| {
        if last_print.elapsed().as_millis() >= 200 {
            last_print = std::time::Instant::now();
            println!("  {} / {} 字节  {} KB/s", p.received, p.total, p.speed / 1024);
        }
    })
    .await;

    match result {
        Ok(o) => {
            println!("\n完成");
            println!("  文件 : {}", o.path.display());
            println!("  大小 : {} 字节", o.bytes);
            println!("  SHA256: {}", o.sha256);

            let text = std::fs::read_to_string(&o.path).unwrap_or_default();
            println!("  内容前两行:");
            for line in text.lines().take(2) {
                println!("    {line}");
            }

            // 用刚才下到的 SHA256SUMS 反查其中一个文件，验证解析器
            if let Some(first) = text.lines().next() {
                if let Some((hash, rest)) = first.split_once(char::is_whitespace) {
                    let name = rest.trim().trim_start_matches('*');
                    let found = updock_lib::download::find_hash_in_sums(&text, name);
                    println!(
                        "  解析校验: {name} -> {} ({})",
                        found.as_deref() == Some(hash),
                        if found.is_some() { "命中" } else { "未命中" }
                    );
                }
            }

            std::fs::remove_file(&o.path).ok();
        }
        Err(e) => {
            eprintln!("失败: {e}");
            std::process::exit(1);
        }
    }
}
