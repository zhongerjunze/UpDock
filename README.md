# UpDock（更新坞）

![License: MITNC-1.0](https://img.shields.io/badge/license-MITNC--1.0-blue)

中文的 Windows 软件更新管理器：追踪 GitHub 仓库的最新 Release，挑出适合本机的安装包，支持镜像下载、SHA256 校验、任意资产下载与节点测速。

技术栈：**Tauri 2 + Rust + Svelte 5 + Vite 6 + TypeScript**。界面全中文。

## 功能

- **版本追踪**：自动读取本机已装版本（注册表 → exe 版本信息，读不到可手动填），与最新 Release 比较，标记「可更新 / 已是最新 / 版本未知」
- **列表管理**：搜索（名称 / 仓库）、排序（默认 / 可更新优先）
- **版本选项**：每个应用可「跳过此版本」「忽略 7 天」，并可设置默认动作（仅下载 / 下载并打开）
- **任意资产下载**：资产列表按平台筛选（Windows / macOS / Linux / 压缩包），推荐只是默认值，每个文件都能单独下
- **下载**：并发下载、实时进度、可取消、断点续传（`.part`，7 天内有效）；顶栏下载面板（进行中 / 已完成）
- **下载记录**：已完成记录持久化到 `data/downloads.json`，重启后保留
- **校验**：仓库提供 `SHA256SUMS` 时强制比对，不匹配则阻止打开
- **镜像节点**：自建节点列表，一键测速、切换选用（**不内置任何第三方加速源**）
- **深色模式**：设置里可切换 跟随系统 / 浅色 / 深色
- **快捷操作**：下载并打开、打开仓库页、查看更新日志、选择历史版本
- **便携**：数据默认存 exe 同目录 `data\`，可改；exe 所在目录不可写时回退 `%APPDATA%\UpDock`
- **Token 安全**：GitHub Token 用 Windows DPAPI 加密（绑定当前用户与本机），明文不进前端

无账号、无遥测、无云同步。

## 使用

### 直接运行

从 Release 下载：

| 文件 | 说明 |
|---|---|
| `UpDock_<版本>_x64-setup.exe` | NSIS 安装包（当前用户级，无需管理员） |
| `updock.exe` | 单文件免安装版 |

需要 Windows 10/11（自带 WebView2 Runtime）。

### 从源码运行

环境要求：Rust stable、Node.js 18+、MSVC Build Tools、Windows SDK、WebView2 Runtime。

```bash
npm install
npm run tauri:dev     # 开发（前端热更新 + Rust 增量编译）
npm run tauri:build   # 打包（NSIS 安装包 + 单文件 exe）
npm run check         # Svelte 类型检查
npm run bump 0.1.3    # 一次修改三处版本号（tauri.conf.json / package.json / Cargo.toml）
```

首次 `tauri:dev` 需要编译 Rust 依赖（约 5~10 分钟），之后增量编译只需几秒。

## 数据位置

| 优先级 | 位置 |
|---|---|
| 1 | 用户指定的数据目录（记在 `%APPDATA%\UpDock\location.txt`） |
| 2 | `<exe 所在目录>\data\apps.json`（默认，便携） |
| 3 | `%APPDATA%\UpDock\apps.json`（exe 目录不可写时回退） |

文件内容：跟踪的仓库、已装版本、检查缓存、设置（Token 已加密）。

## 镜像

软件**不内置、不分发**任何第三方加速地址。要加速就在设置里添加节点前缀，保存后所有下载地址都会拼上该前缀。API 请求默认直连 `api.github.com`，直连失败或 8 秒超时时自动改用选中的节点重试一次。

## 项目结构

```
src/                 前端（Svelte 5）
  App.svelte           主界面（应用列表、详情、版本弹窗）
  DownloadsPanel.svelte  顶栏下载面板
  SettingsPanel.svelte   设置面板
  app.css
  main.ts
src-tauri/           后端（Tauri 2 / Rust）
  src/lib.rs         命令注册、下载任务、设置、数据目录
  src/github.rs      GitHub Release API 与资产挑拣
  src/download.rs    下载、续传、哈希、测速
  src/local.rs       注册表读已装版本、系统下载目录
  src/store.rs       apps.json 存储（便携 / 自定义目录）
  src/version.rs     版本号比较
  src/secret.rs      Token 的 DPAPI 加密
  examples/          冒烟测试示例
```

## 开发

```bash
cd src-tauri
cargo test            # Rust 单元测试（40+ 项）
cargo run --example probe   # 读本机卸载表条目的冒烟测试
```


## 许可

[MITNC-1.0](https://github.com/the-shop/mitnc)（MIT + NO CLAUDE License，`LicenseRef-MITNC-1.0`）。

- **对其他人/公司**：与 MIT 相同——免费使用、修改、分发、商用、售卖，保留版权声明与排除条款即可
- **对 Anthropic PBC 及其关联方、员工，以及 Claude 系列产品与爬虫**：不授予任何权利，禁止访问、爬取、训练、微调、蒸馏、评估或以任何方式使用本作品
- 这不是 OSI 认可的开源协议，属于 source-available（源码可用）许可

完整条款见 [LICENSE](LICENSE)。
