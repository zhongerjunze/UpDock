<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';
  import DownloadsPanel from './DownloadsPanel.svelte';
  import SettingsPanel from './SettingsPanel.svelte';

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
    skip_version: string | null;
    ignored_until: string | null;
  };

  type DownloadRecord = {
    key: string;
    name: string;
    path: string;
    hash_ok: boolean | null;
    time: number;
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
  let searchQuery = $state('');
  let sortMode = $state<'default' | 'update'>('default');
  let theme = $state<'auto' | 'light' | 'dark'>('auto');
  let historyNames = $state<Record<string, string>>({});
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

  function applyTheme() {
    const dark =
      theme === 'dark' ||
      (theme === 'auto' && window.matchMedia('(prefers-color-scheme: dark)').matches);
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  }

  function setTheme(v: string) {
    theme = v === 'dark' || v === 'light' ? v : 'auto';
    try {
      localStorage.setItem('updock-theme', theme);
    } catch {
      // 忽略存储失败
    }
    applyTheme();
  }

  onMount(async () => {
    try {
      const saved = localStorage.getItem('updock-theme');
      if (saved === 'dark' || saved === 'light' || saved === 'auto') theme = saved;
    } catch {
      // 忽略
    }
    applyTheme();
    window
      .matchMedia('(prefers-color-scheme: dark)')
      .addEventListener('change', applyTheme);

    try {
      const info = await invoke<{ version: string; rustc: string }>('app_info');
      version = info.version;
      rustc = info.rustc;
      bridge = 'ok';
      store = await invoke<StoreInfo>('store_summary');
      apps = await invoke<TrackedApp[]>('list_apps');

      // 恢复上次的下载记录（文件还在磁盘上）
      const hist = await invoke<DownloadRecord[]>('load_download_history');
      if (hist.length) {
        const ar = { ...assetResults };
        const dl = { ...downloads };
        const names: Record<string, string> = {};
        for (const h of hist) {
          names[h.key] = h.name;
          const res: DownloadResult = { path: h.path, sha256: '', bytes: 0, hash_ok: h.hash_ok };
          if (h.key.startsWith('asset:')) ar[h.key] = res;
          else if (h.key.startsWith('picked:')) dl[h.key.slice('picked:'.length)] = res;
        }
        assetResults = ar;
        downloads = dl;
        historyNames = names;
      }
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
      persistHistory();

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
      persistHistory();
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

  /// 应用列表：搜索过滤 + 可更新优先排序
  let visibleApps = $derived.by(() => {
    let list = apps;
    const q = searchQuery.trim().toLowerCase();
    if (q) {
      list = list.filter(
        (a) => a.display_name.toLowerCase().includes(q) || a.repo.toLowerCase().includes(q)
      );
    }
    if (sortMode === 'update') {
      list = [...list].sort(
        (a, b) => (newerMap[b.id] === true ? 1 : 0) - (newerMap[a.id] === true ? 1 : 0)
      );
    }
    return list;
  });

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
        name: historyNames[key] ?? taskName(key),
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
        name: historyNames[`picked:${appId}`] ?? taskName(`picked:${appId}`),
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
    historyNames = {};
    persistHistory();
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

  function isSkipped(app: TrackedApp, r?: CheckResult): boolean {
    return !!r && !!app.skip_version && app.skip_version === r.release.tag;
  }

  function isIgnored(app: TrackedApp): boolean {
    if (!app.ignored_until) return false;
    const t = new Date(app.ignored_until).getTime();
    return !Number.isNaN(t) && t > Date.now();
  }

  async function setOption(appId: string, key: string, value: string | null) {
    try {
      await invoke('set_app_option', { appId, key, value });
      await refresh();
    } catch (e) {
      globalError = String(e);
    }
  }

  function toggleSkip(app: TrackedApp, r?: CheckResult) {
    if (!r) return;
    const same = app.skip_version === r.release.tag;
    setOption(app.id, 'skip_version', same ? null : r.release.tag);
  }

  function ignoreDays(app: TrackedApp, days: number) {
    if (isIgnored(app)) {
      setOption(app.id, 'ignored_until', null);
      return;
    }
    const d = new Date(Date.now() + days * 24 * 3600 * 1000);
    const iso = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
    setOption(app.id, 'ignored_until', iso);
  }

  /// 把当前已完成记录写回 downloads.json
  function persistHistory() {
    const recs: DownloadRecord[] = [];
    const now = Date.now();
    for (const [key, res] of Object.entries(assetResults)) {
      recs.push({
        key,
        name: historyNames[key] ?? taskName(key),
        path: res.path,
        hash_ok: res.hash_ok,
        time: now
      });
    }
    for (const [appId, res] of Object.entries(downloads)) {
      const key = `picked:${appId}`;
      recs.push({
        key,
        name: historyNames[key] ?? taskName(key),
        path: res.path,
        hash_ok: res.hash_ok,
        time: now
      });
    }
    invoke('save_download_history', { records: recs }).catch(() => {});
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
      const mp = mirrorDraft.trim();
      if (mp && !/^https?:\/\//i.test(mp)) {
        settingsMsg = '镜像前缀需要以 http:// 或 https:// 开头';
        return;
      }

      const view = await invoke<SettingsView>('load_settings');
      view.mirror_prefix = mp;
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
    <DownloadsPanel
      tasks={downloadTasks}
      {hasFinished}
      onCancel={cancelTask}
      onOpenFile={openFile}
      onReveal={revealDownloaded}
      onClear={clearFinished}
      onClose={() => (showDownloads = false)}
    />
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
        <div class="list-tools">
          <input
            class="input search"
            bind:value={searchQuery}
            placeholder="搜索名称或仓库"
            spellcheck="false"
          />
          <select class="input sort" bind:value={sortMode}>
            <option value="default">默认排序</option>
            <option value="update">可更新优先</option>
          </select>
          <button class="btn small ghost" onclick={checkAll} disabled={checkingAll}>
            {checkingAll ? '检查中…' : '全部检查'}
          </button>
        </div>
      </div>

      {#if visibleApps.length === 0}
        <p class="hint">没有匹配的软件</p>
      {/if}

      <div class="list">
        {#each visibleApps as app (app.id)}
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
                  {#if r && newerMap[app.id] === true && !isSkipped(app, r) && !isIgnored(app)}
                    <span class="badge-upd">可更新</span>
                  {:else if r && isSkipped(app, r)}
                    <span class="badge-unknown">已跳过</span>
                  {:else if r && isIgnored(app)}
                    <span class="badge-unknown">已忽略</span>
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
                          {@const canOpen = canRun(r.picked.name)}
                          {@const openDefault = app.update_mode === 'download-open'}
                          {@const busy = !!progressMap[`picked:${app.id}`]}
                          <button
                            class="btn small"
                            onclick={() => downloadPicked(app.id, openDefault)}
                            disabled={busy}
                          >
                            {busy
                              ? '下载中…'
                              : openDefault
                                ? canOpen
                                  ? '下载并打开'
                                  : '下载并定位'
                                : '下载'}
                          </button>
                          <button
                            class="btn small ghost"
                            onclick={() => downloadPicked(app.id, !openDefault)}
                            disabled={busy}
                          >{openDefault ? '仅下载' : canOpen ? '下载并打开' : '下载并定位'}</button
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

                {#if r}
                  <div class="app-options">
                    <span class="opt-label">选项</span>
                    <button class="link-btn" onclick={() => toggleSkip(app, r)}>
                      {app.skip_version === r.release.tag ? '取消跳过' : '跳过此版本'}
                    </button>
                    <button class="link-btn" onclick={() => ignoreDays(app, 7)}>
                      {isIgnored(app) ? '取消忽略' : '忽略 7 天'}
                    </button>
                    <label class="opt-mode">
                      默认动作
                      <select
                        value={app.update_mode}
                        onchange={(e) => setOption(app.id, 'update_mode', e.currentTarget.value)}
                      >
                        <option value="download-only">仅下载</option>
                        <option value="download-open">下载并打开</option>
                      </select>
                    </label>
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
    <SettingsPanel
      bind:mirrorDraft
      bind:tokenDraft
      bind:dirDraft
      bind:dataDirDraft
      bind:newNodeName
      bind:newNodePrefix
      {mirrors}
      {tokenSet}
      {paths}
      {settingsMsg}
      {savingSettings}
      {testing}
      {testingAll}
      {speeds}
      {theme}
      onClose={() => (showSettings = false)}
      onSave={saveMirror}
      onAddNode={addNode}
      onRemoveNode={removeNode}
      onTestOne={testOne}
      onTestAll={testAll}
      onSelectNode={selectNode}
      onClearToken={clearToken}
      onOpenFolder={openFolder}
      onSetTheme={setTheme}
    />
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


