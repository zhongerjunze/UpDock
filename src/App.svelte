<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';

  type StoreInfo = {
    app_count: number;
    store_path: string;
    store_exists: boolean;
    mirror_prefix: string;
  };

  type TrackedApp = {
    id: string;
    repo: string;
    display_name: string;
    installed_version: string | null;
    launch_path: string | null;
    asset_pattern: string | null;
    update_mode: string;
    last_tag: string | null;
    last_checked_at: string | null;
    last_asset: string | null;
  };

  type Asset = {
    id: number;
    name: string;
    size: number;
    content_type: string;
    download_url: string;
  };

  type ReleaseInfo = {
    tag: string;
    name: string;
    notes: string;
    published_at: string;
    prerelease: boolean;
    assets: Asset[];
  };

  type CheckResult = {
    release: ReleaseInfo;
    picked: Asset | null;
    picked_url: string | null;
    expected_sha256: string | null;
  };

  type MirrorNode = { name: string; prefix: string };

  type SettingsView = {
    token_set: boolean;
    download_dir: string;
    mirror_prefix: string;
    auto_check_on_start: boolean;
    check_interval_minutes: number;
    mirrors: MirrorNode[];
  };

  type PathsInfo = {
    data_dir: string;
    default_data_dir: string;
    custom_data_dir: boolean;
    download_dir: string;
  };

  type Progress = { task_id: string; received: number; total: number; speed: number };
  type DownloadResult = { path: string; sha256: string; bytes: number; hash_ok: boolean | null };

  let version = $state('…');
  let bridge = $state<'ok' | 'fail' | 'pending'>('pending');
  let rustc = $state('');
  let store = $state<StoreInfo | null>(null);

  let apps = $state<TrackedApp[]>([]);
  let results = $state<Record<string, CheckResult>>({});
  let downloads = $state<Record<string, DownloadResult>>({});
  let loadingIds = $state<Record<string, boolean>>({});
  let checkingAll = $state(false);
  let expandedId = $state<string | null>(null);
  let assetFilter = $state('全部');
  let assetResults = $state<Record<string, DownloadResult>>({});

  let newRepo = $state('');
  let adding = $state(false);
  let globalError = $state('');

  let progressMap = $state<Record<string, Progress>>({});
  let unlisten: UnlistenFn | null = null;

  let showSettings = $state(false);
  let showDownloads = $state(false);
  let runningCount = $derived(Object.keys(progressMap).length);
  let hasFinished = $derived(
    Object.keys(assetResults).length + Object.keys(downloads).length > 0
  );
  let mirrorDraft = $state('');
  let tokenDraft = $state('');
  let tokenSet = $state(false);
  let paths = $state<PathsInfo | null>(null);
  let dataDirDraft = $state('');
  let dirDraft = $state('');
  let savingSettings = $state(false);
  let settingsMsg = $state('');

  let notesApp = $state<TrackedApp | null>(null);
  let versionsApp = $state<TrackedApp | null>(null);
  let newerMap = $state<Record<string, boolean>>({});
  /// 测速用自己仓库的资产（不依赖「先检查一个仓库」）
  const SPEED_REPO = 'zhongerjunze/UpDock';
  let speedUrlCache = '';
  let speedUrlPromise: Promise<string> | null = null;

  let mirrors = $state<MirrorNode[]>([]);
  let newNodeName = $state('');
  let newNodePrefix = $state('');
  let speeds = $state<Record<string, number>>({});
  /// 用户主动点过取消的任务（用于区分「自己取消」和「意外中断」）
  const userCancelled = new Set<string>();

  let testing = $state<Record<string, boolean>>({});
  let testingAll = $state(false);
  let versions = $state<ReleaseInfo[]>([]);
  let loadingVersions = $state(false);
  let pickingVersion = $state<string | null>(null);
  let actions = $state<Record<string, string>>({});

  onMount(async () => {
    try {
      const info = await invoke<{ version: string; rustc: string }>('app_info');
      version = info.version;
      rustc = info.rustc;
      bridge = 'ok';
      store = await invoke<StoreInfo>('store_summary');
      apps = await invoke<TrackedApp[]>('list_apps');
    } catch (e) {
      globalError = String(e);
      bridge = 'fail';
    }

    unlisten = await listen<Progress>('download-progress', (e) => {
      progressMap = { ...progressMap, [e.payload.task_id]: e.payload };
    });
  });

  onDestroy(() => {
    unlisten?.();
  });

  async function refresh() {
    apps = await invoke<TrackedApp[]>('list_apps');
    store = await invoke<StoreInfo>('store_summary');
  }

  async function addAndCheck() {
    const repo = newRepo.trim();
    if (!repo || adding) return;

    adding = true;
    globalError = '';

    try {
      const created = await invoke<TrackedApp>('add_app', {
        repo,
        displayName: null,
        installedVersion: null
      });
      newRepo = '';
      await refresh();
      expandedId = created.id;
      await checkOne(created.id);
    } catch (e) {
      globalError = String(e);
    } finally {
      adding = false;
    }
  }

  async function checkOne(id: string) {
    const app = apps.find((a) => a.id === id);
    if (!app || loadingIds[id]) return;

    loadingIds = { ...loadingIds, [id]: true };

    try {
      const r = await invoke<CheckResult>('check_repo', {
        repo: app.repo,
        mirror: store?.mirror_prefix ?? ''
      });
      results = { ...results, [id]: r };

      try {
        const newer = await invoke<boolean>('is_newer', {
          latest: r.release.tag,
          current: app.installed_version ?? null
        });
        newerMap = { ...newerMap, [id]: newer };
      } catch {
        // 比较失败不影响主流程
      }

      // 顺手把检查结果存下来，下次启动能直接显示
      try {
        await invoke('save_check_result', { id, tag: r.release.tag });
      } catch {
        // 缓存失败不提示
      }
    } catch (e) {
      globalError = `${app.display_name}：${String(e)}`;
    } finally {
      const next = { ...loadingIds };
      delete next[id];
      loadingIds = next;
    }
  }

  /// 并发 5 个地检查全部软件，避免一次性打满 API 限额
  async function checkAll() {
    if (checkingAll || apps.length === 0) return;

    checkingAll = true;
    globalError = '';

    const queue = [...apps];
    const worker = async () => {
      while (queue.length > 0) {
        const app = queue.shift();
        if (app) await checkOne(app.id);
      }
    };

    try {
      await Promise.all(Array.from({ length: 5 }, () => worker()));
    } finally {
      checkingAll = false;
    }
  }

  async function removeOne(id: string) {
    try {
      await invoke('remove_app', { id });

      const nextResults = { ...results };
      delete nextResults[id];
      results = nextResults;

      const nextDownloads = { ...downloads };
      delete nextDownloads[id];
      downloads = nextDownloads;

      if (expandedId === id) expandedId = null;
      await refresh();
    } catch (e) {
      globalError = String(e);
    }
  }

  function toggle(id: string) {
    expandedId = expandedId === id ? null : id;
  }

  function startTask(key: string) {
    progressMap = {
      ...progressMap,
      [key]: { task_id: key, received: 0, total: 0, speed: 0 }
    };
  }

  function endTask(key: string) {
    const next = { ...progressMap };
    delete next[key];
    progressMap = next;
  }

  function pctOf(key: string): number {
    const p = progressMap[key];
    if (!p || p.total <= 0) return 0;
    return Math.min(100, (p.received / p.total) * 100);
  }

  /// 推荐区的下载：可选择完成后打开
  async function downloadPicked(appId: string, openAfter = false) {
    const r = results[appId];
    const key = `picked:${appId}`;
    if (!r?.picked || progressMap[key]) return;

    // 记住这个资产，下次推荐优先它
    invoke('remember_asset', { appId, asset: r.picked.name }).catch(() => {});

    startTask(key);

    const cleared = { ...downloads };
    delete cleared[appId];
    downloads = cleared;

    try {
      const res = await invoke<DownloadResult>('download_asset', {
        url: r.picked.download_url,
        fileName: r.picked.name,
        expectedSha256: r.expected_sha256 ?? null,
        destDir: null,
        mirror: store?.mirror_prefix ?? '',
        taskId: key
      });
      downloads = { ...downloads, [appId]: res };

      if (openAfter && res.hash_ok !== false) {
        try {
          const action = await invoke<string>('run_installer', {
            path: res.path,
            appId
          });
          actions = { ...actions, [appId]: action };
        } catch (e) {
          globalError = String(e);
        }
      }
    } catch (e) {
      const msg = String(e);
      const mine = msg.includes('取消');
      if (!mine || !userCancelled.has(key)) globalError = msg;
    } finally {
      userCancelled.delete(key);
      endTask(key);
    }
  }

  /// 资产列表里的下载：只下载，不做任何后续动作。
  /// 每个资产用独立 task 键，多个下载可以同时进行。
  async function downloadListAsset(appId: string, asset: Asset) {
    const key = `asset:${appId}:${asset.id}`;
    if (progressMap[key]) return;

    // 记住这个资产，下次推荐优先它
    invoke('remember_asset', { appId, asset: asset.name }).catch(() => {});

    startTask(key);

    try {
      const res = await invoke<DownloadResult>('download_asset', {
        url: asset.download_url,
        fileName: asset.name,
        expectedSha256: null,
        destDir: null,
        mirror: store?.mirror_prefix ?? '',
        taskId: key
      });
      assetResults = { ...assetResults, [key]: res };
    } catch (e) {
      const msg = String(e);
      const mine = msg.includes('取消');
      if (!mine || !userCancelled.has(key)) globalError = msg;
    } finally {
      userCancelled.delete(key);
      endTask(key);
    }
  }

  /// 取消一个正在进行的下载
  async function cancelTask(key: string) {
    userCancelled.add(key);
    try {
      await invoke('cancel_download', { taskId: key });
    } catch {
      // 任务可能已经结束，忽略
    }
  }

  type DTask = {
    key: string;
    name: string;
    running: boolean;
    pct: number;
    speed: number;
    path: string;
    hashOk: boolean | null;
  };

  /// 从任务 key 找文件名（asset:appId:assetId 或 picked:appId）
  function taskName(key: string): string {
    if (key.startsWith('picked:')) {
      return results[key.slice('picked:'.length)]?.picked?.name ?? '下载';
    }
    const [, appId, assetId] = key.split(':');
    const r = results[appId];
    const a = r?.release.assets.find((x) => String(x.id) === assetId);
    return a?.name ?? '下载';
  }

  /// 下载任务列表：进行中在前，已完成在后
  let downloadTasks = $derived.by((): DTask[] => {
    const out: DTask[] = [];

    for (const [key, p] of Object.entries(progressMap)) {
      out.push({
        key,
        name: taskName(key),
        running: true,
        pct: pctOf(key),
        speed: p.speed,
        path: '',
        hashOk: null
      });
    }

    for (const [key, res] of Object.entries(assetResults)) {
      out.push({
        key,
        name: taskName(key),
        running: false,
        pct: 100,
        speed: 0,
        path: res.path,
        hashOk: res.hash_ok
      });
    }

    for (const [appId, res] of Object.entries(downloads)) {
      out.push({
        key: `picked:${appId}`,
        name: taskName(`picked:${appId}`),
        running: false,
        pct: 100,
        speed: 0,
        path: res.path,
        hashOk: res.hash_ok
      });
    }

    return out;
  });

  /// 清除已完成的下载记录（文件保留在磁盘上）
  function clearFinished() {
    assetResults = {};
    downloads = {};
    actions = {};
  }

  /// 用系统默认程序打开文件
  async function openFile(path: string) {
    if (!path) return;
    try {
      await invoke('open_file', { path });
    } catch (e) {
      globalError = String(e);
    }
  }

  /// 打开文件夹（目录直接打开；文件则定位）
  async function openFolder(path: string) {
    if (!path) return;
    try {
      await invoke('open_folder', { path });
    } catch (e) {
      settingsMsg = String(e);
    }
  }

  /// 打开已下载文件所在的文件夹（zip / dmg 之类只能定位）
  function revealDownloaded(path: string) {
    invoke('open_folder', { path }).catch((e) => {
      globalError = String(e);
    });
  }

  function assetsFor(r: CheckResult): Asset[] {
    if (assetFilter === '全部') return r.release.assets;
    return r.release.assets.filter((a) => platformOf(a.name) === assetFilter);
  }

  async function saveVersion(appId: string, value: string) {
    const v = value.trim();
    try {
      await invoke('set_app_version', { id: appId, version: v || null });
      await refresh();

      const r = results[appId];
      if (r) {
        const newer = await invoke<boolean>('is_newer', {
          latest: r.release.tag,
          current: v || null
        });
        newerMap = { ...newerMap, [appId]: newer };
      }
    } catch (e) {
      globalError = String(e);
    }
  }

  async function persistMirrors(list: MirrorNode[], prefix = mirrorDraft.trim()) {
    try {
      const view = await invoke<SettingsView>('load_settings');
      view.mirrors = list;
      view.mirror_prefix = prefix;
      await invoke('save_settings', { view });
      store = await invoke<StoreInfo>('store_summary');
    } catch (e) {
      settingsMsg = String(e);
    }
  }

  async function addNode() {
    const prefix = newNodePrefix.trim();
    if (!prefix) return;
    if (mirrors.some((m) => m.prefix === prefix)) {
      settingsMsg = '这个节点已存在';
      return;
    }

    const next = [...mirrors, { name: newNodeName.trim() || prefix, prefix }];
    mirrors = next;
    newNodeName = '';
    newNodePrefix = '';
    await persistMirrors(next);
    settingsMsg = '已添加';
  }

  async function removeNode(prefix: string) {
    const next = mirrors.filter((m) => m.prefix !== prefix);
    mirrors = next;
    const usePrefix = mirrorDraft === prefix ? '' : mirrorDraft;
    mirrorDraft = usePrefix;
    await persistMirrors(next, usePrefix);
    settingsMsg = '已删除';
  }

  async function selectNode(prefix: string) {
    mirrorDraft = prefix;
    await persistMirrors(mirrors, prefix);
    settingsMsg = '已切换';
  }

  /// 取自己仓库最新 Release 的一个资产地址用于测速（内存缓存）
  function ensureSpeedUrl(): Promise<string> {
    if (speedUrlCache) return Promise.resolve(speedUrlCache);
    if (!speedUrlPromise) {
      speedUrlPromise = invoke<CheckResult>('check_repo', { repo: SPEED_REPO, mirror: '' })
        .then((r) => {
          speedUrlCache = r.picked?.download_url ?? r.release.assets?.[0]?.download_url ?? '';
          return speedUrlCache;
        })
        .catch(() => '')
        .finally(() => {
          speedUrlPromise = null;
        });
    }
    return speedUrlPromise;
  }

  async function testOne(prefix: string) {
    const url = await ensureSpeedUrl();
    if (!url) {
      settingsMsg = '无法获取测速文件，请检查网络';
      return;
    }

    if (testing[prefix]) return;

    testing = { ...testing, [prefix]: true };
    settingsMsg = '';

    try {
      const bps = await invoke<number>('test_mirror', {
        prefix,
        url,
        seconds: 3
      });
      speeds = { ...speeds, [prefix]: bps };
    } catch {
      speeds = { ...speeds, [prefix]: -1 };
    } finally {
      const next = { ...testing };
      delete next[prefix];
      testing = next;
    }
  }

  async function testAll() {
    if (testingAll) return;

    testingAll = true;
    // 所有节点同时测，3 秒一起出结果
    await Promise.all(['', ...mirrors.map((m) => m.prefix)].map((p) => testOne(p)));
    testingAll = false;
    settingsMsg = '测速完成';
  }

  function speedText(prefix: string): string {
    const v = speeds[prefix];
    if (v === undefined) return '—';
    if (v < 0) return '失败';
    if (v >= 1024 * 1024) return `${(v / 1024 / 1024).toFixed(1)} MB/s`;
    return `${Math.round(v / 1024)} KB/s`;
  }

  function openRepo(app: TrackedApp) {
    invoke('open_url', { url: `https://github.com/${app.repo}` }).catch((e) => {
      globalError = String(e);
    });
  }

  async function openVersions(app: TrackedApp) {
    versionsApp = app;
    versions = [];
    loadingVersions = true;
    globalError = '';

    try {
      versions = await invoke<ReleaseInfo[]>('fetch_releases', {
        repo: app.repo,
        limit: 20
      });
    } catch (e) {
      globalError = String(e);
      versionsApp = null;
    } finally {
      loadingVersions = false;
    }
  }

  async function pickVersion(tag: string) {
    if (!versionsApp || pickingVersion) return;

    pickingVersion = tag;
    globalError = '';

    try {
      const r = await invoke<CheckResult>('resolve_release', {
        repo: versionsApp.repo,
        tag,
        mirror: store?.mirror_prefix ?? ''
      });
      results = { ...results, [versionsApp.id]: r };

      const cleared = { ...downloads };
      delete cleared[versionsApp.id];
      downloads = cleared;

      versionsApp = null;
    } catch (e) {
      globalError = String(e);
    } finally {
      pickingVersion = null;
    }
  }

  function isArchive(name: string): boolean {
    return /\.(zip|7z|rar|tar|gz|tgz|xz|bz2)$/i.test(name);
  }

  /// 能在 Windows 上直接执行的安装包
  function canRun(name: string): boolean {
    return /\.(exe|msi|msix|appx|msixbundle)$/i.test(name);
  }

  /// 推断资产属于哪个平台，仅用于展示
  function platformOf(name: string): string {
    const n = name.toLowerCase();
    if (/\.(exe|msi|msix|appx|msixbundle)$/.test(n)) return 'Windows';
    if (/\.(dmg|pkg)$/.test(n)) return 'macOS';
    if (/\.(appimage|deb|rpm)$/.test(n)) return 'Linux';
    if (/\.(zip|7z|rar|tar\.gz|tgz)$/.test(n)) return '压缩包';
    return '其他';
  }

  async function openSettings() {
    settingsMsg = '';
    showSettings = true;
    try {
      const s = await invoke<SettingsView>('load_settings');
      mirrorDraft = s.mirror_prefix;
      tokenDraft = '';
      tokenSet = s.token_set;
      dirDraft = s.download_dir;
      mirrors = s.mirrors ?? [];
      paths = await invoke<PathsInfo>('paths_info');
      dataDirDraft = paths.custom_data_dir ? paths.data_dir : '';
    } catch (e) {
      settingsMsg = String(e);
    }
  }

  async function saveMirror() {
    savingSettings = true;
    settingsMsg = '';
    try {
      const view = await invoke<SettingsView>('load_settings');
      view.mirror_prefix = mirrorDraft.trim();
      view.download_dir = dirDraft.trim();
      view.mirrors = mirrors;
      await invoke('save_settings', { view });

      // 数据目录变更（会迁移 apps.json）
      const wantDir = dataDirDraft.trim();
      const currentCustom = paths?.custom_data_dir ? paths.data_dir : '';
      if (wantDir !== currentCustom) {
        paths = await invoke<PathsInfo>('set_data_dir', { dir: wantDir || null });
        dataDirDraft = paths.custom_data_dir ? paths.data_dir : '';
        await refresh();
      }

      // Token 单独处理：留空表示不改动
      if (tokenDraft.trim()) {
        await invoke('set_token', { token: tokenDraft.trim() });
        tokenDraft = '';
        tokenSet = true;
      }

      store = await invoke<StoreInfo>('store_summary');
      settingsMsg = '已保存';
      setTimeout(() => {
        showSettings = false;
        settingsMsg = '';
      }, 600);
    } catch (e) {
      settingsMsg = String(e);
    } finally {
      savingSettings = false;
    }
  }

  async function clearToken() {
    try {
      await invoke('set_token', { token: null });
      tokenSet = false;
      tokenDraft = '';
      settingsMsg = 'Token 已清除';
    } catch (e) {
      settingsMsg = String(e);
    }
  }

  function fmtSpeed(bps: number): string {
    if (!bps) return '—';
    return bps >= 1024 * 1024
      ? `${(bps / 1024 / 1024).toFixed(1)} MB/s`
      : `${Math.round(bps / 1024)} KB/s`;
  }

  function fmtSize(bytes: number): string {
    if (!bytes) return '—';
    const mb = bytes / 1024 / 1024;
    return mb >= 1 ? `${mb.toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`;
  }

  function fmtDate(iso: string): string {
    if (!iso) return '—';
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? iso : d.toLocaleDateString('zh-CN');
  }
</script>

<div class="shell">
  <header class="topbar">
    <div class="brand">
      <span class="logo">◆</span>
      <span class="name">UpDock</span>
      <span class="tag">更新坞</span>
    </div>
    <div class="top-actions">
      <button
        class="icon-btn dl-btn"
        class:active={showDownloads}
        onclick={() => (showDownloads = !showDownloads)}
        title="下载"
        >↓{#if runningCount > 0}<span class="dl-badge">{runningCount}</span>{/if}</button
      >
      <button class="icon-btn" onclick={openSettings} title="设置">⚙</button>
    </div>
  </header>

  {#if showDownloads}
    <div class="dl-backdrop" onclick={() => (showDownloads = false)}></div>
    <div class="dl-panel">
      <div class="dl-head">
        <span class="dl-title">下载</span>
        {#if hasFinished}
          <button class="link-btn" onclick={clearFinished}>清除已完成</button>
        {/if}
      </div>
      <div class="dl-list">
        {#if downloadTasks.length === 0}
          <div class="dl-empty">暂无下载</div>
        {/if}
        {#each downloadTasks as t (t.key)}
          <div class="dl-item">
            {#if t.running}
              <div class="dl-row">
                <span class="dl-name" title={t.name}>{t.name}</span>
                <button class="icon-btn tiny" title="取消" onclick={() => cancelTask(t.key)}>×</button>
              </div>
              <div class="dl-bar"><span class="dl-fill" style="width:{t.pct}%"></span></div>
              <div class="dl-meta">{Math.round(t.pct)}% · {fmtSpeed(t.speed)}</div>
            {:else}
              <div class="dl-row">
                <span class="dl-name" title={t.name}>{t.name}</span>
                <span class="dl-state" class:bad={t.hashOk === false}>
                  {t.hashOk === false ? '校验失败' : t.hashOk === true ? '校验通过' : '已完成'}
                </span>
              </div>
              <div class="dl-actions">
                <button class="link-btn" onclick={() => openFile(t.path)}>打开文件</button>
                <button class="link-btn" onclick={() => revealDownloaded(t.path)}>打开文件夹</button>
              </div>
            {/if}
          </div>
        {/each}
      </div>
    </div>
  {/if}

  <main class="content">
    <section class="adder">
      <input
        class="input"
        bind:value={newRepo}
        placeholder="添加仓库：owner/repo 或 GitHub 链接"
        onkeydown={(e) => e.key === 'Enter' && addAndCheck()}
        spellcheck="false"
      />
      <button class="btn" onclick={addAndCheck} disabled={adding || !newRepo.trim()}>
        {adding ? '添加中…' : '添加'}
      </button>
    </section>

    {#if globalError}
      <div class="alert">{globalError}</div>
    {/if}

    {#if apps.length === 0}
      <section class="card empty">
        <h1>还没有跟踪任何软件</h1>
        <p>在上面填一个 GitHub 仓库，UpDock 会拉取它的最新 Release，按架构和安装包类型挑出该下的那个文件。</p>
        <p class="tip">可以先试 <code>livrasand/Updainium</code>、<code>sharkdp/fd</code> 或 <code>BurntSushi/ripgrep</code>。</p>
      </section>
    {:else}
      <div class="list-head">
        <span class="list-title">{apps.length} 个软件</span>
        <button class="btn small ghost" onclick={checkAll} disabled={checkingAll}>
          {checkingAll ? '检查中…' : '全部检查'}
        </button>
      </div>

      <div class="list">
        {#each apps as app (app.id)}
          {@const r = results[app.id]}
          {@const d = downloads[app.id]}
          {@const open = expandedId === app.id}
          <section class="app-card" class:open>
            <div class="app-row" role="button" tabindex="0" onclick={() => toggle(app.id)}>
              <div class="app-main">
                <div class="app-title">
                  <span class="app-name">{app.display_name}</span>
                  {#if r}
                    <span class="ver-badge">{r.release.tag}</span>
                  {:else if app.last_tag}
                    <span class="ver-badge cached" title="上次检查的结果">{app.last_tag}</span>
                  {/if}
                  {#if r && newerMap[app.id] === true}
                    <span class="badge-upd">可更新</span>
                  {:else if r && newerMap[app.id] === false}
                    <span class="badge-ok">已是最新</span>
                  {:else if r}
                    <span class="badge-unknown">版本未知</span>
                  {/if}
                </div>
                <div class="app-meta">
                  <code>{app.repo}</code>
                  <span class="dot">·</span>
                  <span>已装 {app.installed_version ?? '未知'}</span>
                </div>
              </div>
              <div class="app-actions">
                {#if r?.release.notes}
                  <button
                    class="btn small ghost"
                    title="查看更新日志"
                    onclick={(e) => {
                      e.stopPropagation();
                      notesApp = app;
                    }}>日志</button
                  >
                {/if}
                <button
                  class="btn small ghost"
                  title="在浏览器中打开 GitHub 仓库"
                  onclick={(e) => {
                    e.stopPropagation();
                    openRepo(app);
                  }}>仓库</button
                >
                <button
                  class="btn small ghost"
                  title="选择历史版本"
                  onclick={(e) => {
                    e.stopPropagation();
                    openVersions(app);
                  }}>版本</button
                >
                <button
                  class="btn small ghost"
                  onclick={(e) => {
                    e.stopPropagation();
                    checkOne(app.id);
                  }}
                  disabled={!!loadingIds[app.id]}
                >
                  {loadingIds[app.id] ? '检查中…' : '检查'}
                </button>
                <button
                  class="icon-btn"
                  title="移除"
                  onclick={(e) => {
                    e.stopPropagation();
                    removeOne(app.id);
                  }}>×</button
                >
              </div>
            </div>

            {#if open}
              <div class="app-body">
                {#if !r}
                  <p class="hint">
                    {#if loadingIds[app.id]}
                      正在拉取最新 Release…
                    {:else if app.last_tag}
                      上次检查到 {app.last_tag}，点「检查」刷新。
                    {:else}
                      还没检查过，点右上角「检查」。
                    {/if}
                  </p>
                {:else}
                  <div class="compare">
                    <span class="cmp-item">
                      <span class="cmp-label">已装</span>
                      <input
                        class="ver-input"
                        value={app.installed_version ?? ''}
                        placeholder="未知"
                        title="可直接修改，回车或失焦保存"
                        onchange={(e) => saveVersion(app.id, e.currentTarget.value)}
                      />
                    </span>
                    <span class="arrow">→</span>
                    <span class="cmp-item">
                      <span class="cmp-label">最新</span>
                      <span class="cmp-value strong">{r.release.tag}</span>
                    </span>
                    <span class="cmp-date">发布 {fmtDate(r.release.published_at)}</span>
                  </div>

                  {#if r.picked}
                    <div class="picked">
                      <span class="picked-label">推荐资产</span>
                      <span class="picked-name">{r.picked.name}</span>
                      <span class="picked-size">{fmtSize(r.picked.size)}</span>
                      {#if r.expected_sha256}
                        <span class="sum ok">有校验值</span>
                      {:else}
                        <span class="sum">无 SHA256SUMS</span>
                      {/if}
                      <span class="picked-actions">
                        {#if downloads[app.id]}
                          <button class="btn small" onclick={() => openFile(downloads[app.id].path)}
                            >打开文件</button
                          >
                          <button
                            class="btn small ghost"
                            onclick={() => revealDownloaded(downloads[app.id].path)}>打开文件夹</button
                          >
                        {:else}
                          <button
                            class="btn small"
                            onclick={() => downloadPicked(app.id, false)}
                            disabled={!!progressMap[`picked:${app.id}`]}
                          >
                            {progressMap[`picked:${app.id}`] ? '下载中…' : '下载'}
                          </button>
                          <button
                            class="btn small ghost"
                            onclick={() => downloadPicked(app.id, true)}
                            disabled={!!progressMap[`picked:${app.id}`]}
                          >{canRun(r.picked.name) ? '下载并打开' : '下载并定位'}</button
                          >
                        {/if}
                      </span>
                    </div>

                    {#if progressMap[`picked:${app.id}`]}
                      <div class="progress">
                        <div class="bar">
                          <div class="fill" style="width:{pctOf(`picked:${app.id}`)}%"></div>
                        </div>
                        <div class="progress-meta">
                          <span>
                            {fmtSize(progressMap[`picked:${app.id}`].received)} / {progressMap[
                              `picked:${app.id}`
                            ].total
                              ? fmtSize(progressMap[`picked:${app.id}`].total)
                              : '未知'}
                          </span>
                          <span class="progress-right">
                            <span>{fmtSpeed(progressMap[`picked:${app.id}`].speed)}</span>
                            <button
                              class="link-btn"
                              onclick={() => cancelTask(`picked:${app.id}`)}>取消</button
                            >
                          </span>
                        </div>
                      </div>
                    {/if}

                    {#if d}
                      <div class="done" class:bad={d.hash_ok === false}>
                        <div class="done-title">
                          {#if d.hash_ok === false}
                            哈希不匹配，已阻止继续
                          {:else if actions[app.id] === 'reveal'}
                            已下载，已在文件夹中选中
                          {:else if actions[app.id] === 'run'}
                            已启动安装程序
                          {:else if d.hash_ok === true}
                            下载完成，校验通过
                          {:else}
                            下载完成，未提供校验值
                          {/if}
                        </div>
                        <code class="done-path">{d.path}</code>
                        <div class="done-hash">SHA256 {d.sha256}</div>
                      </div>
                    {/if}
                  {:else}
                    <div class="alert subtle">这个 Release 里没找到像安装包的文件</div>
                  {/if}

                  <div class="assets">
                    <div class="assets-head">
                      <span class="assets-title">
                        资产 {assetsFor(r).length} / {r.release.assets.length}
                      </span>
                      <div class="filters">
                        {#each ['全部', 'Windows', 'macOS', 'Linux', '压缩包', '其他'] as f}
                          <button
                            class="chip tiny"
                            class:active={assetFilter === f}
                            onclick={() => (assetFilter = f)}>{f}</button
                          >
                        {/each}
                      </div>
                    </div>

                    {#each assetsFor(r) as a (a.id)}
                      {@const akey = `asset:${app.id}:${a.id}`}
                      <div class="asset" class:is-picked={r.picked?.id === a.id}>
                        {#if assetResults[akey]}
                          <button
                            class="asset-name as-link"
                            title={assetResults[akey].path}
                            onclick={() => openFile(assetResults[akey].path)}>{a.name}</button
                          >
                        {:else}
                          <span class="asset-name">{a.name}</span>
                        {/if}
                        <span class="platform">{platformOf(a.name)}</span>
                        <span class="asset-size">{fmtSize(a.size)}</span>
                        {#if progressMap[akey]}
                          <span class="mini" title="下载中">
                            <span class="mini-bar">
                              <span class="mini-fill" style="width:{pctOf(akey)}%"></span>
                            </span>
                            <span class="mini-pct">{Math.round(pctOf(akey))}%</span>
                            <button
                              class="icon-btn tiny"
                              title="取消下载"
                              onclick={() => cancelTask(akey)}>×</button
                            >
                          </span>
                        {:else if assetResults[akey]}
                          <button
                            class="btn mini ghost"
                            title="在文件夹中定位"
                            onclick={() => revealDownloaded(assetResults[akey].path)}
                            >打开文件夹</button
                          >
                        {:else}
                          <button class="btn mini" onclick={() => downloadListAsset(app.id, a)}
                            >下载</button
                          >
                        {/if}
                      </div>
                    {/each}
                  </div>
                {/if}
              </div>
            {/if}
          </section>
        {/each}
      </div>
    {/if}

    <footer class="status">
      <span class="ver">v{version}</span>
      <span class="sep">·</span>
      <span class:ok={bridge === 'ok'} class:fail={bridge === 'fail'}>
        {bridge === 'ok' ? `IPC 正常 · ${rustc}` : bridge === 'fail' ? 'IPC 失败' : 'IPC 连接中…'}
      </span>
      {#if store}
        <span class="sep">·</span>
        <span>{store.app_count} 个应用</span>
        <span class="sep">·</span>
        <span class="path">{store.store_path}</span>
      {/if}
    </footer>
  </main>

  {#if showSettings}
    <div
      class="overlay"
      role="presentation"
      onclick={(e) => e.target === e.currentTarget && (showSettings = false)}
    >
      <div class="panel settings-panel">
        <div class="panel-head">
          <h2>设置</h2>
          <button class="icon-btn" onclick={() => (showSettings = false)} title="关闭">×</button>
        </div>

        <div class="panel-body">
          <section class="group">
            <div class="group-title">镜像节点</div>

            <div class="node-list">
              <div class="node" class:active={mirrorDraft === ''} onclick={() => selectNode('')}>
                <span class="node-check">{mirrorDraft === '' ? '✓' : ''}</span>
                <span class="node-name">直连 GitHub</span>
                <span class="node-speed">{speedText('')}</span>
                <button
                  class="node-test"
                  onclick={(e) => {
                    e.stopPropagation();
                    testOne('');
                  }}
                  disabled={!!testing['']}
                  >{testing[''] ? '测试中' : '测速'}</button
                >
              </div>

              {#each mirrors as n (n.prefix)}
                <div
                  class="node"
                  class:active={mirrorDraft === n.prefix}
                  onclick={() => selectNode(n.prefix)}
                >
                  <span class="node-check">{mirrorDraft === n.prefix ? '✓' : ''}</span>
                  <span class="node-name" title={n.prefix}>{n.name}</span>
                  <span class="node-speed">{speedText(n.prefix)}</span>
                  <button
                    class="node-test"
                    onclick={(e) => {
                      e.stopPropagation();
                      testOne(n.prefix);
                    }}
                    disabled={!!testing[n.prefix]}
                    >{testing[n.prefix] ? '测试中' : '测速'}</button
                  >
                  <button
                    class="icon-btn"
                    title="删除"
                    onclick={(e) => {
                      e.stopPropagation();
                      removeNode(n.prefix);
                    }}>×</button
                  >
                </div>
              {/each}
            </div>

            <div class="node-add">
              <input class="input" bind:value={newNodeName} placeholder="名称（可空）" spellcheck="false" />
              <input class="input" bind:value={newNodePrefix} placeholder="https://..." spellcheck="false" />
              <button class="btn small" onclick={addNode} disabled={!newNodePrefix.trim()}>添加</button>
            </div>

            <button class="btn small ghost full" onclick={testAll} disabled={testingAll}>
              {testingAll ? '测速中…' : '测速全部'}
            </button>
          </section>

          <section class="group">
            <div class="group-title">存储</div>

            <div class="field">
              <span class="field-label">下载目录</span>
              <div class="node-add">
                <input
                  class="input"
                  bind:value={dirDraft}
                  placeholder={paths?.download_dir ?? '留空使用系统下载文件夹'}
                  spellcheck="false"
                />
                <button
                  class="btn small ghost"
                  onclick={() => openFolder(dirDraft.trim() || paths?.download_dir || '')}>打开</button
                >
              </div>
            </div>

            <div class="field">
              <span class="field-label">数据目录</span>
              <div class="node-add">
                <input
                  class="input"
                  bind:value={dataDirDraft}
                  placeholder={paths?.default_data_dir ?? ''}
                  spellcheck="false"
                />
                <button
                  class="btn small ghost"
                  onclick={() => openFolder(dataDirDraft.trim() || paths?.data_dir || '')}>打开</button
                >
              </div>
            </div>
          </section>

          <section class="group">
            <div class="group-title">GitHub</div>

            <div class="field">
              <span class="field-label">
                Token
                {#if tokenSet}<span class="badge-ok">已设置</span>{/if}
              </span>
              <div class="node-add">
                <input
                  class="input"
                  bind:value={tokenDraft}
                  placeholder={tokenSet ? '已保存，留空保持不变' : 'ghp_...（匿名 60 次/小时，填后 5000）'}
                  spellcheck="false"
                />
                {#if tokenSet}
                  <button class="btn small ghost" onclick={clearToken}>清除</button>
                {/if}
              </div>
            </div>
          </section>
        </div>

        <div class="panel-foot">
          <span class="msg">{settingsMsg}</span>
          <button class="btn small" onclick={saveMirror} disabled={savingSettings}>
            {savingSettings ? '保存中…' : '保存'}
          </button>
        </div>
      </div>
    </div>
  {/if}

  {#if notesApp && results[notesApp.id]}
    <div
      class="overlay"
      role="presentation"
      onclick={(e) => e.target === e.currentTarget && (notesApp = null)}
    >
      <div class="panel notes-panel">
        <div class="panel-head">
          <h2>{notesApp.display_name} · {results[notesApp.id].release.tag}</h2>
          <button class="icon-btn" onclick={() => (notesApp = null)} title="关闭">×</button>
        </div>
        <pre class="notes"
          >{results[notesApp.id].release.notes || '（这个 Release 没有写更新说明）'}</pre
        >
      </div>
    </div>
  {/if}

  {#if versionsApp}
    <div
      class="overlay"
      role="presentation"
      onclick={(e) => e.target === e.currentTarget && (versionsApp = null)}
    >
      <div class="panel versions-panel">
        <div class="panel-head">
          <h2>{versionsApp.display_name} · 选择版本</h2>
          <button class="icon-btn" onclick={() => (versionsApp = null)} title="关闭">×</button>
        </div>

        {#if loadingVersions}
          <p class="hint">正在加载版本列表…</p>
        {:else if versions.length === 0}
          <p class="hint">没有拿到版本列表，可能这个仓库只发过一个版本。</p>
        {:else}
          <div class="version-list">
            {#each versions as v (v.tag)}
              <button
                class="version-row"
                onclick={() => pickVersion(v.tag)}
                disabled={pickingVersion !== null}
              >
                <span class="v-tag">{v.tag}</span>
                {#if v.prerelease}
                  <span class="badge">预发布</span>
                {/if}
                <span class="v-date">{fmtDate(v.published_at)}</span>
                <span class="v-assets">{v.assets.length} 个文件</span>
                {#if pickingVersion === v.tag}
                  <span class="v-loading">解析中…</span>
                {/if}
              </button>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .shell {
    display: flex;
    flex-direction: column;
    height: 100vh;
  }

  .topbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 20px;
    height: 52px;
    background: var(--surface);
    border-bottom: 1px solid var(--border-color);
    flex: none;
  }

  .brand {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }

  .logo {
    color: var(--accent);
    font-size: 18px;
  }

  .name {
    font-size: 16px;
    font-weight: 500;
    letter-spacing: 0.2px;
  }

  .tag {
    font-size: 12px;
    color: var(--muted);
  }

  .ver {
    font-size: 12px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }

  .top-actions {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .icon-btn {
    width: 26px;
    height: 26px;
    display: grid;
    place-items: center;
    font-size: 14px;
    line-height: 1;
    color: var(--muted);
    background: transparent;
    border: none;
    border-radius: 6px;
    cursor: pointer;
  }

  .icon-btn:hover {
    background: var(--bg);
    color: var(--text);
  }

  .content {
    flex: 1;
    overflow: auto;
    padding: 22px 24px;
    max-width: 860px;
    width: 100%;
    margin: 0 auto;
  }

  .adder {
    display: flex;
    gap: 8px;
    margin-bottom: 16px;
  }

  .input {
    flex: 1;
    height: 38px;
    padding: 0 12px;
    font: inherit;
    font-size: 13.5px;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border-color);
    border-radius: 8px;
    outline: none;
  }

  .input:focus {
    border-color: var(--accent);
  }

  .btn {
    height: 38px;
    padding: 0 20px;
    font: inherit;
    font-size: 13.5px;
    color: #fff;
    background: var(--accent);
    border: none;
    border-radius: 8px;
    cursor: pointer;
    flex: none;
  }

  .btn:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .btn.small {
    height: 28px;
    padding: 0 14px;
    font-size: 12.5px;
  }

  .btn.ghost {
    color: var(--text);
    background: var(--bg);
    border: 1px solid var(--border-color);
  }

  .btn.ghost:hover:not(:disabled) {
    border-color: var(--accent);
    color: var(--accent);
  }

  .card {
    background: var(--surface);
    border: 1px solid var(--border-color);
    border-radius: 12px;
    padding: 20px 22px;
  }

  .card.empty h1 {
    margin: 0 0 8px;
    font-size: 18px;
    font-weight: 500;
  }

  .card.empty p {
    margin: 0 0 10px;
    color: var(--muted);
    font-size: 13.5px;
    line-height: 1.65;
  }

  .card.empty .tip {
    margin: 0;
    font-size: 12.5px;
  }

  .list {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .list-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 8px;
  }

  .list-title {
    font-size: 12px;
    color: var(--muted);
  }

  .app-card {
    background: var(--surface);
    border: 1px solid var(--border-color);
    border-radius: 10px;
    overflow: hidden;
  }

  .app-card.open {
    border-color: #d9dEEA;
  }

  .app-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 12px 16px;
    cursor: pointer;
  }

  .app-row:hover {
    background: #fafbfe;
  }

  .app-main {
    min-width: 0;
  }

  .app-title {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 4px;
    flex-wrap: wrap;
  }

  .app-name {
    font-size: 14px;
    font-weight: 500;
    color: var(--text);
  }

  .ver-badge {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 11.5px;
    color: var(--accent);
    background: var(--bg);
    border-radius: 5px;
    padding: 1px 7px;
  }

  .ver-badge.cached {
    color: var(--muted);
    background: transparent;
    border: 1px dashed var(--border-color);
  }

  .badge-upd {
    font-size: 10.5px;
    color: var(--warn);
    background: var(--warn-bg);
    border-radius: 4px;
    padding: 1px 6px;
  }

  .app-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    color: var(--muted);
    flex-wrap: wrap;
  }

  .app-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }

  .app-body {
    border-top: 1px solid var(--border-color);
    padding: 16px;
    background: #fcfcfe;
  }

  .hint {
    margin: 0;
    font-size: 12.5px;
    color: var(--muted);
  }

  .compare {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 14px;
    flex-wrap: wrap;
  }

  .cmp-item {
    display: flex;
    align-items: baseline;
    gap: 6px;
  }

  .cmp-label {
    font-size: 11.5px;
    color: var(--muted);
  }

  .cmp-value {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 13px;
    color: var(--muted);
  }

  .cmp-value.strong {
    color: var(--accent);
    font-size: 15px;
  }

  .arrow {
    color: var(--border-color);
  }

  .cmp-date {
    font-size: 11.5px;
    color: var(--muted);
    margin-left: auto;
  }

  code {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 12px;
    color: var(--muted);
  }

  .dot {
    color: var(--border-color);
  }

  .picked {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    padding: 12px 14px;
    background: var(--ok-bg);
    border-radius: 8px;
    margin-bottom: 14px;
  }

  .picked-label {
    font-size: 12px;
    font-weight: 500;
    color: var(--ok);
  }

  .picked-name {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 12.5px;
    color: var(--text);
    word-break: break-all;
  }

  .picked-size {
    font-size: 12px;
    color: var(--muted);
  }

  .picked-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-left: auto;
    flex: none;
  }

  .sum {
    font-size: 11px;
    color: var(--muted);
  }

  .sum.ok {
    color: var(--ok);
  }

  .progress {
    margin: 0 0 14px;
  }

  .bar {
    height: 6px;
    background: var(--border-color);
    border-radius: 3px;
    overflow: hidden;
  }

  .fill {
    height: 100%;
    background: var(--accent);
    transition: width 0.2s linear;
  }

  .progress-meta {
    display: flex;
    justify-content: space-between;
    font-size: 11.5px;
    color: var(--muted);
    margin-top: 6px;
    font-variant-numeric: tabular-nums;
  }

  .done {
    margin-bottom: 14px;
    padding: 12px 14px;
    background: var(--ok-bg);
    border-radius: 8px;
    font-size: 12px;
  }

  .done.bad {
    background: var(--danger-bg);
  }

  .done-title {
    font-weight: 500;
    color: var(--ok);
    margin-bottom: 6px;
  }

  .done.bad .done-title {
    color: var(--danger);
  }

  .done-path {
    display: block;
    word-break: break-all;
    margin-bottom: 4px;
  }

  .done-hash {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 10.5px;
    color: var(--muted);
    word-break: break-all;
  }

  .assets-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 8px;
    flex-wrap: wrap;
  }

  .assets-title {
    font-size: 12px;
    font-weight: 500;
    color: var(--text);
  }

  .filters {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }

  .chip.tiny {
    font-size: 11px;
    padding: 2px 9px;
  }

  .chip.active {
    color: var(--accent);
    border-color: var(--accent);
    background: var(--ok-bg);
  }

  .asset {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 6px 10px;
    border-radius: 6px;
    font-size: 12.5px;
    color: var(--muted);
  }

  .asset.is-picked {
    background: var(--surface);
    color: var(--text);
  }

  .asset-name {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 12px;
    word-break: break-all;
    flex: 1;
    min-width: 0;
  }

  .asset-name.as-link {
    text-align: left;
    background: none;
    border: none;
    padding: 0;
    cursor: pointer;
    color: var(--text);
  }

  .asset-name.as-link:hover {
    color: var(--accent);
    text-decoration: underline;
  }

  .platform {
    font-size: 10.5px;
    color: var(--muted);
    background: var(--bg);
    border-radius: 4px;
    padding: 1px 6px;
    flex: none;
  }

  .btn.mini {
    height: 20px;
    padding: 0 8px;
    font-size: 10.5px;
    border-radius: 5px;
  }

  .icon-btn.tiny {
    width: 18px;
    height: 18px;
    font-size: 12px;
    border-radius: 4px;
    flex: none;
  }

  .link-btn {
    font: inherit;
    font-size: 11px;
    color: var(--muted);
    background: none;
    border: none;
    padding: 0 2px;
    cursor: pointer;
  }

  .link-btn:hover {
    color: var(--danger);
    text-decoration: underline;
  }

  .progress-right {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .mini {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
    width: 120px;
    justify-content: flex-end;
  }

  .mini-bar {
    flex: 1;
    height: 4px;
    background: var(--border-color);
    border-radius: 2px;
    overflow: hidden;
  }

  .mini-fill {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.2s linear;
  }

  .mini-pct {
    font-size: 10.5px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    width: 32px;
    text-align: right;
    flex: none;
  }

  .asset-size {
    flex: none;
    font-variant-numeric: tabular-nums;
  }

  .alert {
    padding: 10px 14px;
    margin-bottom: 14px;
    font-size: 12.5px;
    color: var(--danger);
    background: var(--danger-bg);
    border-radius: 8px;
    line-height: 1.6;
  }

  .alert.subtle {
    color: var(--warn);
    background: var(--warn-bg);
  }

  .status {
    margin-top: 18px;
    font-size: 11.5px;
    color: var(--muted);
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .status .ver {
    font-size: inherit;
  }

  .status .ok {
    color: var(--ok);
  }

  .status .fail {
    color: var(--danger);
  }

  .status .sep {
    color: var(--border-color);
  }

  .status .path {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 11px;
    word-break: break-all;
  }

  .overlay {
    position: fixed;
    inset: 0;
    background: rgba(20, 24, 33, 0.28);
    display: grid;
    place-items: center;
    z-index: 20;
  }

  .dl-btn {
    position: relative;
  }

  .dl-btn.active {
    color: var(--accent);
  }

  .dl-badge {
    position: absolute;
    top: -3px;
    right: -3px;
    min-width: 14px;
    height: 14px;
    padding: 0 3px;
    border-radius: 7px;
    background: var(--accent);
    color: #fff;
    font-size: 9px;
    line-height: 14px;
    text-align: center;
  }

  .dl-backdrop {
    position: fixed;
    inset: 0;
    z-index: 40;
  }

  .dl-panel {
    position: fixed;
    top: 56px;
    right: 20px;
    width: 380px;
    max-width: calc(100vw - 40px);
    max-height: 70vh;
    overflow: auto;
    background: var(--surface);
    border: 1px solid var(--border-color);
    border-radius: 10px;
    box-shadow: 0 12px 32px rgba(20, 24, 33, 0.16);
    z-index: 50;
    padding: 10px 0 6px;
  }

  .dl-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 14px 8px;
    border-bottom: 1px solid var(--border-color);
  }

  .dl-title {
    font-size: 13px;
    font-weight: 600;
  }

  .dl-list {
    padding: 4px 0;
  }

  .dl-empty {
    padding: 26px 14px;
    text-align: center;
    font-size: 12px;
    color: var(--muted);
  }

  .dl-item {
    padding: 8px 14px;
    border-bottom: 1px solid var(--border-color);
  }

  .dl-item:last-child {
    border-bottom: none;
  }

  .dl-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .dl-name {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .dl-state {
    font-size: 11px;
    color: var(--ok);
    flex: none;
  }

  .dl-state.bad {
    color: var(--danger);
  }

  .dl-bar {
    height: 4px;
    margin: 6px 0 4px;
    background: var(--bg);
    border-radius: 2px;
    overflow: hidden;
  }

  .dl-fill {
    display: block;
    height: 100%;
    background: var(--accent);
    border-radius: 2px;
    transition: width 0.25s;
  }

  .dl-meta {
    font-size: 11px;
    color: var(--muted);
  }

  .dl-actions {
    display: flex;
    gap: 10px;
    margin-top: 6px;
  }

  .panel {
    width: 520px;
    max-width: calc(100vw - 48px);
    background: var(--surface);
    border-radius: 12px;
    padding: 20px 22px;
    box-shadow: 0 12px 32px rgba(20, 24, 33, 0.16);
  }

  .settings-panel {
    width: 560px;
    max-height: 86vh;
    padding: 0;
    display: flex;
    flex-direction: column;
  }

  .settings-panel .panel-head {
    padding: 16px 20px 12px;
    margin-bottom: 0;
    border-bottom: 1px solid var(--border-color);
  }

  .panel-body {
    flex: 1;
    overflow: auto;
    padding: 2px 20px 6px;
  }

  .group {
    padding: 14px 0;
    border-bottom: 1px solid var(--border-color);
  }

  .group:last-child {
    border-bottom: none;
  }

  .group-title {
    font-size: 11px;
    color: var(--muted);
    letter-spacing: 0.6px;
    margin-bottom: 10px;
  }

  .settings-panel .panel-foot {
    padding: 12px 20px;
    margin: 0;
    border-top: 1px solid var(--border-color);
  }

  .panel-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 10px;
  }

  .panel-head h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 500;
  }

  .panel-desc {
    margin: 0 0 12px;
    font-size: 12.5px;
    color: var(--muted);
    line-height: 1.7;
  }

  .presets {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    margin: 6px 0 12px;
  }

  .field {
    display: block;
    margin-bottom: 10px;
  }

  /* 不在 flex 容器里的输入框要显式撑满，否则只有浏览器默认宽度 */
  .field > .input {
    display: block;
    width: 100%;
  }

  .field-label {
    display: block;
    font-size: 11.5px;
    color: var(--muted);
    margin-bottom: 5px;
  }

  .field-hint {
    display: block;
    margin-top: 5px;
    font-size: 11px;
    color: var(--muted);
    line-height: 1.6;
  }

  .node-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 10px;
    max-height: 220px;
    overflow: auto;
  }

  .node {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border: 1px solid var(--border-color);
    border-radius: 8px;
    font-size: 12px;
    cursor: pointer;
  }

  .node:hover {
    background: #fafbfe;
  }

  .node-check {
    width: 12px;
    font-size: 11px;
    color: var(--accent);
    flex: none;
    text-align: center;
  }

  .node-test {
    font: inherit;
    font-size: 11px;
    color: var(--muted);
    background: none;
    border: none;
    padding: 2px 4px;
    cursor: pointer;
    flex: none;
  }

  .node-test:hover:not(:disabled) {
    color: var(--accent);
  }

  .node-test:disabled {
    color: var(--border-color);
    cursor: default;
  }

  .node.active {
    border-color: var(--accent);
    background: var(--ok-bg);
  }

  .node-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text);
  }

  .node-speed {
    font-size: 11px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    flex: none;
    width: 66px;
    text-align: right;
  }

  .node-add {
    display: flex;
    gap: 6px;
    margin-bottom: 8px;
  }

  .node-add .input {
    flex: 1;
    height: 32px;
    font-size: 12.5px;
  }

  .btn.small.full {
    width: 100%;
  }

  .ver-input {
    width: 100px;
    height: 26px;
    padding: 0 8px;
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 12px;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border-color);
    border-radius: 6px;
    outline: none;
  }

  .ver-input:focus {
    border-color: var(--accent);
  }

  .badge-ok {
    font-size: 10.5px;
    color: var(--ok);
    background: var(--ok-bg);
    border-radius: 4px;
    padding: 1px 6px;
  }

  .badge-unknown {
    font-size: 10.5px;
    color: var(--muted);
    background: var(--bg);
    border-radius: 4px;
    padding: 1px 6px;
  }

  .notes-panel {
    width: 680px;
  }

  .notes {
    margin: 0;
    max-height: 58vh;
    overflow: auto;
    padding: 12px 14px;
    background: var(--bg);
    border-radius: 8px;
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 12px;
    line-height: 1.7;
    color: var(--text);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .versions-panel {
    width: 560px;
  }

  .version-list {
    max-height: 56vh;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .version-row {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 9px 12px;
    font: inherit;
    text-align: left;
    color: var(--text);
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    cursor: pointer;
  }

  .version-row:hover:not(:disabled) {
    background: var(--bg);
    border-color: var(--border-color);
  }

  .version-row:disabled {
    cursor: default;
    opacity: 0.7;
  }

  .v-tag {
    font-family: 'Cascadia Mono', Consolas, monospace;
    font-size: 12.5px;
    color: var(--accent);
    flex: none;
  }

  .v-date {
    font-size: 11.5px;
    color: var(--muted);
  }

  .v-assets {
    font-size: 11.5px;
    color: var(--muted);
  }

  .v-loading {
    margin-left: auto;
    font-size: 11.5px;
    color: var(--accent);
  }

  .badge {
    font-size: 10.5px;
    color: var(--warn);
    background: var(--warn-bg);
    border-radius: 4px;
    padding: 1px 6px;
  }

  .chip {
    font: inherit;
    font-size: 12px;
    color: var(--muted);
    background: var(--bg);
    border: 1px solid var(--border-color);
    border-radius: 999px;
    padding: 4px 12px;
    cursor: pointer;
  }

  .chip:hover {
    color: var(--text);
    border-color: var(--accent);
  }

  .panel-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .msg {
    font-size: 12px;
    color: var(--ok);
  }
</style>
