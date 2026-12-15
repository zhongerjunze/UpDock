// 发布版不弹出控制台窗口，这行不要删
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    updock_lib::run();
}
