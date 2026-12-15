//! 冒烟测试：读本机几个已知软件的卸载表条目。
//!
//! 运行：`cargo run --example probe`

fn main() {
    let probes = [
        "Git",
        "Python",
        "Node.js",
        "Microsoft Edge",
        "Visual Studio",
    ];

    for name in probes {
        let entries = updock_lib::local::find_uninstall_entries(name);
        println!("\n== {name}: 命中 {} 条", entries.len());
        for e in entries.iter().take(3) {
            println!(
                "   {:<50} 版本 {:?}",
                e.display_name, e.display_version
            );
            if let Some(loc) = &e.install_location {
                println!("      安装位置: {loc}");
            }
        }
    }

    println!("\n== 空关键字: {} 条（应为 0）", updock_lib::local::find_uninstall_entries("").len());
}
