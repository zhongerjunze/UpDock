<script lang="ts">
  type DTask = {
    key: string;
    name: string;
    running: boolean;
    pct: number;
    speed: number;
    path: string;
    hashOk: boolean | null;
  };

  let {
    tasks,
    hasFinished,
    onCancel,
    onOpenFile,
    onReveal,
    onClear,
    onClose
  }: {
    tasks: DTask[];
    hasFinished: boolean;
    onCancel: (key: string) => void;
    onOpenFile: (path: string) => void;
    onReveal: (path: string) => void;
    onClear: () => void;
    onClose: () => void;
  } = $props();

  function fmtSpeed(bps: number): string {
    if (!bps) return '—';
    return bps >= 1024 * 1024
      ? `${(bps / 1024 / 1024).toFixed(1)} MB/s`
      : `${Math.round(bps / 1024)} KB/s`;
  }
</script>

<div class="dl-backdrop" onclick={onClose} role="presentation"></div>
<div class="dl-panel">
  <div class="dl-head">
    <span class="dl-title">下载</span>
    {#if hasFinished}
      <button class="link-btn" onclick={onClear}>清除已完成</button>
    {/if}
  </div>
  <div class="dl-list">
    {#if tasks.length === 0}
      <div class="dl-empty">暂无下载</div>
    {/if}
    {#each tasks as t (t.key)}
      <div class="dl-item">
        {#if t.running}
          <div class="dl-row">
            <span class="dl-name" title={t.name}>{t.name}</span>
            <button class="icon-btn tiny" title="取消" onclick={() => onCancel(t.key)}>×</button>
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
            <button class="link-btn" onclick={() => onOpenFile(t.path)}>打开文件</button>
            <button class="link-btn" onclick={() => onReveal(t.path)}>打开文件夹</button>
          </div>
        {/if}
      </div>
    {/each}
  </div>
</div>

<style>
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
</style>
