<script lang="ts">
  type MirrorNode = { name: string; prefix: string };
  type PathsInfo = {
    data_dir: string;
    default_data_dir: string;
    custom_data_dir: boolean;
    download_dir: string;
  };

  let {
    mirrors,
    mirrorDraft = $bindable(),
    tokenDraft = $bindable(),
    tokenSet,
    dirDraft = $bindable(),
    dataDirDraft = $bindable(),
    newNodeName = $bindable(),
    newNodePrefix = $bindable(),
    paths,
    settingsMsg,
    savingSettings,
    testing,
    testingAll,
    speeds,
    theme,
    onClose,
    onSave,
    onAddNode,
    onRemoveNode,
    onTestOne,
    onTestAll,
    onSelectNode,
    onClearToken,
    onOpenFolder,
    onSetTheme
  }: {
    mirrors: MirrorNode[];
    mirrorDraft: string;
    tokenDraft: string;
    tokenSet: boolean;
    dirDraft: string;
    dataDirDraft: string;
    newNodeName: string;
    newNodePrefix: string;
    paths: PathsInfo | null;
    settingsMsg: string;
    savingSettings: boolean;
    testing: Record<string, boolean>;
    testingAll: boolean;
    speeds: Record<string, number>;
    theme: string;
    onClose: () => void;
    onSave: () => void;
    onAddNode: () => void;
    onRemoveNode: (prefix: string) => void;
    onTestOne: (prefix: string) => void;
    onTestAll: () => void;
    onSelectNode: (prefix: string) => void;
    onClearToken: () => void;
    onOpenFolder: (path: string) => void;
    onSetTheme: (v: string) => void;
  } = $props();

  function speedText(prefix: string): string {
    const v = speeds[prefix];
    if (v === undefined) return '—';
    if (v < 0) return '失败';
    if (v >= 1024 * 1024) return `${(v / 1024 / 1024).toFixed(1)} MB/s`;
    return `${Math.round(v / 1024)} KB/s`;
  }
</script>


    <div
      class="overlay"
      role="presentation"
      onclick={(e) => e.target === e.currentTarget && onClose()}
    >
      <div class="panel settings-panel">
        <div class="panel-head">
          <h2>设置</h2>
          <button class="icon-btn" onclick={() => onClose()} title="关闭">×</button>
        </div>

        <div class="panel-body">
          <section class="group">
            <div class="group-title">镜像节点</div>

            <div class="node-list">
              <div class="node" class:active={mirrorDraft === ''} onclick={() => onSelectNode('')}>
                <span class="node-check">{mirrorDraft === '' ? '✓' : ''}</span>
                <span class="node-name">直连 GitHub</span>
                <span class="node-speed">{speedText('')}</span>
                <button
                  class="node-test"
                  onclick={(e) => {
                    e.stopPropagation();
                    onTestOne('');
                  }}
                  disabled={!!testing['']}
                  >{testing[''] ? '测试中' : '测速'}</button
                >
              </div>

              {#each mirrors as n (n.prefix)}
                <div
                  class="node"
                  class:active={mirrorDraft === n.prefix}
                  onclick={() => onSelectNode(n.prefix)}
                >
                  <span class="node-check">{mirrorDraft === n.prefix ? '✓' : ''}</span>
                  <span class="node-name" title={n.prefix}>{n.name}</span>
                  <span class="node-speed">{speedText(n.prefix)}</span>
                  <button
                    class="node-test"
                    onclick={(e) => {
                      e.stopPropagation();
                      onTestOne(n.prefix);
                    }}
                    disabled={!!testing[n.prefix]}
                    >{testing[n.prefix] ? '测试中' : '测速'}</button
                  >
                  <button
                    class="icon-btn"
                    title="删除"
                    onclick={(e) => {
                      e.stopPropagation();
                      onRemoveNode(n.prefix);
                    }}>×</button
                  >
                </div>
              {/each}
            </div>

            <div class="node-add">
              <input class="input" bind:value={newNodeName} placeholder="名称（可空）" spellcheck="false" />
              <input class="input" bind:value={newNodePrefix} placeholder="https://..." spellcheck="false" />
              <button class="btn small" onclick={onAddNode} disabled={!newNodePrefix.trim()}>添加</button>
            </div>

            <button class="btn small ghost full" onclick={onTestAll} disabled={testingAll}>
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
                  onclick={() => onOpenFolder(dirDraft.trim() || paths?.download_dir || '')}>打开</button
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
                  onclick={() => onOpenFolder(dataDirDraft.trim() || paths?.data_dir || '')}>打开</button
                >
              </div>
            </div>
          </section>

          <section class="group">
            <div class="group-title">外观</div>
            <div class="field">
              <span class="field-label">主题</span>
              <select
                class="input"
                value={theme}
                onchange={(e) => onSetTheme(e.currentTarget.value)}
              >
                <option value="auto">跟随系统</option>
                <option value="light">浅色</option>
                <option value="dark">深色</option>
              </select>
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
                  <button class="btn small ghost" onclick={onClearToken}>清除</button>
                {/if}
              </div>
            </div>
          </section>
        </div>

        <div class="panel-foot">
          <span class="msg">{settingsMsg}</span>
          <button class="btn small" onclick={onSave} disabled={savingSettings}>
            {savingSettings ? '保存中…' : '保存'}
          </button>
        </div>
      </div>
    </div>

