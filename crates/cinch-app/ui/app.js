/* Cinch — Desktop Archive Manager UI Controller */
(() => {
  'use strict';

  // ---------------- IPC Promise Bridge ----------------
  let nextReqId = 1;
  const pending = new Map();
  let busyCount = 0;

  window.__cinchResolve = (resp) => {
    const slot = pending.get(resp.id);
    if (!slot) return;
    pending.delete(resp.id);
    setBusy(-1);
    if (resp.ok) slot.resolve(resp.data);
    else slot.reject(new Error(resp.error || 'Unknown error'));
  };

  function setBusy(delta, label) {
    busyCount = Math.max(0, busyCount + delta);
    const pill = document.getElementById('pill-busy');
    const txt = document.getElementById('busy-text');
    if (busyCount > 0) {
      if (label) txt.textContent = label;
      pill.classList.remove('hidden');
    } else {
      pill.classList.add('hidden');
    }
  }

  function invoke(method, params = {}, busyLabel = null) {
    return new Promise((resolve, reject) => {
      const id = nextReqId++;
      pending.set(id, { resolve, reject });
      setBusy(1, busyLabel || method.replace(/_/g, ' '));
      window.ipc.postMessage(JSON.stringify({ id, method, params }));
    });
  }

  // ---------------- Live WinRAR-Style Progress Modal ----------------
  let activeProgOpId = null;
  let activeProgPaused = false;

  function fmtDur(ms) {
    if (ms == null) return '--:--';
    const sec = Math.max(0, Math.floor(ms / 1000));
    return String(Math.floor(sec / 60)).padStart(2, '0') + ':' + String(sec % 60).padStart(2, '0');
  }

  function showProgressModal(opId, title, subtitle) {
    activeProgOpId = opId;
    activeProgPaused = false;
    const assets = window.__CINCH_ASSETS__ || {};
    const root = document.getElementById('progress-root');
    root.innerHTML = `
      <div class="modal-card" style="width:560px">
        <div class="modal-head">
          <h3 class="modal-title">${esc(title)}</h3>
        </div>
        <div class="modal-body">
          <div class="prog-head">
            ${assets.icon ? `<img class="prog-logo" src="${assets.icon}" alt="Cinch" />` : ''}
            <div style="flex:1;min-width:0">
              <div style="font-weight:700;font-size:14px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${esc(title)}</div>
              <div style="font-size:12px;color:var(--text-muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${esc(subtitle)}</div>
            </div>
            <div class="prog-pct" id="pg-pct">0%</div>
          </div>
          <div style="display:flex;justify-content:space-between;font-size:12px;color:var(--text-muted);gap:8px">
            <span class="mono" id="pg-file" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1">Starting...</span>
            <span class="mono" id="pg-count">0 / 0</span>
          </div>
          <div class="prog-track"><div class="prog-fill" id="pg-bar"></div></div>
          <div class="prog-track thin"><div class="prog-fill teal" id="pg-fbar"></div></div>
          <div class="prog-stats">
            <div class="prog-stat"><div class="prog-stat-k">Elapsed</div><div class="prog-stat-v" id="pg-el">00:00</div></div>
            <div class="prog-stat"><div class="prog-stat-k">Remaining</div><div class="prog-stat-v" id="pg-eta">--:--</div></div>
            <div class="prog-stat"><div class="prog-stat-k">Processed</div><div class="prog-stat-v" id="pg-bytes">0 B</div></div>
            <div class="prog-stat"><div class="prog-stat-k">Speed</div><div class="prog-stat-v" id="pg-speed">-- MB/s</div></div>
          </div>
        </div>
        <div class="modal-foot">
          <button class="btn" id="pg-pause">Pause</button>
          <button class="btn danger" id="pg-cancel">Cancel</button>
        </div>
      </div>
    `;
    root.classList.remove('hidden');

    root.querySelector('#pg-pause').onclick = () => {
      activeProgPaused = !activeProgPaused;
      root.querySelector('#pg-pause').textContent = activeProgPaused ? 'Resume' : 'Pause';
      invoke('pause_op', { op_id: opId, paused: activeProgPaused }).catch(() => {});
    };
    root.querySelector('#pg-cancel').onclick = () => {
      invoke('cancel_op', { op_id: opId }).catch(() => {});
    };
  }

  function hideProgressModal() {
    activeProgOpId = null;
    const root = document.getElementById('progress-root');
    root.classList.add('hidden');
    root.innerHTML = '';
  }

  window.__cinchProgress = (ev) => {
    if (!activeProgOpId || ev.op_id !== activeProgOpId) return;
    const pctEl = document.getElementById('pg-pct');
    const bar = document.getElementById('pg-bar');
    const fbar = document.getElementById('pg-fbar');
    if (!pctEl || !bar) return;
    const pct = Math.round(ev.percent || 0);
    pctEl.textContent = pct + '%';
    bar.style.width = Math.min(100, Math.max(0, ev.percent || 0)).toFixed(1) + '%';
    fbar.style.width = Math.min(100, Math.max(0, ev.file_percent || 0)).toFixed(1) + '%';
    document.getElementById('pg-file').textContent = ev.current_file || (ev.paused ? 'Paused' : 'Working...');
    document.getElementById('pg-count').textContent = `${ev.files_done} / ${ev.total_files}`;
    document.getElementById('pg-el').textContent = fmtDur(ev.elapsed_ms);
    document.getElementById('pg-eta').textContent = fmtDur(ev.eta_ms);
    document.getElementById('pg-bytes').textContent = ev.total_bytes > 0
      ? `${fmtSize(ev.bytes_done)} / ${fmtSize(ev.total_bytes)}`
      : fmtSize(ev.bytes_done);
    const mbps = (ev.speed_bps || 0) / (1024 * 1024);
    document.getElementById('pg-speed').textContent = mbps >= 0.1
      ? mbps.toFixed(1) + ' MB/s'
      : ((ev.speed_bps || 0) / 1024).toFixed(0) + ' KB/s';
    if (ev.phase === 'done') {
      pctEl.classList.add('done');
      bar.classList.add('done');
      fbar.classList.add('done');
      pctEl.textContent = '100%';
      bar.style.width = '100%';
      fbar.style.width = '100%';
    }
  };

  async function invokeWithProgress(method, params, title, subtitle) {
    const opId = 'op_' + nextReqId + '_' + Date.now();
    showProgressModal(opId, title, subtitle);
    try {
      const res = await invoke(method, { ...params, op_id: opId }, title);
      await new Promise(r => setTimeout(r, 320));
      hideProgressModal();
      return res;
    } catch (err) {
      hideProgressModal();
      throw err;
    }
  }

  // ---------------- Application State ----------------
  const state = {
    version: '1.0.0',
    mode: 'disk', // 'disk' | 'archive'
    currentDir: 'C:\\',
    parentDir: null,
    archivePath: null,
    archiveSubpath: '',
    archiveMeta: null,
    entries: [],
    selected: new Set(),
    lastClickedIndex: -1,
    sortCol: 'name',
    sortAsc: true,
    filterText: '',
    history: [],
    historyIdx: -1,
    drives: [],
    treeExpanded: new Map(), // path -> children[]
    settings: {},
    profiles: [],
    favorites: [],
    passwords: [],
    logicalCores: 4,
    sfxReady: false,
    unrarReady: false,
  };

  // ---------------- Formatting & Icons ----------------
  function esc(s) {
    return String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function fmtSize(bytes) {
    if (bytes == null) return '';
    if (state.settings.exact_sizes) return Number(bytes).toLocaleString() + ' B';
    const b = Number(bytes);
    if (b < 1024) return b + ' B';
    if (b < 1024 * 1024) return (b / 1024).toFixed(1) + ' KB';
    if (b < 1024 * 1024 * 1024) return (b / (1024 * 1024)).toFixed(2) + ' MB';
    return (b / (1024 * 1024 * 1024)).toFixed(2) + ' GB';
  }

  function joinWinPath(dir, name) {
    if (!dir) return name;
    return dir.endsWith('\\') || dir.endsWith('/') ? dir + name : dir + '\\' + name;
  }

  function baseName(p) {
    const clean = String(p || '').replace(/[\\/]+$/, '');
    const idx = Math.max(clean.lastIndexOf('\\'), clean.lastIndexOf('/'));
    return idx >= 0 ? clean.slice(idx + 1) : clean;
  }

  function dirName(p) {
    const clean = String(p || '').replace(/[\\/]+$/, '');
    const idx = Math.max(clean.lastIndexOf('\\'), clean.lastIndexOf('/'));
    if (idx <= 2) return clean.slice(0, idx + 1);
    return idx >= 0 ? clean.slice(0, idx) : '.';
  }

  function stripExt(name) {
    const lower = name.toLowerCase();
    for (const dbl of ['.tar.gz', '.tar.bz2', '.tar.xz', '.tar.zst']) {
      if (lower.endsWith(dbl)) return name.slice(0, -dbl.length);
    }
    const i = name.lastIndexOf('.');
    return i > 0 ? name.slice(0, i) : name;
  }

  function toast(msg, kind = 'info') {
    const root = document.getElementById('toast-root');
    const el = document.createElement('div');
    el.className = 'toast ' + kind;
    el.textContent = msg;
    root.appendChild(el);
    setTimeout(() => { el.style.opacity = '0'; el.style.transition = 'opacity 0.25s'; }, 3600);
    setTimeout(() => el.remove(), 3900);
  }

  const ICONS = {
    add: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><rect x="3" y="4" width="18" height="16" rx="2.5" stroke="#D97706"/><path d="M12 8v8M8 12h8" stroke="#D97706" stroke-linecap="round"/></svg>`,
    extract_to: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M4 16v3a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3" stroke="#0F766E"/><path d="M12 3v12m0-12L8 7m4-4l4 4" stroke="#0F766E" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
    test: `<svg viewBox="0 0 24 24" fill="none" stroke="#059669" stroke-width="1.8"><path d="M12 3l8 4v5c0 5-3.4 8.2-8 9-4.6-.8-8-4-8-9V7l8-4z"/><path d="M8.5 12.5l2.3 2.3 4.8-5" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
    view: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M2 12s3.8-6.5 10-6.5S22 12 22 12s-3.8 6.5-10 6.5S2 12 2 12z"/><circle cx="12" cy="12" r="3"/></svg>`,
    delete: `<svg viewBox="0 0 24 24" fill="none" stroke="#DC2626" stroke-width="1.8"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
    find: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5" stroke-linecap="round"/></svg>`,
    wizard: `<svg viewBox="0 0 24 24" fill="none" stroke="#7C3AED" stroke-width="1.8"><path d="M4 20L15 9M12 4v3M19 11h3M17 5l2-2M5 11H2M7 5L5 3" stroke-linecap="round"/><rect x="13.5" y="6.5" width="4" height="4" rx="0.8" transform="rotate(45 15.5 8.5)"/></svg>`,
    info: `<svg viewBox="0 0 24 24" fill="none" stroke="#2563EB" stroke-width="1.8"><circle cx="12" cy="12" r="9"/><path d="M12 10v6M12 7.2h.01" stroke-linecap="round"/></svg>`,
    repair: `<svg viewBox="0 0 24 24" fill="none" stroke="#D97706" stroke-width="1.8"><path d="M14.7 6.3a4 4 0 0 0 3 3l-8.4 8.4a2 2 0 1 1-2.8-2.8l8.2-8.6z"/><path d="M17.5 3.5l3 3" stroke-linecap="round"/></svg>`,
    convert: `<svg viewBox="0 0 24 24" fill="none" stroke="#0F766E" stroke-width="1.8"><path d="M4 9h14l-3.5-3.5M20 15H6l3.5 3.5" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
    sfx: `<svg viewBox="0 0 24 24" fill="none" stroke="#B45309" stroke-width="1.8"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18M9 14l2 2 4-4" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
    benchmark: `<svg viewBox="0 0 24 24" fill="none" stroke="#0284C7" stroke-width="1.8"><path d="M12 13l4-4M4.5 17A8.5 8.5 0 1 1 19.5 17" stroke-linecap="round"/><circle cx="12" cy="14" r="1.5" fill="currentColor"/></svg>`,
    folder: `<svg viewBox="0 0 20 20" width="16" height="16"><path d="M2.5 5A1.5 1.5 0 0 1 4 3.5h4.2l1.6 1.8H16A1.5 1.5 0 0 1 17.5 6.8v7.7A1.5 1.5 0 0 1 16 16H4a1.5 1.5 0 0 1-1.5-1.5V5z" fill="#F59E0B" opacity="0.88"/></svg>`,
    archive: `<svg viewBox="0 0 20 20" width="16" height="16"><rect x="2.5" y="3" width="15" height="3.8" rx="1" fill="#D97706"/><rect x="2.5" y="8.1" width="15" height="3.8" rx="1" fill="#0F766E"/><rect x="2.5" y="13.2" width="15" height="3.8" rx="1" fill="#475569"/><rect x="8.2" y="2" width="3.6" height="16" rx="0.9" fill="#FBBF24" stroke="#0F172A" stroke-width="0.8"/></svg>`,
    file: `<svg viewBox="0 0 20 20" width="16" height="16"><path d="M5 2.5h6.5L15.5 6.5v11A1 1 0 0 1 14.5 18.5h-9A1 1 0 0 1 4.5 17.5v-14A1 1 0 0 1 5.5 2.5z" fill="none" stroke="currentColor" stroke-width="1.3" opacity="0.65"/><path d="M11 2.5v4h4.5" fill="none" stroke="currentColor" stroke-width="1.2" opacity="0.65"/></svg>`,
    lock: `<svg viewBox="0 0 16 16" width="12" height="12"><rect x="3" y="7" width="10" height="7" rx="1.5" fill="#D97706"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2" fill="none" stroke="#D97706" stroke-width="1.5"/></svg>`,
  };

  const TOOLBAR_CATALOG = [
    { id: 'add', label: 'Add', tip: 'Add files to archive (Alt+A)', primaryDisk: true },
    { id: 'extract_to', label: 'Extract To', tip: 'Extract to specified folder (Alt+E)', primaryArc: true },
    { id: 'test', label: 'Test', tip: 'Test archived files (Alt+T)' },
    { id: 'view', label: 'View', tip: 'View file (Alt+V)' },
    { id: 'delete', label: 'Delete', tip: 'Delete selected (Del)' },
    { id: 'sep1', sep: true },
    { id: 'find', label: 'Find', tip: 'Find files & inside archives (F3)' },
    { id: 'wizard', label: 'Wizard', tip: 'Guided archive wizard' },
    { id: 'info', label: 'Info', tip: 'Archive information & digests (Alt+I)' },
    { id: 'repair', label: 'Repair', tip: 'Repair damaged archive (Alt+R)' },
    { id: 'sep2', sep: true },
    { id: 'convert', label: 'Convert', tip: 'Convert archive formats (Alt+Q)' },
    { id: 'sfx', label: 'SFX', tip: 'Create Windows SFX executable (Alt+X)' },
    { id: 'benchmark', label: 'Benchmark', tip: 'Compression speed benchmark (Alt+B)' },
  ];

  const ALL_COLUMNS = [
    { id: 'name', label: 'Name', num: false },
    { id: 'size', label: 'Size', num: true },
    { id: 'packed', label: 'Packed', num: true },
    { id: 'ratio', label: 'Ratio', num: true },
    { id: 'type', label: 'Type', num: false },
    { id: 'modified', label: 'Modified', num: false },
    { id: 'crc32', label: 'CRC32', num: false },
    { id: 'attributes', label: 'Attributes', num: false },
    { id: 'method', label: 'Method', num: false },
    { id: 'path', label: 'Path', num: false },
  ];

  // ---------------- Theme & Settings Sync ----------------
  function applySettingsUI() {
    const s = state.settings;
    const theme = s.theme || 'daylight';
    document.documentElement.setAttribute('data-theme', theme);
    const labels = { daylight: 'Daylight', obsidian: 'Obsidian', heritage: 'Heritage' };
    document.getElementById('theme-pill-label').textContent = labels[theme] || 'Daylight';
    invoke('set_window_theme', { theme }).catch(() => {});

    const tb = document.getElementById('toolbar');
    tb.classList.toggle('compact', !s.show_toolbar_labels);
    renderToolbar();

    document.getElementById('sidebar').classList.toggle('hidden', !s.show_folder_tree);
    document.getElementById('sidebar-splitter').classList.toggle('hidden', !s.show_folder_tree);
    document.getElementById('file-table').classList.toggle('grid-lines', !!s.show_grid_lines);
    document.getElementById('pill-flat').classList.toggle('hidden', !s.flat_view);
    document.getElementById('pill-password').classList.toggle('hidden', !s.default_password);

    updateCommentDrawer();
    renderFavorites();
    renderRecent();
  }

  async function persistSettings() {
    applySettingsUI();
    try { await invoke('save_settings', state.settings, 'Saving settings'); } catch (_) {}
  }

  function renderToolbar() {
    const tb = document.getElementById('toolbar');
    const enabled = new Set(state.settings.toolbar_buttons || TOOLBAR_CATALOG.map(t => t.id));
    tb.innerHTML = '';
    for (const item of TOOLBAR_CATALOG) {
      if (item.sep) {
        const sep = document.createElement('div');
        sep.className = 'tb-sep';
        tb.appendChild(sep);
        continue;
      }
      if (!enabled.has(item.id)) continue;
      const btn = document.createElement('button');
      const isPrimary = (state.mode === 'disk' && item.primaryDisk) || (state.mode === 'archive' && item.primaryArc);
      btn.className = 'tb-btn' + (isPrimary ? ' primary' : '');
      btn.title = item.tip;
      btn.innerHTML = `${ICONS[item.id] || ''}<span>${esc(item.label)}</span>`;
      btn.addEventListener('click', () => runAction(item.id));
      tb.appendChild(btn);
    }
  }

  // ---------------- Navigation & Listing ----------------
  function pushHistory(entry) {
    if (state.historyIdx < state.history.length - 1) {
      state.history = state.history.slice(0, state.historyIdx + 1);
    }
    const last = state.history[state.history.length - 1];
    if (last && last.mode === entry.mode && last.path === entry.path && last.subpath === entry.subpath) {
      return;
    }
    state.history.push(entry);
    if (state.history.length > 60) state.history.shift();
    state.historyIdx = state.history.length - 1;
    updateNavButtons();
  }

  function updateNavButtons() {
    document.getElementById('btn-back').disabled = state.historyIdx <= 0;
    document.getElementById('btn-forward').disabled = state.historyIdx >= state.history.length - 1;
  }

  async function navigateDisk(path, recordHistory = true) {
    try {
      const data = await invoke('list_disk', {
        path,
        show_archives_first: state.settings.show_archives_first ?? true,
      }, 'Opening folder');
      state.mode = 'disk';
      state.currentDir = data.current_path;
      state.parentDir = data.parent_path;
      state.archivePath = null;
      state.archiveSubpath = '';
      state.archiveMeta = null;
      state.entries = data.entries;
      state.selected.clear();
      state.lastClickedIndex = -1;
      if (recordHistory) pushHistory({ mode: 'disk', path: data.current_path, subpath: '' });
      syncDriveSelect(data.current_path);
      renderAll();
    } catch (err) {
      toast(err.message, 'err');
    }
  }

  async function navigateArchive(archivePath, subpath = '', recordHistory = true, passwordOverride = null) {
    try {
      const pw = passwordOverride ?? state.settings.default_password ?? '';
      const data = await invoke('list_archive', {
        path: archivePath,
        password: pw || null,
        flat_view: !!state.settings.flat_view,
        subpath,
      }, 'Reading archive');
      state.mode = 'archive';
      state.archivePath = data.archive_path;
      state.archiveSubpath = data.subpath || '';
      state.currentDir = dirName(data.archive_path);
      state.archiveMeta = data;
      state.entries = data.entries;
      state.selected.clear();
      state.lastClickedIndex = -1;
      if (!state.settings.recent_archives) state.settings.recent_archives = [];
      state.settings.recent_archives = [
        data.archive_path,
        ...state.settings.recent_archives.filter(p => p.toLowerCase() !== data.archive_path.toLowerCase())
      ].slice(0, 12);
      if (recordHistory) pushHistory({ mode: 'archive', path: data.archive_path, subpath: state.archiveSubpath });
      renderAll();
      renderRecent();
    } catch (err) {
      if (/password|decrypt|encrypted/i.test(err.message) && !passwordOverride) {
        promptPasswordModal(`Archive "${baseName(archivePath)}" requires a password:`, (pw) => {
          navigateArchive(archivePath, subpath, recordHistory, pw);
        });
      } else {
        toast(err.message, 'err');
      }
    }
  }

  function goUp() {
    if (state.mode === 'archive') {
      if (state.archiveSubpath && !state.settings.flat_view) {
        const parts = state.archiveSubpath.replace(/\/+$/, '').split('/');
        parts.pop();
        navigateArchive(state.archivePath, parts.join('/'));
      } else {
        navigateDisk(dirName(state.archivePath));
      }
    } else if (state.parentDir) {
      navigateDisk(state.parentDir);
    }
  }

  function goHistory(delta) {
    const idx = state.historyIdx + delta;
    if (idx < 0 || idx >= state.history.length) return;
    state.historyIdx = idx;
    updateNavButtons();
    const target = state.history[idx];
    if (target.mode === 'archive') navigateArchive(target.path, target.subpath, false);
    else navigateDisk(target.path, false);
  }

  function refreshCurrent() {
    if (state.mode === 'archive') navigateArchive(state.archivePath, state.archiveSubpath, false);
    else navigateDisk(state.currentDir, false);
  }

  function syncDriveSelect(path) {
    const sel = document.getElementById('drive-select');
    const prefix = (path || '').slice(0, 3).toUpperCase();
    for (const opt of sel.options) {
      if (opt.value.toUpperCase() === prefix) {
        sel.value = opt.value;
        break;
      }
    }
  }

  // ---------------- Sidebar Tree, Favorites & Recents ----------------
  function renderDrivesAndTree() {
    const sel = document.getElementById('drive-select');
    sel.innerHTML = state.drives.map(d => `<option value="${esc(d.path)}">${esc(d.letter)}</option>`).join('');
    syncDriveSelect(state.currentDir);

    const tree = document.getElementById('sidebar-tree');
    tree.innerHTML = '';
    for (const d of state.drives) {
      appendTreeNode(tree, { name: d.label, path: d.path, has_children: true }, 0);
    }
  }

  function appendTreeNode(container, node, depth) {
    const row = document.createElement('div');
    const isExpanded = state.treeExpanded.has(node.path);
    const isActive = state.mode === 'disk' && state.currentDir.toLowerCase() === node.path.toLowerCase();
    row.className = 'tree-row' + (isActive ? ' active' : '');
    row.style.paddingLeft = (6 + depth * 14) + 'px';
    row.innerHTML = `<span class="tree-toggle">${node.has_children ? (isExpanded ? '▾' : '▸') : ''}</span>${ICONS.folder}<span>${esc(node.name)}</span>`;

    row.querySelector('.tree-toggle').addEventListener('click', async (e) => {
      e.stopPropagation();
      if (!node.has_children) return;
      if (state.treeExpanded.has(node.path)) {
        state.treeExpanded.delete(node.path);
        renderDrivesAndTree();
      } else {
        try {
          const kids = await invoke('list_folder_children', { path: node.path }, 'Reading tree');
          state.treeExpanded.set(node.path, kids);
          renderDrivesAndTree();
        } catch (_) {}
      }
    });

    row.addEventListener('click', () => navigateDisk(node.path));
    container.appendChild(row);

    if (isExpanded) {
      const kids = state.treeExpanded.get(node.path) || [];
      for (const k of kids) appendTreeNode(container, k, depth + 1);
    }
  }

  function renderFavorites() {
    const side = document.getElementById('sidebar-favorites');
    const menu = document.getElementById('favorites-menu-items');
    side.innerHTML = '';
    menu.innerHTML = '';
    for (const fav of state.favorites) {
      const row = document.createElement('div');
      row.className = 'tree-row';
      row.title = fav.path;
      row.innerHTML = `${ICONS.folder}<span>${esc(fav.name)}</span>`;
      row.addEventListener('click', () => openPathSmart(fav.path));
      side.appendChild(row);

      const mbtn = document.createElement('button');
      mbtn.innerHTML = `<span>${esc(fav.name)}</span><kbd>${esc(baseName(fav.path))}</kbd>`;
      mbtn.addEventListener('click', () => { closeMenus(); openPathSmart(fav.path); });
      menu.appendChild(mbtn);
    }
  }

  function renderRecent() {
    const box = document.getElementById('sidebar-recent');
    box.innerHTML = '';
    const recents = state.settings.recent_archives || [];
    if (!recents.length) {
      box.innerHTML = `<div style="padding:4px 8px;font-size:11.5px;color:var(--text-dim)">No recent archives</div>`;
      return;
    }
    const assets = window.__CINCH_ASSETS__ || {};
    for (const p of recents.slice(0, 7)) {
      const row = document.createElement('div');
      row.className = 'tree-row';
      row.title = p;
      const isCinch = p.toLowerCase().endsWith('.cinch');
      const src = isCinch ? (assets.docIcon || assets.icon) : assets.icon;
      const ico = src ? `<img class="row-ico-img" src="${src}" alt="" />` : ICONS.archive;
      row.innerHTML = `${ico}<span>${esc(baseName(p))}</span>`;
      row.addEventListener('click', () => navigateArchive(p));
      box.appendChild(row);
    }
  }

  async function openPathSmart(path) {
    try {
      const check = await invoke('is_archive_path', { path });
      if (check.is_archive) navigateArchive(path);
      else navigateDisk(path);
    } catch (_) {
      navigateDisk(path);
    }
  }

  // ---------------- Table & Chrome Rendering ----------------
  function getFilteredSortedEntries() {
    const q = state.filterText.trim().toLowerCase();
    let list = state.entries;
    if (q) {
      list = list.filter(e => e.name.toLowerCase().includes(q) || (e.path || '').toLowerCase().includes(q));
    }
    const col = state.sortCol;
    const dir = state.sortAsc ? 1 : -1;
    return [...list].sort((a, b) => {
      if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
      let cmp = 0;
      if (col === 'size') cmp = (a.size || 0) - (b.size || 0);
      else if (col === 'packed') cmp = (a.packed_size || 0) - (b.packed_size || 0);
      else if (col === 'ratio') cmp = (a.ratio || 0) - (b.ratio || 0);
      else if (col === 'modified') cmp = (a.modified || '').localeCompare(b.modified || '');
      else if (col === 'type') cmp = (a.file_type || '').localeCompare(b.file_type || '');
      else if (col === 'crc32') cmp = (a.crc32 || '').localeCompare(b.crc32 || '');
      else cmp = (a.name || '').localeCompare(b.name || '', undefined, { sensitivity: 'base', numeric: true });
      return cmp * dir;
    });
  }

  function renderAll() {
    renderToolbar();
    renderAddressAndBanner();
    renderTable();
    renderStatus();
    updateCommentDrawer();
    updateMenuStates();
  }

  function renderAddressAndBanner() {
    const badge = document.getElementById('mode-badge');
    const addr = document.getElementById('address-input');
    const flags = document.getElementById('archive-flags');
    const banner = document.getElementById('archive-banner');

    if (state.mode === 'archive' && state.archiveMeta) {
      const m = state.archiveMeta;
      badge.textContent = m.format_label || 'ARCHIVE';
      badge.classList.add('archive');
      addr.value = m.subpath ? `${m.archive_path}\\${m.subpath}` : m.archive_path;

      const chips = [];
      if (m.encrypted) chips.push(`<span class="flag-chip">ENCRYPTED</span>`);
      if (m.solid) chips.push(`<span class="flag-chip">SOLID</span>`);
      if (m.has_recovery_record) chips.push(`<span class="flag-chip rec">RS RECOVERY</span>`);
      if (m.locked) chips.push(`<span class="flag-chip lock">LOCKED</span>`);
      if (m.is_sfx) chips.push(`<span class="flag-chip">SFX</span>`);
      flags.innerHTML = chips.join('');

      banner.classList.remove('hidden');
      document.getElementById('banner-info').innerHTML =
        `<strong>${esc(baseName(m.archive_path))}</strong> &bull; ${m.total_files} files, ${m.total_folders} folders &bull; ${fmtSize(m.total_size)} &rarr; ${fmtSize(m.packed_size)} (${m.ratio.toFixed(1)}%)`;
    } else {
      badge.textContent = 'DISK';
      badge.classList.remove('archive');
      addr.value = state.currentDir;
      flags.innerHTML = '';
      banner.classList.add('hidden');
    }
  }

  function updateCommentDrawer() {
    const drawer = document.getElementById('comment-drawer');
    const body = document.getElementById('comment-body');
    const show = state.mode === 'archive' && state.settings.show_comment_pane && state.archiveMeta && state.archiveMeta.comment;
    if (show) {
      drawer.classList.remove('hidden');
      body.textContent = state.archiveMeta.comment;
    } else {
      drawer.classList.add('hidden');
    }
  }

  function updateMenuStates() {
    document.querySelectorAll('[data-archive-only]').forEach(b => { b.disabled = state.mode !== 'archive'; });
    document.querySelectorAll('[data-disk-only]').forEach(b => { b.disabled = state.mode !== 'disk'; });
  }

  function visibleColumnDefs() {
    const enabled = new Set(state.settings.visible_columns || ['name', 'size', 'packed', 'ratio', 'type', 'modified', 'crc32', 'attributes']);
    if (state.mode === 'archive' && state.settings.flat_view) enabled.add('path');
    return ALL_COLUMNS.filter(c => {
      if (c.id === 'name') return true;
      if (state.mode === 'disk' && (c.id === 'packed' || c.id === 'ratio' || c.id === 'crc32' || c.id === 'method' || c.id === 'path')) return false;
      return enabled.has(c.id);
    });
  }

  function renderTable() {
    const cols = visibleColumnDefs();
    const thead = document.getElementById('file-thead');
    const tbody = document.getElementById('file-tbody');
    const empty = document.getElementById('empty-state');

    thead.innerHTML = `<tr>${cols.map(c => {
      const arrow = state.sortCol === c.id ? (state.sortAsc ? ' ▲' : ' ▼') : '';
      return `<th data-col="${c.id}" class="${c.num ? 'num' : ''}">${esc(c.label)}${arrow}</th>`;
    }).join('')}</tr>`;

    thead.querySelectorAll('th').forEach(th => {
      th.addEventListener('click', () => {
        const c = th.dataset.col;
        if (state.sortCol === c) state.sortAsc = !state.sortAsc;
        else { state.sortCol = c; state.sortAsc = true; }
        renderTable();
      });
    });

    const rows = getFilteredSortedEntries();
    tbody.innerHTML = '';

    // Parent '..' virtual row when inside archive or non-root folder
    const canUp = state.mode === 'archive' || !!state.parentDir;
    if (canUp) {
      const upTr = document.createElement('tr');
      upTr.innerHTML = `<td><span class="name-cell">${ICONS.folder}<span>..</span></span></td>` + cols.slice(1).map(() => `<td></td>`).join('');
      upTr.addEventListener('dblclick', goUp);
      tbody.appendChild(upTr);
    }

    if (rows.length === 0) {
      empty.classList.remove('hidden');
      document.getElementById('empty-title').textContent = state.filterText ? 'No items match your filter' : 'Folder is empty';
    } else {
      empty.classList.add('hidden');
    }

    const frag = document.createDocumentFragment();
    rows.forEach((entry, idx) => {
      const tr = document.createElement('tr');
      tr.dataset.key = entry.path;
      tr.dataset.idx = idx;
      if (state.selected.has(entry.path)) tr.classList.add('selected');

      const cells = cols.map(c => {
        switch (c.id) {
          case 'name': {
            const assets = window.__CINCH_ASSETS__ || {};
            let ico;
            if (entry.is_dir) ico = ICONS.folder;
            else if (entry.is_archive) {
              const isCinch = (entry.name || '').toLowerCase().endsWith('.cinch');
              const src = isCinch ? (assets.docIcon || assets.icon) : assets.icon;
              ico = src ? `<img class="row-ico-img" src="${src}" alt="" />` : ICONS.archive;
            } else ico = ICONS.file;
            const enc = entry.encrypted ? ICONS.lock : '';
            const cls = entry.is_archive ? 'name-cell is-archive' : 'name-cell';
            return `<td><span class="${cls}">${ico}<span>${esc(entry.name)}</span>${enc}</span></td>`;
          }
          case 'size':
            return `<td class="num mono">${entry.is_dir ? '' : fmtSize(entry.size)}</td>`;
          case 'packed':
            return `<td class="num mono">${entry.is_dir ? '' : fmtSize(entry.packed_size)}</td>`;
          case 'ratio': {
            if (entry.is_dir || !entry.size) return `<td class="num"></td>`;
            const pct = Math.min(100, Math.max(0, Math.round(entry.ratio || 0)));
            return `<td class="num"><span class="ratio-wrap"><span class="ratio-bar"><span class="ratio-fill" style="width:${pct}%"></span></span><span class="mono">${pct}%</span></span></td>`;
          }
          case 'type': return `<td>${esc(entry.file_type)}</td>`;
          case 'modified': return `<td class="mono">${esc(entry.modified || '')}</td>`;
          case 'crc32': return `<td class="mono">${esc(entry.crc32 || '')}</td>`;
          case 'attributes': return `<td class="mono">${esc(entry.attributes || '')}</td>`;
          case 'method': return `<td class="mono">${esc(entry.method || '')}</td>`;
          case 'path': return `<td class="mono">${esc(entry.path || '')}</td>`;
          default: return `<td></td>`;
        }
      });
      tr.innerHTML = cells.join('');

      tr.addEventListener('click', (e) => handleRowClick(e, entry, idx, rows));
      tr.addEventListener('dblclick', () => handleRowOpen(entry));
      tr.addEventListener('contextmenu', (e) => {
        e.preventDefault();
        if (!state.selected.has(entry.path)) {
          state.selected.clear();
          state.selected.add(entry.path);
          renderSelectionClasses();
          renderStatus();
        }
        showContextMenu(e.clientX, e.clientY, entry);
      });
      frag.appendChild(tr);
    });
    tbody.appendChild(frag);
  }

  function handleRowClick(e, entry, idx, rows) {
    if (e.shiftKey && state.lastClickedIndex >= 0) {
      const a = Math.min(state.lastClickedIndex, idx);
      const b = Math.max(state.lastClickedIndex, idx);
      if (!e.ctrlKey) state.selected.clear();
      for (let i = a; i <= b; i++) state.selected.add(rows[i].path);
    } else if (e.ctrlKey || e.metaKey) {
      if (state.selected.has(entry.path)) state.selected.delete(entry.path);
      else state.selected.add(entry.path);
      state.lastClickedIndex = idx;
    } else {
      state.selected.clear();
      state.selected.add(entry.path);
      state.lastClickedIndex = idx;
    }
    renderSelectionClasses();
    renderStatus();
  }

  function renderSelectionClasses() {
    document.querySelectorAll('#file-tbody tr[data-key]').forEach(tr => {
      tr.classList.toggle('selected', state.selected.has(tr.dataset.key));
    });
  }

  function handleRowOpen(entry) {
    if (state.mode === 'disk') {
      if (entry.is_dir) navigateDisk(entry.path);
      else if (entry.is_archive) navigateArchive(entry.path);
      else openViewerModal(null, entry.path);
    } else {
      if (entry.is_dir) {
        const nextSub = entry.path.replace(/^\/+|\/+$/g, '');
        navigateArchive(state.archivePath, nextSub);
      } else {
        openViewerModal(state.archivePath, entry.path);
      }
    }
  }

  function getSelectedEntries() {
    return state.entries.filter(e => state.selected.has(e.path));
  }

  function renderStatus() {
    const sel = getSelectedEntries();
    const selSize = sel.reduce((a, e) => a + (e.size || 0), 0);
    const left = document.getElementById('status-selection');
    const center = document.getElementById('status-totals');

    if (sel.length > 0) {
      left.textContent = `Selected ${sel.length} item(s) — ${fmtSize(selSize)}`;
    } else {
      left.textContent = `${state.entries.length} item(s)`;
    }

    if (state.mode === 'archive' && state.archiveMeta) {
      const m = state.archiveMeta;
      center.textContent = `${m.format_label} • ${m.total_files} files • ${fmtSize(m.total_size)} unpacked / ${fmtSize(m.packed_size)} packed (${m.ratio.toFixed(1)}%)`;
    } else {
      const totalFiles = state.entries.filter(e => !e.is_dir).length;
      const totalFolders = state.entries.filter(e => e.is_dir).length;
      const totalBytes = state.entries.reduce((a, e) => a + (e.size || 0), 0);
      center.textContent = `${totalFolders} folders, ${totalFiles} files • ${fmtSize(totalBytes)}`;
    }
  }

  // ---------------- Context Menu ----------------
  function showContextMenu(x, y, entry) {
    const ctx = document.getElementById('ctx-menu');
    const items = state.mode === 'archive' ? [
      { label: 'Extract to specified folder...', kbd: 'Alt+E', action: 'extract_to' },
      { label: 'Extract without confirmation', kbd: 'Alt+W', action: 'extract_here' },
      { label: 'View file', kbd: 'Alt+V', action: 'view' },
      { sep: true },
      { label: 'Add files to this archive...', kbd: 'Alt+A', action: 'add' },
      { label: 'Rename entry...', kbd: 'F2', action: 'rename' },
      { label: 'Delete from archive', kbd: 'Del', action: 'delete' },
      { sep: true },
      { label: 'Test archive', kbd: 'Alt+T', action: 'test' },
      { label: 'Archive information', kbd: 'Alt+I', action: 'info' },
      { label: 'Copy path to clipboard', action: 'copy_names' },
    ] : [
      ...(entry.is_archive ? [
        { label: 'Open with Cinch', action: () => navigateArchive(entry.path) },
        { label: 'Extract to specified folder...', kbd: 'Alt+E', action: 'extract_to' },
        { label: 'Extract Here', kbd: 'Alt+W', action: 'extract_here' },
        { label: 'Test archive', kbd: 'Alt+T', action: 'test' },
        { label: 'Show archive info', kbd: 'Alt+I', action: 'info' },
        { label: 'Protect (Reed-Solomon)...', kbd: 'Alt+P', action: 'protect' },
        { label: 'Repair archive...', kbd: 'Alt+R', action: 'repair' },
        { label: 'Convert to SFX...', kbd: 'Alt+X', action: 'sfx' },
        { sep: true },
      ] : []),
      { label: 'Add to archive...', kbd: 'Alt+A', action: 'add' },
      { label: 'View file', kbd: 'Alt+V', action: 'view' },
      { label: 'Rename...', kbd: 'F2', action: 'rename' },
      { label: 'Delete', kbd: 'Del', action: 'delete' },
      { sep: true },
      { label: 'Reveal in Windows Explorer', action: () => invoke('open_in_explorer', { path: entry.path }) },
      { label: 'Copy full path', action: 'copy_names' },
    ];

    ctx.innerHTML = '';
    for (const it of items) {
      if (it.sep) {
        const s = document.createElement('div');
        s.className = 'menu-sep';
        ctx.appendChild(s);
      } else {
        const b = document.createElement('button');
        b.innerHTML = `<span>${esc(it.label)}</span>${it.kbd ? `<kbd>${it.kbd}</kbd>` : ''}`;
        b.addEventListener('click', () => {
          hideContextMenu();
          if (typeof it.action === 'function') it.action();
          else runAction(it.action);
        });
        ctx.appendChild(b);
      }
    }

    ctx.classList.remove('hidden');
    const rect = ctx.getBoundingClientRect();
    ctx.style.left = Math.min(x, window.innerWidth - rect.width - 8) + 'px';
    ctx.style.top = Math.min(y, window.innerHeight - rect.height - 8) + 'px';
  }

  function hideContextMenu() {
    document.getElementById('ctx-menu').classList.add('hidden');
  }

  // ---------------- Modal Infrastructure ----------------
  function openModal({ title, bodyHtml, footHtml = '', widthClass = '', tabs = null, onMount = null }) {
    const root = document.getElementById('modal-root');
    const tabsHtml = tabs
      ? `<div class="modal-tabs">${tabs.map((t, i) => `<button class="tab-btn ${i === 0 ? 'active' : ''}" data-tab="${t.id}">${esc(t.label)}</button>`).join('')}</div>`
      : '';
    root.innerHTML = `
      <div class="modal-card ${widthClass}">
        <div class="modal-head">
          <h3 class="modal-title">${esc(title)}</h3>
          <button class="modal-close" id="modal-x" title="Close (Esc)">&times;</button>
        </div>
        ${tabsHtml}
        <div class="modal-body" id="modal-body">${bodyHtml}</div>
        ${footHtml ? `<div class="modal-foot" id="modal-foot">${footHtml}</div>` : ''}
      </div>
    `;
    root.classList.remove('hidden');
    document.getElementById('modal-x').addEventListener('click', closeModal);
    root.onclick = (e) => { if (e.target === root) closeModal(); };

    if (tabs) {
      root.querySelectorAll('.tab-btn').forEach(btn => {
        btn.addEventListener('click', () => {
          root.querySelectorAll('.tab-btn').forEach(b => b.classList.remove('active'));
          btn.classList.add('active');
          const id = btn.dataset.tab;
          root.querySelectorAll('[data-tab-pane]').forEach(p => {
            p.classList.toggle('hidden', p.dataset.tabPane !== id);
          });
        });
      });
    }
    if (onMount) onMount(root);
  }

  function closeModal() {
    const root = document.getElementById('modal-root');
    root.classList.add('hidden');
    root.innerHTML = '';
  }

  function promptPasswordModal(message, onSubmit) {
    openModal({
      title: 'Enter Archive Password',
      widthClass: 'narrow',
      bodyHtml: `
        <p style="margin:0;color:var(--text-muted)">${esc(message)}</p>
        <div class="field">
          <label>Password</label>
          <input type="password" id="pw-input" autofocus placeholder="Enter password..." />
        </div>
        <label class="check-item"><input type="checkbox" id="pw-show" /> Show password</label>
      `,
      footHtml: `<button class="btn" id="pw-cancel">Cancel</button><button class="btn primary" id="pw-ok">Unlock</button>`,
      onMount: (root) => {
        const inp = root.querySelector('#pw-input');
        root.querySelector('#pw-show').addEventListener('change', (e) => { inp.type = e.target.checked ? 'text' : 'password'; });
        root.querySelector('#pw-cancel').addEventListener('click', closeModal);
        const submit = () => { const v = inp.value; closeModal(); onSubmit(v); };
        root.querySelector('#pw-ok').addEventListener('click', submit);
        inp.addEventListener('keydown', (e) => { if (e.key === 'Enter') submit(); });
        setTimeout(() => inp.focus(), 30);
      }
    });
  }

  // ---------------- Target Helpers ----------------
  function getActiveArchivePath() {
    if (state.mode === 'archive') return state.archivePath;
    const sel = getSelectedEntries();
    const firstArc = sel.find(e => e.is_archive);
    return firstArc ? firstArc.path : null;
  }

  // ---------------- Action Dispatcher ----------------
  async function runAction(action) {
    closeMenus();
    hideContextMenu();

    switch (action) {
      case 'open_archive': {
        const res = await invoke('pick_open_archive', {}, 'Opening dialog');
        if (res.path) navigateArchive(res.path);
        break;
      }
      case 'save_copy': {
        if (state.mode !== 'archive') return;
        const r = await invoke('pick_save_file', {
          title: 'Save Archive Copy As',
          dir: state.currentDir,
          default_name: 'copy_' + baseName(state.archivePath),
        });
        if (r.path) {
          await invoke('save_archive_copy', { src: state.archivePath, dest: r.path }, 'Copying archive');
          toast('Archive copy saved: ' + baseName(r.path), 'ok');
        }
        break;
      }
      case 'focus_drive':
        document.getElementById('drive-select').focus();
        break;
      case 'new_folder': {
        if (state.mode !== 'disk') return;
        openModal({
          title: 'Create New Folder',
          widthClass: 'narrow',
          bodyHtml: `<div class="field"><label>Folder name</label><input type="text" id="nf-name" placeholder="New Folder" /></div>`,
          footHtml: `<button class="btn" id="nf-c">Cancel</button><button class="btn primary" id="nf-ok">Create</button>`,
          onMount: (r) => {
            const inp = r.querySelector('#nf-name');
            r.querySelector('#nf-c').onclick = closeModal;
            const go = async () => {
              if (!inp.value.trim()) return;
              await invoke('create_folder', { parent: state.currentDir, name: inp.value.trim() });
              closeModal();
              refreshCurrent();
              toast('Folder created', 'ok');
            };
            r.querySelector('#nf-ok').onclick = go;
            inp.onkeydown = (e) => { if (e.key === 'Enter') go(); };
            setTimeout(() => inp.focus(), 30);
          }
        });
        break;
      }
      case 'copy_names': {
        const sel = getSelectedEntries();
        const text = sel.length ? sel.map(e => e.path).join('\n') : (state.mode === 'archive' ? state.archivePath : state.currentDir);
        await navigator.clipboard.writeText(text).catch(() => {});
        toast(`Copied ${sel.length || 1} path(s) to clipboard`, 'ok');
        break;
      }
      case 'select_all':
        state.entries.forEach(e => state.selected.add(e.path));
        renderSelectionClasses();
        renderStatus();
        break;
      case 'select_group':
      case 'deselect_group':
        openGroupSelectModal(action === 'select_group');
        break;
      case 'invert_selection': {
        const next = new Set();
        state.entries.forEach(e => { if (!state.selected.has(e.path)) next.add(e.path); });
        state.selected = next;
        renderSelectionClasses();
        renderStatus();
        break;
      }
      case 'exit_app':
        invoke('exit_app');
        break;
      case 'add':
        openAddArchiveModal();
        break;
      case 'extract_to': {
        const arc = getActiveArchivePath();
        if (!arc) return toast('Select an archive or open one first.', 'err');
        openExtractModal(arc);
        break;
      }
      case 'extract_here': {
        const arc = getActiveArchivePath();
        if (!arc) return toast('Select an archive or open one first.', 'err');
        const dest = state.mode === 'archive'
          ? joinWinPath(dirName(arc), stripExt(baseName(arc)))
          : state.currentDir;
        const sel = state.mode === 'archive' ? getSelectedEntries().map(e => e.path) : [];
        try {
          const res = await invokeWithProgress('extract_archive', {
            archive_path: arc,
            dest_dir: dest,
            entries: sel,
            password: state.settings.default_password || null,
            overwrite_mode: 'overwrite',
            path_mode: 'relative',
            keep_broken: false,
            open_explorer_after: false,
            delete_archive_after: false,
            excluded_extensions: state.settings.prohibited_extensions || [],
          }, `Extracting ${baseName(arc)}`, `To: ${dest}`);
          toast(`Extracted ${res.files_extracted} file(s) to ${baseName(res.dest_dir)} (${res.elapsed_ms} ms)`, 'ok');
          if (state.mode === 'disk') refreshCurrent();
        } catch (err) {
          toast(err.message, 'err');
        }
        break;
      }
      case 'test': {
        const arc = getActiveArchivePath();
        if (!arc) return toast('Select or open an archive to test.', 'err');
        try {
          const res = await invokeWithProgress('test_archive', {
            path: arc,
            password: state.settings.default_password || null,
          }, `Testing ${baseName(arc)}`, 'Verifying CRC32 & stream integrity');
          openTestResultModal(res);
        } catch (err) {
          toast(err.message, 'err');
        }
        break;
      }
      case 'view': {
        const sel = getSelectedEntries().filter(e => !e.is_dir);
        if (!sel.length) return toast('Select a file to view.', 'err');
        openViewerModal(state.mode === 'archive' ? state.archivePath : null, sel[0].path);
        break;
      }
      case 'delete': {
        const sel = getSelectedEntries();
        if (!sel.length) return toast('Select one or more items to delete.', 'err');
        openModal({
          title: state.mode === 'archive' ? 'Delete from Archive' : 'Delete Files',
          widthClass: 'narrow',
          bodyHtml: `<p style="margin:0">Permanently delete <strong>${sel.length}</strong> selected item(s)?</p>
                     <div class="mono" style="max-height:110px;overflow:auto;padding:8px;background:var(--bg-subtle);border-radius:6px">${sel.map(s => esc(s.name)).join('<br>')}</div>`,
          footHtml: `<button class="btn" id="del-c">Cancel</button><button class="btn danger" id="del-ok">Delete</button>`,
          onMount: (r) => {
            r.querySelector('#del-c').onclick = closeModal;
            r.querySelector('#del-ok').onclick = async () => {
              try {
                await invoke('delete_entries', {
                  archive_path: state.mode === 'archive' ? state.archivePath : null,
                  targets: sel.map(s => s.path),
                }, 'Deleting...');
                closeModal();
                toast(`Deleted ${sel.length} item(s)`, 'ok');
                refreshCurrent();
              } catch (err) { toast(err.message, 'err'); }
            };
          }
        });
        break;
      }
      case 'rename': {
        const sel = getSelectedEntries();
        if (sel.length !== 1) return toast('Select exactly one item to rename.', 'err');
        const item = sel[0];
        openModal({
          title: 'Rename Item',
          widthClass: 'narrow',
          bodyHtml: `<div class="field"><label>New name</label><input type="text" id="rn-inp" value="${esc(state.mode === 'archive' ? item.path : item.name)}" /></div>`,
          footHtml: `<button class="btn" id="rn-c">Cancel</button><button class="btn primary" id="rn-ok">Rename</button>`,
          onMount: (r) => {
            const inp = r.querySelector('#rn-inp');
            r.querySelector('#rn-c').onclick = closeModal;
            const go = async () => {
              const nv = inp.value.trim();
              if (!nv) return;
              try {
                await invoke('rename_entry', {
                  archive_path: state.mode === 'archive' ? state.archivePath : null,
                  old_name: item.path,
                  new_name: nv,
                }, 'Renaming');
                closeModal();
                toast('Renamed successfully', 'ok');
                refreshCurrent();
              } catch (err) { toast(err.message, 'err'); }
            };
            r.querySelector('#rn-ok').onclick = go;
            inp.onkeydown = (e) => { if (e.key === 'Enter') go(); };
            setTimeout(() => { inp.focus(); inp.select(); }, 30);
          }
        });
        break;
      }
      case 'comment': {
        if (state.mode !== 'archive') return toast('Open a ZIP or CINCH archive first.', 'err');
        openModal({
          title: 'Archive Comment',
          bodyHtml: `<div class="field"><label>Comment for ${esc(baseName(state.archivePath))}</label><textarea id="cmt-ta" style="min-height:170px">${esc(state.archiveMeta?.comment || '')}</textarea></div>`,
          footHtml: `<button class="btn" id="cmt-c">Cancel</button><button class="btn primary" id="cmt-ok">Save Comment</button>`,
          onMount: (r) => {
            r.querySelector('#cmt-c').onclick = closeModal;
            r.querySelector('#cmt-ok').onclick = async () => {
              try {
                await invoke('set_comment', { path: state.archivePath, comment: r.querySelector('#cmt-ta').value }, 'Updating comment');
                closeModal();
                toast('Archive comment saved', 'ok');
                refreshCurrent();
              } catch (err) { toast(err.message, 'err'); }
            };
          }
        });
        break;
      }
      case 'protect': {
        const arc = getActiveArchivePath();
        if (!arc) return toast('Select or open an archive to protect.', 'err');
        openProtectModal(arc);
        break;
      }
      case 'lock': {
        const arc = getActiveArchivePath();
        if (!arc) return toast('Select or open an archive to lock.', 'err');
        openModal({
          title: 'Lock Archive',
          widthClass: 'narrow',
          bodyHtml: `<p style="margin:0">Lock <strong>${esc(baseName(arc))}</strong> against accidental modifications, deletions, and comment edits?</p>`,
          footHtml: `<button class="btn" id="lk-c">Cancel</button><button class="btn primary" id="lk-ok">Lock Archive</button>`,
          onMount: (r) => {
            r.querySelector('#lk-c').onclick = closeModal;
            r.querySelector('#lk-ok').onclick = async () => {
              try {
                await invoke('lock_archive', { path: arc }, 'Locking');
                closeModal();
                toast('Archive locked', 'ok');
                refreshCurrent();
              } catch (err) { toast(err.message, 'err'); }
            };
          }
        });
        break;
      }
      case 'info': {
        const arc = getActiveArchivePath();
        if (!arc) return toast('Select or open an archive to inspect.', 'err');
        try {
          const info = await invoke('archive_info', { path: arc, password: state.settings.default_password || null }, 'Inspecting archive');
          openInfoModal(info);
        } catch (err) { toast(err.message, 'err'); }
        break;
      }
      case 'repair':
        openRepairModal(getActiveArchivePath());
        break;
      case 'sfx':
        openSfxModal(getActiveArchivePath());
        break;
      case 'convert':
        openConvertModal();
        break;
      case 'find':
        openFindModal();
        break;
      case 'report':
        openReportModal();
        break;
      case 'benchmark':
        openBenchmarkModal();
        break;
      case 'wizard':
        openWizardModal();
        break;
      case 'passwords':
        openPasswordManagerModal();
        break;
      case 'add_favorite':
        openAddFavoriteModal();
        break;
      case 'organize_favorites':
        openOrganizeFavoritesModal();
        break;
      case 'settings':
        openSettingsModal();
        break;
      case 'import_settings': {
        const res = await invoke('import_settings');
        if (res.settings) {
          state.settings = res.settings;
          applySettingsUI();
          toast('Settings imported', 'ok');
        }
        break;
      }
      case 'export_settings': {
        const res = await invoke('export_settings');
        if (res.path) toast('Settings exported to ' + baseName(res.path), 'ok');
        break;
      }
      case 'toggle_flat':
        state.settings.flat_view = !state.settings.flat_view;
        await persistSettings();
        if (state.mode === 'archive') refreshCurrent();
        break;
      case 'toggle_tree':
        state.settings.show_folder_tree = !state.settings.show_folder_tree;
        await persistSettings();
        break;
      case 'toggle_comment_pane':
        state.settings.show_comment_pane = !state.settings.show_comment_pane;
        await persistSettings();
        break;
      case 'theme_daylight':
        state.settings.theme = 'daylight';
        await persistSettings();
        break;
      case 'theme_obsidian':
        state.settings.theme = 'obsidian';
        await persistSettings();
        break;
      case 'theme_heritage':
        state.settings.theme = 'heritage';
        await persistSettings();
        break;
      case 'view_log':
        openLogModal();
        break;
      case 'clear_log':
        await invoke('clear_log');
        toast('Activity log cleared', 'ok');
        break;
      case 'shortcuts_help':
        openHelpModal();
        break;
      case 'about':
        openAboutModal();
        break;
    }
  }

  // ---------------- Feature Modals ----------------

  function openAddArchiveModal(prefillSources = null) {
    const selDisk = state.mode === 'disk' ? getSelectedEntries().map(e => e.path) : [];
    const sources = prefillSources && prefillSources.length ? prefillSources : selDisk;
    const defaultDir = sources.length ? dirName(sources[0]) : state.currentDir;
    const defaultStem = sources.length === 1
      ? stripExt(baseName(sources[0]))
      : (baseName(defaultDir) || 'archive');
    const defaultFmt = state.settings.default_archive_format || 'zip';
    const defaultOut = state.mode === 'archive'
      ? state.archivePath
      : joinWinPath(defaultDir, `${defaultStem}.${defaultFmt === 'seven_z' ? '7z' : defaultFmt === 'tar_gz' ? 'tar.gz' : defaultFmt}`);

    openModal({
      title: 'Archive Name and Parameters',
      widthClass: 'wide',
      tabs: [
        { id: 'general', label: 'General' },
        { id: 'files', label: 'Files & Filters' },
        { id: 'comment', label: 'Comment' },
        { id: 'sfx', label: 'SFX Options' },
      ],
      bodyHtml: `
        <div data-tab-pane="general" style="display:flex;flex-direction:column;gap:12px">
          <div class="field">
            <label>Archive name</label>
            <div class="input-row">
              <input type="text" id="arc-out" value="${esc(defaultOut)}" />
              <button class="btn" id="arc-browse">Browse...</button>
            </div>
          </div>
          <div class="form-grid">
            <div class="field">
              <label>Compression profile</label>
              <select id="arc-profile">
                <option value="">(Custom)</option>
                ${state.profiles.map(p => `<option value="${esc(p.id)}">${esc(p.name)}</option>`).join('')}
              </select>
            </div>
            <div class="field">
              <label>Archive format</label>
              <select id="arc-fmt">
                <option value="zip" ${defaultFmt === 'zip' ? 'selected' : ''}>ZIP (Universal + AES-256)</option>
                <option value="cinch" ${defaultFmt === 'cinch' ? 'selected' : ''}>CINCH (ZIP + Embedded RS Recovery)</option>
                <option value="seven_z" ${defaultFmt === 'seven_z' ? 'selected' : ''}>7Z (Solid LZMA2 + AES-256)</option>
                <option value="tar_gz">TAR.GZ (Gzip)</option>
                <option value="tar_bz2">TAR.BZ2 (BZip2)</option>
                <option value="tar_xz">TAR.XZ (LZMA2)</option>
                <option value="tar">TAR (Uncompressed)</option>
              </select>
            </div>
            <div class="field">
              <label>Compression method</label>
              <select id="arc-level">
                <option value="store">Store (0)</option>
                <option value="fastest">Fastest (1)</option>
                <option value="fast">Fast (3)</option>
                <option value="normal" selected>Normal (5)</option>
                <option value="good">Good (7)</option>
                <option value="best">Best (9)</option>
              </select>
            </div>
            <div class="field">
              <label>ZIP codec</label>
              <select id="arc-zip-method">
                <option value="deflate" selected>Deflate (Fast / Standard)</option>
                <option value="b_zip2">BZip2</option>
                <option value="lzma">LZMA (High Ratio)</option>
                <option value="xz">XZ</option>
                <option value="store">Store</option>
              </select>
            </div>
            <div class="field">
              <label>Update mode</label>
              <select id="arc-update">
                <option value="add_and_replace">Add and replace files</option>
                <option value="add_and_update">Add and update files</option>
                <option value="freshen_only">Freshen existing files only</option>
              </select>
            </div>
            <div class="field">
              <label>Split to volumes</label>
              <select id="arc-split">
                <option value="">Single volume</option>
                <option value="1048576">1 MB</option>
                <option value="10485760">10 MB (Email)</option>
                <option value="104857600">100 MB</option>
                <option value="734003200">700 MB (CD)</option>
                <option value="4294967296">4 GB (FAT32)</option>
              </select>
            </div>
            <div class="field">
              <label>Encryption password (AES-256)</label>
              <input type="password" id="arc-pw" value="${esc(state.settings.default_password || '')}" placeholder="Leave empty for unencrypted" />
            </div>
            <div class="field">
              <label>Reed-Solomon recovery record (%)</label>
              <input type="number" id="arc-rr" min="0" max="50" value="0" />
            </div>
          </div>
          <div class="check-grid">
            <label class="check-item"><input type="checkbox" id="arc-sfx" /> Create SFX archive (.exe)</label>
            <label class="check-item"><input type="checkbox" id="arc-solid" /> Create solid archive (7Z)</label>
            <label class="check-item"><input type="checkbox" id="arc-test" /> Test archived files after creation</label>
            <label class="check-item"><input type="checkbox" id="arc-lock" /> Lock archive</label>
            <label class="check-item"><input type="checkbox" id="arc-del" /> Delete source files after archiving</label>
            <label class="check-item"><input type="checkbox" id="arc-enc-hdr" /> Encrypt file names (7Z)</label>
          </div>
        </div>

        <div data-tab-pane="files" class="hidden" style="display:flex;flex-direction:column;gap:12px">
          <div class="field">
            <label>Source files / folders (${sources.length} selected)</label>
            <div class="input-row">
              <textarea id="arc-sources" style="min-height:86px">${esc(sources.join('\n'))}</textarea>
            </div>
            <div style="display:flex;gap:8px;margin-top:4px">
              <button class="btn" id="arc-add-files">+ Add Files...</button>
              <button class="btn" id="arc-add-folder">+ Add Folder...</button>
            </div>
          </div>
          <div class="form-grid">
            <div class="field">
              <label>Files to exclude (one glob per line)</label>
              <textarea id="arc-excl" placeholder="*.tmp&#10;*.log&#10;node_modules"></textarea>
            </div>
            <div class="field">
              <label>Store without compression (globs)</label>
              <textarea id="arc-store" placeholder="*.mp4&#10;*.jpg&#10;*.zip"></textarea>
            </div>
          </div>
          <label class="check-item"><input type="checkbox" id="arc-sep" /> Put each selected item into a separate archive</label>
        </div>

        <div data-tab-pane="comment" class="hidden">
          <div class="field">
            <label>Archive comment (ZIP / CINCH)</label>
            <textarea id="arc-cmt" style="min-height:170px" placeholder="Optional notes embedded inside archive..."></textarea>
          </div>
        </div>

        <div data-tab-pane="sfx" class="hidden">
          <div class="form-grid">
            <div class="field full"><label>SFX Window Title</label><input type="text" id="sfx-title" value="Cinch Self-Extracting Archive" /></div>
            <div class="field full"><label>Welcome Prompt</label><input type="text" id="sfx-welcome" value="Choose a folder to extract these files." /></div>
            <div class="field"><label>Default Extract Path</label><input type="text" id="sfx-path" value="." /></div>
            <div class="field"><label>Run After Extraction (optional)</label><input type="text" id="sfx-run" placeholder="setup.exe" /></div>
          </div>
          <div class="check-grid" style="margin-top:10px">
            <label class="check-item"><input type="checkbox" id="sfx-silent" /> Silent extraction (no prompt)</label>
            <label class="check-item"><input type="checkbox" id="sfx-over" checked /> Overwrite existing files</label>
            <label class="check-item"><input type="checkbox" id="sfx-open" checked /> Open folder after extraction</label>
          </div>
        </div>
      `,
      footHtml: `<button class="btn" id="arc-cancel">Cancel</button><button class="btn primary" id="arc-go">Create Archive</button>`,
      onMount: (r) => {
        const outInp = r.querySelector('#arc-out');
        const fmtSel = r.querySelector('#arc-fmt');
        const sfxChk = r.querySelector('#arc-sfx');
        const srcTa = r.querySelector('#arc-sources');

        function syncExt() {
          const cur = outInp.value.trim();
          if (!cur) return;
          const map = { zip: 'zip', cinch: 'cinch', seven_z: '7z', tar_gz: 'tar.gz', tar_bz2: 'tar.bz2', tar_xz: 'tar.xz', tar: 'tar' };
          const ext = sfxChk.checked ? 'exe' : (map[fmtSel.value] || 'zip');
          outInp.value = joinWinPath(dirName(cur), stripExt(baseName(cur)) + '.' + ext);
        }
        fmtSel.onchange = syncExt;
        sfxChk.onchange = syncExt;

        r.querySelector('#arc-profile').onchange = (e) => {
          const p = state.profiles.find(x => x.id === e.target.value);
          if (!p) return;
          fmtSel.value = p.format;
          r.querySelector('#arc-level').value = p.compression_level;
          r.querySelector('#arc-zip-method').value = p.zip_method;
          r.querySelector('#arc-solid').checked = !!p.solid;
          r.querySelector('#arc-rr').value = p.recovery_percent || 0;
          sfxChk.checked = !!p.create_sfx;
          r.querySelector('#arc-lock').checked = !!p.lock_archive;
          r.querySelector('#arc-test').checked = !!p.test_after;
          r.querySelector('#arc-split').value = p.split_volume_bytes ? String(p.split_volume_bytes) : '';
          syncExt();
        };

        r.querySelector('#arc-browse').onclick = async () => {
          const picked = await invoke('pick_save_file', { title: 'Save Archive As', dir: defaultDir, default_name: baseName(outInp.value) });
          if (picked.path) outInp.value = picked.path;
        };

        r.querySelector('#arc-add-files').onclick = async () => {
          const res = await invoke('pick_files', { dir: state.currentDir });
          if (res.paths && res.paths.length) {
            const cur = srcTa.value.trim();
            srcTa.value = (cur ? cur + '\n' : '') + res.paths.join('\n');
          }
        };

        r.querySelector('#arc-add-folder').onclick = async () => {
          const res = await invoke('pick_folder', { title: 'Add Folder to Archive', dir: state.currentDir });
          if (res.path) {
            const cur = srcTa.value.trim();
            srcTa.value = (cur ? cur + '\n' : '') + res.path;
          }
        };

        r.querySelector('#arc-cancel').onclick = closeModal;
        r.querySelector('#arc-go').onclick = async () => {
          const sourceList = srcTa.value.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
          if (!sourceList.length) return toast('Add at least one file or folder to archive.', 'err');
          const splitVal = r.querySelector('#arc-split').value;
          const opts = {
            output_path: outInp.value.trim(),
            source_paths: sourceList,
            base_dir: state.mode === 'disk' ? state.currentDir : null,
            format: fmtSel.value,
            compression_level: r.querySelector('#arc-level').value,
            zip_method: r.querySelector('#arc-zip-method').value,
            password: r.querySelector('#arc-pw').value || null,
            encrypt_headers: r.querySelector('#arc-enc-hdr').checked,
            solid: r.querySelector('#arc-solid').checked,
            create_sfx: sfxChk.checked,
            sfx_config: sfxChk.checked ? {
              title: r.querySelector('#sfx-title').value,
              welcome_text: r.querySelector('#sfx-welcome').value,
              default_path: r.querySelector('#sfx-path').value,
              silent: r.querySelector('#sfx-silent').checked,
              overwrite: r.querySelector('#sfx-over').checked,
              run_after: r.querySelector('#sfx-run').value,
              open_folder_after: r.querySelector('#sfx-open').checked,
            } : null,
            recovery_percent: parseInt(r.querySelector('#arc-rr').value || '0', 10) || 0,
            lock_archive: r.querySelector('#arc-lock').checked,
            test_after: r.querySelector('#arc-test').checked,
            delete_after: r.querySelector('#arc-del').checked,
            split_volume_bytes: splitVal ? parseInt(splitVal, 10) : null,
            comment: r.querySelector('#arc-cmt').value || null,
            update_mode: r.querySelector('#arc-update').value,
            exclude_patterns: r.querySelector('#arc-excl').value.split(/\r?\n/).map(s => s.trim()).filter(Boolean),
            store_only_patterns: r.querySelector('#arc-store').value.split(/\r?\n/).map(s => s.trim()).filter(Boolean),
            separate_archives: r.querySelector('#arc-sep').checked,
          };
          try {
            closeModal();
            const res = await invokeWithProgress(
              'create_archive',
              opts,
              `Creating ${baseName(opts.output_path)}`,
              `Compressing ${sourceList.length} item(s) (${opts.format.toUpperCase()})`
            );
            toast(`Created ${baseName(res.output_paths[0])} (${res.files_added} files, ${res.ratio.toFixed(1)}% ratio, ${res.elapsed_ms} ms)`, 'ok');
            refreshCurrent();
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openExtractModal(archivePath) {
    const defaultDest = state.settings.default_extract_path || joinWinPath(dirName(archivePath), stripExt(baseName(archivePath)));
    const selEntries = state.mode === 'archive' ? getSelectedEntries().map(e => e.path) : [];
    openModal({
      title: 'Extraction Path and Options',
      bodyHtml: `
        <div class="field">
          <label>Destination path (created automatically if missing)</label>
          <div class="input-row">
            <input type="text" id="ex-dest" value="${esc(defaultDest)}" />
            <button class="btn" id="ex-browse">Browse...</button>
          </div>
        </div>
        <div class="form-grid">
          <div class="field">
            <label>Overwrite mode</label>
            <select id="ex-over">
              <option value="overwrite">Overwrite without prompt</option>
              <option value="skip">Skip existing files</option>
              <option value="auto_rename">Rename automatically</option>
            </select>
          </div>
          <div class="field">
            <label>File paths</label>
            <select id="ex-pathmode">
              <option value="relative">Extract relative paths</option>
              <option value="flat">Do not extract paths (Flat)</option>
              <option value="full">Extract full paths</option>
            </select>
          </div>
          <div class="field full">
            <label>Password (if encrypted)</label>
            <input type="password" id="ex-pw" value="${esc(state.settings.default_password || '')}" placeholder="Optional password..." />
          </div>
        </div>
        <div class="check-grid">
          <label class="check-item"><input type="checkbox" id="ex-keep" /> Keep broken files</label>
          <label class="check-item"><input type="checkbox" id="ex-open" checked /> Display files in Explorer</label>
          <label class="check-item"><input type="checkbox" id="ex-del" /> Delete archive after extraction</label>
          <label class="check-item"><input type="checkbox" id="ex-sel" ${selEntries.length ? 'checked' : ''} ${selEntries.length ? '' : 'disabled'} /> Selected items only (${selEntries.length})</label>
        </div>
      `,
      footHtml: `<button class="btn" id="ex-c">Cancel</button><button class="btn primary" id="ex-ok">Extract</button>`,
      onMount: (r) => {
        const destInp = r.querySelector('#ex-dest');
        r.querySelector('#ex-browse').onclick = async () => {
          const p = await invoke('pick_folder', { title: 'Extract Destination', dir: dirName(archivePath) });
          if (p.path) destInp.value = p.path;
        };
        r.querySelector('#ex-c').onclick = closeModal;
        r.querySelector('#ex-ok').onclick = async () => {
          const destTarget = destInp.value.trim();
          const payload = {
            archive_path: archivePath,
            dest_dir: destTarget,
            entries: r.querySelector('#ex-sel').checked ? selEntries : [],
            password: r.querySelector('#ex-pw').value || null,
            overwrite_mode: r.querySelector('#ex-over').value,
            path_mode: r.querySelector('#ex-pathmode').value,
            keep_broken: r.querySelector('#ex-keep').checked,
            open_explorer_after: r.querySelector('#ex-open').checked,
            delete_archive_after: r.querySelector('#ex-del').checked,
            excluded_extensions: state.settings.prohibited_extensions || [],
          };
          closeModal();
          try {
            const res = await invokeWithProgress(
              'extract_archive',
              payload,
              `Extracting ${baseName(archivePath)}`,
              `To: ${destTarget}`
            );
            toast(`Extracted ${res.files_extracted} file(s) (${fmtSize(res.bytes_written)}) in ${res.elapsed_ms} ms`, 'ok');
            if (state.mode === 'disk') refreshCurrent();
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openTestResultModal(res) {
    const ok = res.error_count === 0;
    openModal({
      title: 'Archive Integrity Test Results',
      bodyHtml: `
        <div class="stat-cards">
          <div class="stat-card"><div class="stat-label">Status</div><div class="stat-num" style="color:${ok ? 'var(--success)' : 'var(--danger)'}">${ok ? 'PASSED' : 'FAILED'}</div></div>
          <div class="stat-card"><div class="stat-label">Checked OK</div><div class="stat-num">${res.ok_count} / ${res.total_checked}</div></div>
          <div class="stat-card"><div class="stat-label">Elapsed</div><div class="stat-num">${res.elapsed_ms} ms</div></div>
        </div>
        <div class="info-grid">
          <div class="info-key">Archive</div><div class="info-val mono">${esc(res.archive_path)}</div>
          <div class="info-key">Format</div><div class="info-val">${esc(res.format_label)}</div>
          <div class="info-key">Recovery Record</div><div class="info-val">${res.recovery_verified === null ? 'None' : (res.recovery_verified ? 'Verified OK' : 'CORRUPT')}</div>
        </div>
        ${res.errors.length ? `<div class="result-list">${res.errors.map(e => `<div class="result-row"><span style="color:var(--danger)">${esc(e.entry)}</span><span>${esc(e.message)}</span></div>`).join('')}</div>` : ''}
      `,
      footHtml: `<button class="btn primary" id="tr-ok">Close</button>`,
      onMount: (r) => { r.querySelector('#tr-ok').onclick = closeModal; }
    });
  }

  function openInfoModal(info) {
    openModal({
      title: `Archive Information — ${baseName(info.path)}`,
      bodyHtml: `
        <div class="stat-cards">
          <div class="stat-card"><div class="stat-label">Compression Ratio</div><div class="stat-num">${info.ratio.toFixed(1)}%</div></div>
          <div class="stat-card"><div class="stat-label">Total Size</div><div class="stat-num">${fmtSize(info.total_size)}</div></div>
          <div class="stat-card"><div class="stat-label">Packed Size</div><div class="stat-num">${fmtSize(info.packed_size)}</div></div>
        </div>
        <div class="info-grid">
          <div class="info-key">Format / Version</div><div class="info-val">${esc(info.format_label)} (${esc(info.version_to_extract)})</div>
          <div class="info-key">Host OS</div><div class="info-val">${esc(info.host_os)}</div>
          <div class="info-key">Files / Folders</div><div class="info-val">${info.total_files} files, ${info.total_folders} folders</div>
          <div class="info-key">Archive File Size</div><div class="info-val mono">${Number(info.archive_file_size).toLocaleString()} bytes</div>
          <div class="info-key">SFX Module Size</div><div class="info-val mono">${info.sfx_module_size ? Number(info.sfx_module_size).toLocaleString() + ' bytes' : 'None'}</div>
          <div class="info-key">Encryption</div><div class="info-val">${info.encrypted ? esc(info.encryption_type) : 'None'}</div>
          <div class="info-key">Solid / Locked</div><div class="info-val">${info.solid ? 'Solid' : 'Non-solid'} / ${info.locked ? 'Locked' : 'Unlocked'}</div>
          <div class="info-key">Recovery Record</div><div class="info-val">${info.has_recovery_record ? `Present (${info.recovery_percent}% Reed-Solomon)` : 'Absent'}</div>
          <div class="info-key">Volume</div><div class="info-val">${esc(info.volume_info)}</div>
          <div class="info-key">BLAKE2b (128-bit)</div><div class="info-val mono">${esc(info.blake2_digest)}</div>
          <div class="info-key">SHA-256</div><div class="info-val mono">${esc(info.sha256_digest)}</div>
        </div>
        ${info.comment ? `<div class="field"><label>Main Comment</label><pre class="viewer-pre" style="max-height:110px">${esc(info.comment)}</pre></div>` : ''}
      `,
      footHtml: `<button class="btn" id="inf-copy">Copy SHA-256</button><button class="btn primary" id="inf-ok">Close</button>`,
      onMount: (r) => {
        r.querySelector('#inf-ok').onclick = closeModal;
        r.querySelector('#inf-copy').onclick = () => {
          navigator.clipboard.writeText(info.sha256_digest).catch(() => {});
          toast('SHA-256 copied to clipboard', 'ok');
        };
      }
    });
  }

  async function openViewerModal(archivePath, entryPath, encoding = 'auto') {
    try {
      const data = await invoke('view_file', {
        archive_path: archivePath,
        entry_path: entryPath,
        password: state.settings.default_password || null,
        encoding,
      }, 'Loading preview');

      const body = data.kind === 'image'
        ? `<div class="viewer-img-box"><img src="${data.content}" alt="${esc(data.entry_name)}" /></div>`
        : `<pre class="viewer-pre" id="vw-pre">${esc(data.content)}</pre>`;

      openModal({
        title: `Cinch Viewer — ${data.entry_name} (${fmtSize(data.size)}${data.truncated ? ', first 512 KB' : ''})`,
        widthClass: 'wide',
        bodyHtml: `
          <div class="viewer-toolbar">
            <select id="vw-enc" class="drive-select">
              <option value="auto" ${encoding === 'auto' ? 'selected' : ''}>Auto (${esc(data.encoding)})</option>
              <option value="utf8" ${encoding === 'utf8' ? 'selected' : ''}>UTF-8 Text</option>
              <option value="utf16le" ${encoding === 'utf16le' ? 'selected' : ''}>Unicode (UTF-16LE)</option>
              <option value="win1252" ${encoding === 'win1252' ? 'selected' : ''}>Windows-1252 Text</option>
              <option value="dos" ${encoding === 'dos' ? 'selected' : ''}>DOS Text</option>
              <option value="hex" ${encoding === 'hex' ? 'selected' : ''}>Hexadecimal Dump</option>
            </select>
            ${data.kind !== 'image' ? `
              <label class="check-item"><input type="checkbox" id="vw-wrap" /> Word wrap</label>
              <input type="text" id="vw-find" placeholder="Find text..." style="padding:4px 8px;border:1px solid var(--border-strong);border-radius:6px;background:var(--bg-canvas);color:var(--text);width:190px" />
              <span id="vw-matches" class="mono"></span>
            ` : ''}
          </div>
          ${body}
        `,
        footHtml: `<button class="btn" id="vw-copy">Copy Content</button><button class="btn primary" id="vw-close">Close</button>`,
        onMount: (r) => {
          r.querySelector('#vw-close').onclick = closeModal;
          r.querySelector('#vw-enc').onchange = (e) => openViewerModal(archivePath, entryPath, e.target.value);
          r.querySelector('#vw-copy').onclick = () => {
            navigator.clipboard.writeText(data.content).catch(() => {});
            toast('Copied viewer content', 'ok');
          };
          const wrap = r.querySelector('#vw-wrap');
          const pre = r.querySelector('#vw-pre');
          const findInp = r.querySelector('#vw-find');
          if (wrap && pre) wrap.onchange = (e) => pre.classList.toggle('wrap', e.target.checked);
          if (findInp && pre) {
            findInp.oninput = () => {
              const q = findInp.value;
              if (!q) { r.querySelector('#vw-matches').textContent = ''; return; }
              const count = data.content.toLowerCase().split(q.toLowerCase()).length - 1;
              r.querySelector('#vw-matches').textContent = `${count} match(es)`;
            };
          }
        }
      });
    } catch (err) {
      toast(err.message, 'err');
    }
  }

  function openProtectModal(arcPath) {
    openModal({
      title: 'Protect Archive — Reed-Solomon Recovery Record',
      widthClass: 'narrow',
      bodyHtml: `
        <p style="margin:0;color:var(--text-muted)">Add genuine GF(2&sup8;) Reed-Solomon erasure-coding parity to <strong>${esc(baseName(arcPath))}</strong> so damaged sectors can be mathematically reconstructed bit-for-bit.</p>
        <div class="field">
          <label>Redundancy percentage (3% – 50%)</label>
          <input type="number" id="pr-pct" min="3" max="50" value="10" />
        </div>
        <div class="mono" style="font-size:11.5px;color:var(--text-dim)">For .cinch archives, recovery data is embedded inline. For .zip and other formats, a paired .cinch.rev volume is written to preserve 100% third-party compatibility.</div>
      `,
      footHtml: `<button class="btn" id="pr-c">Cancel</button><button class="btn primary" id="pr-ok">Protect Archive</button>`,
      onMount: (r) => {
        r.querySelector('#pr-c').onclick = closeModal;
        r.querySelector('#pr-ok').onclick = async () => {
          try {
            const pct = parseInt(r.querySelector('#pr-pct').value || '10', 10);
            const res = await invoke('protect_archive', { path: arcPath, percent: pct }, 'Encoding parity');
            closeModal();
            toast(`Protected with ${res.data_shards} data + ${res.parity_shards} parity shards (${fmtSize(res.recovery_bytes)})`, 'ok');
            refreshCurrent();
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openRepairModal(prefill) {
    openModal({
      title: 'Repair Damaged Archive',
      bodyHtml: `
        <p style="margin:0;color:var(--text-muted)">Cinch first attempts bit-exact <strong>Reed-Solomon recovery</strong> (if protected), and automatically falls back to the <strong>Structural ZIP Header Carver &amp; Central Directory Rebuilder</strong>.</p>
        <div class="field">
          <label>Damaged archive path</label>
          <div class="input-row">
            <input type="text" id="rep-src" value="${esc(prefill || '')}" />
            <button class="btn" id="rep-pick-src">Browse...</button>
          </div>
        </div>
        <div class="field">
          <label>Output folder for repaired archive</label>
          <div class="input-row">
            <input type="text" id="rep-out" value="${esc(prefill ? dirName(prefill) : state.currentDir)}" />
            <button class="btn" id="rep-pick-out">Browse...</button>
          </div>
        </div>
        <div id="rep-result" class="hidden"></div>
      `,
      footHtml: `<button class="btn" id="rep-c">Close</button><button class="btn primary" id="rep-go">Repair Now</button>`,
      onMount: (r) => {
        const src = r.querySelector('#rep-src');
        const out = r.querySelector('#rep-out');
        r.querySelector('#rep-pick-src').onclick = async () => {
          const p = await invoke('pick_open_archive');
          if (p.path) { src.value = p.path; if (!out.value) out.value = dirName(p.path); }
        };
        r.querySelector('#rep-pick-out').onclick = async () => {
          const p = await invoke('pick_folder', { title: 'Select Output Folder' });
          if (p.path) out.value = p.path;
        };
        r.querySelector('#rep-c').onclick = closeModal;
        r.querySelector('#rep-go').onclick = async () => {
          try {
            const res = await invoke('repair_archive', { path: src.value.trim(), output_dir: out.value.trim() }, 'Repairing archive');
            const box = r.querySelector('#rep-result');
            box.classList.remove('hidden');
            box.innerHTML = `<div class="stat-card"><strong>Repaired via ${esc(res.method)}</strong><div class="mono" style="margin-top:6px">${esc(res.repaired_path)}</div><ul style="margin:6px 0 0;padding-left:18px">${res.notes.map(n => `<li>${esc(n)}</li>`).join('')}</ul></div>`;
            toast('Archive repaired!', 'ok');
            refreshCurrent();
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openSfxModal(prefill) {
    const isExe = prefill && prefill.toLowerCase().endsWith('.exe');
    openModal({
      title: 'Self-Extracting (SFX) Executable Builder',
      bodyHtml: `
        <div class="field">
          <label>Source ZIP archive (or existing SFX .exe to strip)</label>
          <div class="input-row">
            <input type="text" id="sfx-src" value="${esc(prefill || '')}" />
            <button class="btn" id="sfx-pick">Browse...</button>
          </div>
        </div>
        <div class="form-grid">
          <div class="field full"><label>SFX Dialog Title</label><input type="text" id="sfx-m-title" value="Cinch Self-Extracting Archive" /></div>
          <div class="field full"><label>Welcome Message</label><input type="text" id="sfx-m-welcome" value="Choose a folder to extract the files." /></div>
          <div class="field"><label>Default Path</label><input type="text" id="sfx-m-path" value="." /></div>
          <div class="field"><label>Run After Extract (optional)</label><input type="text" id="sfx-m-run" placeholder="readme.txt" /></div>
        </div>
        <div class="check-grid">
          <label class="check-item"><input type="checkbox" id="sfx-m-silent" /> Silent extraction</label>
          <label class="check-item"><input type="checkbox" id="sfx-m-over" checked /> Overwrite existing</label>
          <label class="check-item"><input type="checkbox" id="sfx-m-open" checked /> Open folder after extraction</label>
        </div>
      `,
      footHtml: `${isExe ? `<button class="btn" id="sfx-strip">Strip SFX &rarr; ZIP</button>` : ''}<button class="btn" id="sfx-c">Cancel</button><button class="btn primary" id="sfx-go">Build Windows SFX (.exe)</button>`,
      onMount: (r) => {
        const src = r.querySelector('#sfx-src');
        r.querySelector('#sfx-pick').onclick = async () => {
          const p = await invoke('pick_open_archive');
          if (p.path) src.value = p.path;
        };
        r.querySelector('#sfx-c').onclick = closeModal;
        const stripBtn = r.querySelector('#sfx-strip');
        if (stripBtn) {
          stripBtn.onclick = async () => {
            try {
              const res = await invoke('strip_sfx', { path: src.value.trim() }, 'Stripping SFX');
              closeModal();
              toast('Stripped SFX -> ' + baseName(res.output_path), 'ok');
              refreshCurrent();
            } catch (err) { toast(err.message, 'err'); }
          };
        }
        r.querySelector('#sfx-go').onclick = async () => {
          try {
            const res = await invoke('convert_to_sfx', {
              path: src.value.trim(),
              config: {
                title: r.querySelector('#sfx-m-title').value,
                welcome_text: r.querySelector('#sfx-m-welcome').value,
                default_path: r.querySelector('#sfx-m-path').value,
                silent: r.querySelector('#sfx-m-silent').checked,
                overwrite: r.querySelector('#sfx-m-over').checked,
                run_after: r.querySelector('#sfx-m-run').value,
                open_folder_after: r.querySelector('#sfx-m-open').checked,
              }
            }, 'Building SFX');
            closeModal();
            toast(`Built SFX: ${baseName(res.output_path)} (${fmtSize(res.total_size)})`, 'ok');
            refreshCurrent();
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openConvertModal() {
    const initial = state.mode === 'archive'
      ? [state.archivePath]
      : getSelectedEntries().filter(e => e.is_archive).map(e => e.path);
    const queue = [...initial];

    openModal({
      title: 'Convert Archives',
      bodyHtml: `
        <div class="field">
          <label>Archives to convert</label>
          <div id="cv-list" class="result-list" style="min-height:80px;max-height:130px"></div>
          <div style="display:flex;gap:8px;margin-top:4px"><button class="btn" id="cv-add">+ Add Archive...</button></div>
        </div>
        <div class="form-grid">
          <div class="field">
            <label>Target format</label>
            <select id="cv-fmt">
              <option value="zip">ZIP</option>
              <option value="cinch">CINCH (with RS recovery)</option>
              <option value="seven_z">7Z (Solid LZMA2)</option>
              <option value="tar_gz">TAR.GZ</option>
              <option value="tar_bz2">TAR.BZ2</option>
              <option value="tar_xz">TAR.XZ</option>
              <option value="sfx_zip">Windows SFX (.exe)</option>
            </select>
          </div>
          <div class="field">
            <label>Compression level</label>
            <select id="cv-lvl">
              <option value="fastest">Fastest</option>
              <option value="normal" selected>Normal</option>
              <option value="best">Best</option>
            </select>
          </div>
          <div class="field">
            <label>Destination folder (blank = same folder)</label>
            <div class="input-row"><input type="text" id="cv-dest" /><button class="btn" id="cv-browse">...</button></div>
          </div>
          <div class="field">
            <label>Lowest allowed savings ratio (% optional)</label>
            <input type="number" id="cv-min" placeholder="Any" />
          </div>
        </div>
        <div class="check-grid">
          <label class="check-item"><input type="checkbox" id="cv-del" /> Delete original archives</label>
          <label class="check-item"><input type="checkbox" id="cv-skip-enc" checked /> Skip encrypted archives</label>
        </div>
      `,
      footHtml: `<button class="btn" id="cv-c">Cancel</button><button class="btn primary" id="cv-go">Convert</button>`,
      onMount: (r) => {
        const listEl = r.querySelector('#cv-list');
        function renderQueue() {
          listEl.innerHTML = queue.length
            ? queue.map((p, i) => `<div class="result-row"><span class="mono">${esc(p)}</span><button class="mini-btn" data-rm="${i}">Remove</button></div>`).join('')
            : `<div style="padding:12px;color:var(--text-dim)">No archives queued. Click "+ Add Archive..."</div>`;
          listEl.querySelectorAll('[data-rm]').forEach(b => b.onclick = () => { queue.splice(Number(b.dataset.rm), 1); renderQueue(); });
        }
        renderQueue();
        r.querySelector('#cv-add').onclick = async () => {
          const p = await invoke('pick_open_archive');
          if (p.path && !queue.includes(p.path)) { queue.push(p.path); renderQueue(); }
        };
        r.querySelector('#cv-browse').onclick = async () => {
          const p = await invoke('pick_folder', { title: 'Converted Archives Folder' });
          if (p.path) r.querySelector('#cv-dest').value = p.path;
        };
        r.querySelector('#cv-c').onclick = closeModal;
        r.querySelector('#cv-go').onclick = async () => {
          if (!queue.length) return toast('Add at least one archive.', 'err');
          const minVal = r.querySelector('#cv-min').value.trim();
          try {
            const res = await invoke('convert_archives', {
              archive_paths: queue,
              target_format: r.querySelector('#cv-fmt').value,
              dest_dir: r.querySelector('#cv-dest').value.trim() || null,
              compression_level: r.querySelector('#cv-lvl').value,
              zip_method: 'deflate',
              password: state.settings.default_password || null,
              delete_originals: r.querySelector('#cv-del').checked,
              skip_encrypted: r.querySelector('#cv-skip-enc').checked,
              lowest_allowed_ratio: minVal ? parseFloat(minVal) : null,
            }, 'Converting archives');
            closeModal();
            toast(`Converted: ${res.succeeded} OK, ${res.skipped} skipped, ${res.failed} failed`, res.failed ? 'err' : 'ok');
            refreshCurrent();
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openFindModal() {
    const area = state.mode === 'archive' ? state.archivePath : state.currentDir;
    openModal({
      title: 'Find Files & Search Inside Archives',
      widthClass: 'wide',
      bodyHtml: `
        <div class="form-grid">
          <div class="field">
            <label>File names to find (wildcards: *, ?)</label>
            <input type="text" id="fn-pat" value="*" />
          </div>
          <div class="field">
            <label>Text or Hex string to find (optional)</label>
            <input type="text" id="fn-txt" placeholder="e.g. TODO or 50 4B 03 04" />
          </div>
          <div class="field full">
            <label>Search area (folder or archive)</label>
            <div class="input-row">
              <input type="text" id="fn-area" value="${esc(area)}" />
              <button class="btn" id="fn-browse">Folder...</button>
            </div>
          </div>
        </div>
        <div class="check-grid">
          <label class="check-item"><input type="checkbox" id="fn-sub" checked /> Search in subfolders</label>
          <label class="check-item"><input type="checkbox" id="fn-arc" checked /> Search inside archives</label>
          <label class="check-item"><input type="checkbox" id="fn-files" checked /> Search regular files</label>
          <label class="check-item"><input type="checkbox" id="fn-case" /> Match case</label>
          <label class="check-item"><input type="checkbox" id="fn-hex" /> Hexadecimal byte search</label>
          <label class="check-item"><input type="checkbox" id="fn-skip" checked /> Skip encrypted entries</label>
        </div>
        <div id="fn-status" style="font-size:12px;color:var(--text-muted)"></div>
        <div id="fn-results" class="result-list hidden"></div>
      `,
      footHtml: `<button class="btn" id="fn-c">Close</button><button class="btn primary" id="fn-go">Search</button>`,
      onMount: (r) => {
        r.querySelector('#fn-browse').onclick = async () => {
          const p = await invoke('pick_folder', { title: 'Search Area' });
          if (p.path) r.querySelector('#fn-area').value = p.path;
        };
        r.querySelector('#fn-c').onclick = closeModal;
        const go = async () => {
          try {
            const matches = await invoke('find_files', {
              search_area: r.querySelector('#fn-area').value.trim(),
              name_pattern: r.querySelector('#fn-pat').value.trim() || '*',
              text_query: r.querySelector('#fn-txt').value,
              match_case: r.querySelector('#fn-case').checked,
              hex_search: r.querySelector('#fn-hex').checked,
              search_subfolders: r.querySelector('#fn-sub').checked,
              search_files: r.querySelector('#fn-files').checked,
              search_archives: r.querySelector('#fn-arc').checked,
              skip_encrypted: r.querySelector('#fn-skip').checked,
              max_results: 400,
            }, 'Searching...');
            r.querySelector('#fn-status').textContent = `Found ${matches.length} matching item(s). Click any result to view or jump.`;
            const box = r.querySelector('#fn-results');
            box.classList.remove('hidden');
            box.innerHTML = matches.map((m, idx) => `
              <div class="result-row" data-idx="${idx}">
                <div style="overflow:hidden;text-overflow:ellipsis">
                  <strong>${m.in_archive ? '[ARC] ' : ''}${esc(m.entry_path)}</strong>
                  <div class="mono" style="font-size:11px">${esc(m.container_path)}${m.snippet ? ' — ' + esc(m.snippet) : ''}</div>
                </div>
                <span class="mono">${fmtSize(m.size)}</span>
              </div>
            `).join('') || `<div style="padding:12px;color:var(--text-dim)">No matches found.</div>`;
            box.querySelectorAll('.result-row[data-idx]').forEach(row => {
              row.onclick = () => {
                const m = matches[Number(row.dataset.idx)];
                closeModal();
                if (m.in_archive) openViewerModal(m.container_path, m.entry_path);
                else openViewerModal(null, m.entry_path);
              };
            });
          } catch (err) { toast(err.message, 'err'); }
        };
        r.querySelector('#fn-go').onclick = go;
      }
    });
  }

  function openReportModal() {
    const src = state.mode === 'archive' ? state.archivePath : state.currentDir;
    openModal({
      title: 'Generate Archive Report',
      widthClass: 'wide',
      bodyHtml: `
        <div class="form-grid">
          <div class="field">
            <label>Output format</label>
            <select id="rp-fmt">
              <option value="html">HTML Report (.html)</option>
              <option value="txt">Plain Text (.txt)</option>
              <option value="csv">CSV Spreadsheet (.csv)</option>
            </select>
          </div>
          <div class="field">
            <label>Sort entries by</label>
            <select id="rp-sort">
              <option value="name">Name</option>
              <option value="size">Original size</option>
              <option value="packed">Packed size</option>
              <option value="date">Modified date</option>
            </select>
          </div>
        </div>
        <div class="check-grid">
          <label class="check-item"><input type="checkbox" id="rp-hdr" checked /> Headers &amp; totals</label>
          <label class="check-item"><input type="checkbox" id="rp-sz" checked /> File size</label>
          <label class="check-item"><input type="checkbox" id="rp-pk" checked /> Packed size</label>
          <label class="check-item"><input type="checkbox" id="rp-dt" checked /> Modified date</label>
          <label class="check-item"><input type="checkbox" id="rp-ck" checked /> CRC32 checksum</label>
        </div>
        <pre id="rp-preview" class="viewer-pre hidden" style="max-height:220px"></pre>
      `,
      footHtml: `<button class="btn" id="rp-copy">Copy</button><button class="btn" id="rp-save">Save to File...</button><button class="btn primary" id="rp-gen">Generate Preview</button>`,
      onMount: (r) => {
        let lastContent = '';
        const makeOpts = (outPath = null) => ({
          source_path: src,
          output_path: outPath,
          format: r.querySelector('#rp-fmt').value,
          include_size: r.querySelector('#rp-sz').checked,
          include_packed: r.querySelector('#rp-pk').checked,
          include_date: r.querySelector('#rp-dt').checked,
          include_checksum: r.querySelector('#rp-ck').checked,
          include_headers: r.querySelector('#rp-hdr').checked,
          sort_by: r.querySelector('#rp-sort').value,
        });
        r.querySelector('#rp-gen').onclick = async () => {
          try {
            const res = await invoke('generate_report', { options: makeOpts(), password: state.settings.default_password || null }, 'Building report');
            lastContent = res.content;
            const pre = r.querySelector('#rp-preview');
            pre.classList.remove('hidden');
            pre.textContent = res.content.slice(0, 15000);
          } catch (err) { toast(err.message, 'err'); }
        };
        r.querySelector('#rp-copy').onclick = () => {
          if (!lastContent) return toast('Click Generate Preview first.', 'err');
          navigator.clipboard.writeText(lastContent).catch(() => {});
          toast('Report copied to clipboard', 'ok');
        };
        r.querySelector('#rp-save').onclick = async () => {
          const fmt = r.querySelector('#rp-fmt').value;
          const p = await invoke('pick_save_file', { title: 'Save Report', default_name: `cinch-report.${fmt}` });
          if (!p.path) return;
          try {
            const res = await invoke('generate_report', { options: makeOpts(p.path), password: state.settings.default_password || null }, 'Saving report');
            toast(`Saved report (${res.entry_count} entries) to ${baseName(p.path)}`, 'ok');
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openBenchmarkModal() {
    openModal({
      title: 'Cinch Compression Benchmark',
      bodyHtml: `
        <p style="margin:0;color:var(--text-muted)">Measures real multi-threaded Deflate compression + decompression throughput and CRC32 hardware integrity across your CPU cores.</p>
        <div class="form-grid">
          <div class="field">
            <label>Worker threads (Logical cores: ${state.logicalCores})</label>
            <input type="number" id="bm-threads" min="1" max="${state.logicalCores}" value="${state.logicalCores}" />
          </div>
          <div class="field">
            <label>Workload intensity (passes per core)</label>
            <input type="number" id="bm-iters" min="1" max="16" value="4" />
          </div>
        </div>
        <div class="stat-cards">
          <div class="stat-card"><div class="stat-label">Resulting Speed</div><div class="stat-num" id="bm-speed">-- KB/s</div></div>
          <div class="stat-card"><div class="stat-label">Single-Thread</div><div class="stat-num" id="bm-st">-- KB/s</div></div>
          <div class="stat-card"><div class="stat-label">Errors Found</div><div class="stat-num" id="bm-err" style="color:var(--success)">0</div></div>
        </div>
        <div class="mono" id="bm-detail" style="color:var(--text-muted)">Press "Run Benchmark" to begin.</div>
      `,
      footHtml: `<button class="btn" id="bm-copy">Copy to Clipboard</button><button class="btn" id="bm-c">Close</button><button class="btn primary" id="bm-run">Run Benchmark</button>`,
      onMount: (r) => {
        let lastSummary = '';
        r.querySelector('#bm-c').onclick = closeModal;
        r.querySelector('#bm-copy').onclick = () => {
          if (!lastSummary) return;
          navigator.clipboard.writeText(lastSummary).catch(() => {});
          toast('Benchmark summary copied', 'ok');
        };
        r.querySelector('#bm-run').onclick = async () => {
          const threads = parseInt(r.querySelector('#bm-threads').value || '4', 10);
          const iterations = parseInt(r.querySelector('#bm-iters').value || '4', 10);
          try {
            const res = await invoke('run_benchmark', { threads, iterations }, 'Benchmarking CPU');
            r.querySelector('#bm-speed').textContent = Math.round(res.speed_kbps).toLocaleString() + ' KB/s';
            r.querySelector('#bm-st').textContent = Math.round(res.single_thread_kbps).toLocaleString() + ' KB/s';
            r.querySelector('#bm-err').textContent = String(res.errors_found);
            const scale = (res.speed_kbps / Math.max(1, res.single_thread_kbps)).toFixed(2);
            lastSummary = `Cinch Benchmark: ${Math.round(res.speed_kbps)} KB/s (${res.threads}/${res.cpu_logical_cores} threads, ${scale}x scaling) | Processed ${res.processed_mb.toFixed(1)} MB in ${res.elapsed_ms} ms | Errors: ${res.errors_found}`;
            r.querySelector('#bm-detail').textContent = lastSummary;
          } catch (err) { toast(err.message, 'err'); }
        };
      }
    });
  }

  function openWizardModal() {
    let choice = 'unpack';
    openModal({
      title: 'Cinch Wizard — Choose Operation',
      bodyHtml: `
        <p style="margin:0;color:var(--text-muted)">Effortless step-by-step assistant — pick what you want to do and Cinch handles the rest.</p>
        <div style="display:flex;flex-direction:column;gap:8px">
          <div class="wizard-choice selected" data-wiz="unpack">
            ${ICONS.extract_to}
            <div><strong>Unpack an archive</strong><div style="font-size:12px;color:var(--text-muted)">Extract ZIP, CINCH, 7Z, RAR, TAR, GZ, XZ, CAB, or ISO cleanly into a folder.</div></div>
          </div>
          <div class="wizard-choice" data-wiz="create">
            ${ICONS.add}
            <div><strong>Create a new archive</strong><div style="font-size:12px;color:var(--text-muted)">Tie files or folders tightly into a compressed ZIP, CINCH (self-healing), 7Z, or SFX.</div></div>
          </div>
          <div class="wizard-choice" data-wiz="protect">
            ${ICONS.repair}
            <div><strong>Protect or repair an archive</strong><div style="font-size:12px;color:var(--text-muted)">Add Reed-Solomon recovery redundancy or salvage a corrupted archive.</div></div>
          </div>
        </div>
      `,
      footHtml: `<button class="btn" id="wz-c">Cancel</button><button class="btn primary" id="wz-next">Next &rarr;</button>`,
      onMount: (r) => {
        r.querySelectorAll('.wizard-choice').forEach(el => {
          el.onclick = () => {
            r.querySelectorAll('.wizard-choice').forEach(x => x.classList.remove('selected'));
            el.classList.add('selected');
            choice = el.dataset.wiz;
          };
        });
        r.querySelector('#wz-c').onclick = closeModal;
        r.querySelector('#wz-next').onclick = async () => {
          closeModal();
          if (choice === 'unpack') {
            const arc = getActiveArchivePath() || (await invoke('pick_open_archive')).path;
            if (arc) openExtractModal(arc);
          } else if (choice === 'create') {
            const sel = state.mode === 'disk' ? getSelectedEntries().map(e => e.path) : [];
            if (sel.length) openAddArchiveModal(sel);
            else {
              const p = await invoke('pick_files', { dir: state.currentDir });
              if (p.paths && p.paths.length) openAddArchiveModal(p.paths);
            }
          } else {
            const arc = getActiveArchivePath() || (await invoke('pick_open_archive')).path;
            if (arc) openRepairModal(arc);
          }
        };
      }
    });
  }

  function openSettingsModal() {
    const s = state.settings;
    const visCols = new Set(s.visible_columns || []);
    const visBtns = new Set(s.toolbar_buttons || []);
    openModal({
      title: 'Cinch Settings',
      widthClass: 'wide',
      tabs: [
        { id: 'ui', label: 'Interface & Themes' },
        { id: 'cols', label: 'Columns & Toolbar' },
        { id: 'sec', label: 'Security & Defaults' },
        { id: 'shell', label: 'Explorer Integration' },
      ],
      bodyHtml: `
        <div data-tab-pane="ui" style="display:flex;flex-direction:column;gap:12px">
          <div class="field">
            <label>Color Theme</label>
            <select id="st-theme">
              <option value="daylight" ${s.theme === 'daylight' ? 'selected' : ''}>Daylight Precision (Light)</option>
              <option value="obsidian" ${s.theme === 'obsidian' ? 'selected' : ''}>Obsidian Forge (Dark)</option>
              <option value="heritage" ${s.theme === 'heritage' ? 'selected' : ''}>Classic Heritage</option>
            </select>
          </div>
          <div class="check-grid">
            <label class="check-item"><input type="checkbox" id="st-tb-lbl" ${s.show_toolbar_labels ? 'checked' : ''} /> Show toolbar button labels</label>
            <label class="check-item"><input type="checkbox" id="st-tree" ${s.show_folder_tree ? 'checked' : ''} /> Show folder tree sidebar</label>
            <label class="check-item"><input type="checkbox" id="st-cmt" ${s.show_comment_pane ? 'checked' : ''} /> Show archive comment drawer</label>
            <label class="check-item"><input type="checkbox" id="st-grid" ${s.show_grid_lines ? 'checked' : ''} /> Show file table grid lines</label>
            <label class="check-item"><input type="checkbox" id="st-exact" ${s.exact_sizes ? 'checked' : ''} /> Display exact sizes in bytes</label>
            <label class="check-item"><input type="checkbox" id="st-arcfirst" ${s.show_archives_first ? 'checked' : ''} /> List archives before regular files</label>
          </div>
        </div>

        <div data-tab-pane="cols" class="hidden" style="display:flex;flex-direction:column;gap:12px">
          <div class="field"><label>Visible File List Columns</label>
            <div class="check-grid" id="st-cols">
              ${ALL_COLUMNS.filter(c => c.id !== 'name').map(c => `<label class="check-item"><input type="checkbox" value="${c.id}" ${visCols.has(c.id) ? 'checked' : ''} /> ${esc(c.label)}</label>`).join('')}
            </div>
          </div>
          <div class="field"><label>Visible Toolbar Buttons</label>
            <div class="check-grid" id="st-btns">
              ${TOOLBAR_CATALOG.filter(b => !b.sep).map(b => `<label class="check-item"><input type="checkbox" value="${b.id}" ${visBtns.has(b.id) ? 'checked' : ''} /> ${esc(b.label)}</label>`).join('')}
            </div>
          </div>
        </div>

        <div data-tab-pane="sec" class="hidden" style="display:flex;flex-direction:column;gap:12px">
          <div class="form-grid">
            <div class="field">
              <label>Default archive format</label>
              <select id="st-fmt">
                <option value="zip" ${s.default_archive_format === 'zip' ? 'selected' : ''}>ZIP</option>
                <option value="cinch" ${s.default_archive_format === 'cinch' ? 'selected' : ''}>CINCH (RS protected)</option>
                <option value="seven_z" ${s.default_archive_format === 'seven_z' ? 'selected' : ''}>7Z</option>
              </select>
            </div>
            <div class="field">
              <label>Default extraction folder</label>
              <input type="text" id="st-exdir" value="${esc(s.default_extract_path || '')}" placeholder="Blank = archive subfolder" />
            </div>
          </div>
          <div class="field">
            <label>Prohibited file types excluded from extraction (one glob per line)</label>
            <textarea id="st-prohib">${esc((s.prohibited_extensions || []).join('\n'))}</textarea>
          </div>
        </div>

        <div data-tab-pane="shell" class="hidden" style="display:flex;flex-direction:column;gap:12px">
          <p style="margin:0;color:var(--text-muted)">Add Cinch to your Windows Explorer right-click menu (<em>Open with Cinch</em>, <em>Add to Archive...</em>, <em>Extract Here</em>) under your user account (<code>HKCU</code> — no Administrator UAC required).</p>
          <div style="display:flex;gap:10px">
            <button class="btn primary" id="sh-install">Install Explorer Context Menu</button>
            <button class="btn" id="sh-uninstall">Remove Context Menu</button>
          </div>
          <div class="mono" style="font-size:12px;color:var(--text-dim)">
            Engine capabilities: SFX Builder (${state.sfxReady ? 'Ready' : 'cinch-sfx.exe missing'}) &bull; RAR Stream Helper (${state.unrarReady ? 'UnRAR detected' : 'Header inspect only'})
          </div>
        </div>
      `,
      footHtml: `<button class="btn" id="st-c">Cancel</button><button class="btn primary" id="st-save">Save Settings</button>`,
      onMount: (r) => {
        r.querySelector('#sh-install').onclick = async () => {
          try { const res = await invoke('shell_install'); toast(res.message, 'ok'); } catch (e) { toast(e.message, 'err'); }
        };
        r.querySelector('#sh-uninstall').onclick = async () => {
          try { const res = await invoke('shell_uninstall'); toast(res.message, 'ok'); } catch (e) { toast(e.message, 'err'); }
        };
        r.querySelector('#st-c').onclick = closeModal;
        r.querySelector('#st-save').onclick = async () => {
          s.theme = r.querySelector('#st-theme').value;
          s.show_toolbar_labels = r.querySelector('#st-tb-lbl').checked;
          s.show_folder_tree = r.querySelector('#st-tree').checked;
          s.show_comment_pane = r.querySelector('#st-cmt').checked;
          s.show_grid_lines = r.querySelector('#st-grid').checked;
          s.exact_sizes = r.querySelector('#st-exact').checked;
          s.show_archives_first = r.querySelector('#st-arcfirst').checked;
          s.visible_columns = ['name', ...[...r.querySelectorAll('#st-cols input:checked')].map(i => i.value)];
          s.toolbar_buttons = [...r.querySelectorAll('#st-btns input:checked')].map(i => i.value);
          s.default_archive_format = r.querySelector('#st-fmt').value;
          s.default_extract_path = r.querySelector('#st-exdir').value.trim();
          s.prohibited_extensions = r.querySelector('#st-prohib').value.split(/\r?\n/).map(x => x.trim()).filter(Boolean);
          await persistSettings();
          renderTable();
          closeModal();
          toast('Settings saved', 'ok');
        };
      }
    });
  }

  function openGroupSelectModal(isSelect) {
    openModal({
      title: isSelect ? 'Select Group' : 'Deselect Group',
      widthClass: 'narrow',
      bodyHtml: `<div class="field"><label>File mask (e.g. *.zip, *.png, report*)</label><input type="text" id="gs-mask" value="*" /></div>`,
      footHtml: `<button class="btn" id="gs-c">Cancel</button><button class="btn primary" id="gs-ok">${isSelect ? 'Select' : 'Deselect'}</button>`,
      onMount: (r) => {
        const inp = r.querySelector('#gs-mask');
        r.querySelector('#gs-c').onclick = closeModal;
        const go = () => {
          const pat = inp.value.trim() || '*';
          const re = new RegExp('^' + pat.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$', 'i');
          for (const e of state.entries) {
            if (re.test(e.name)) {
              if (isSelect) state.selected.add(e.path);
              else state.selected.delete(e.path);
            }
          }
          renderSelectionClasses();
          renderStatus();
          closeModal();
        };
        r.querySelector('#gs-ok').onclick = go;
        inp.onkeydown = (e) => { if (e.key === 'Enter') go(); };
        setTimeout(() => { inp.focus(); inp.select(); }, 30);
      }
    });
  }

  function openPasswordManagerModal() {
    openModal({
      title: 'Default Password & Saved Presets',
      bodyHtml: `
        <div class="field">
          <label>Active session default password (used for opening/extracting/creating archives)</label>
          <input type="password" id="pm-def" value="${esc(state.settings.default_password || '')}" placeholder="Leave empty for none" />
        </div>
        <div class="field">
          <label>Saved password presets</label>
          <div id="pm-list" class="result-list" style="max-height:150px"></div>
        </div>
        <div class="form-grid">
          <div class="field"><label>New label</label><input type="text" id="pm-lbl" placeholder="e.g. Work Backup" /></div>
          <div class="field"><label>Password</label><input type="password" id="pm-val" /></div>
        </div>
      `,
      footHtml: `<button class="btn" id="pm-add">+ Save Preset</button><button class="btn" id="pm-c">Cancel</button><button class="btn primary" id="pm-ok">Apply Default</button>`,
      onMount: (r) => {
        const listEl = r.querySelector('#pm-list');
        function renderList() {
          listEl.innerHTML = state.passwords.length
            ? state.passwords.map((p, i) => `<div class="result-row"><span><strong>${esc(p.label)}</strong></span><div style="display:flex;gap:6px"><button class="mini-btn" data-use="${i}">Use</button><button class="mini-btn" data-del="${i}">Remove</button></div></div>`).join('')
            : `<div style="padding:10px;color:var(--text-dim)">No saved presets yet.</div>`;
          listEl.querySelectorAll('[data-use]').forEach(b => b.onclick = () => {
            r.querySelector('#pm-def').value = state.passwords[Number(b.dataset.use)].password;
          });
          listEl.querySelectorAll('[data-del]').forEach(b => b.onclick = async () => {
            state.passwords.splice(Number(b.dataset.del), 1);
            await invoke('save_passwords', state.passwords);
            renderList();
          });
        }
        renderList();
        r.querySelector('#pm-add').onclick = async () => {
          const label = r.querySelector('#pm-lbl').value.trim();
          const password = r.querySelector('#pm-val').value;
          if (!label || !password) return;
          state.passwords.push({ id: 'pw-' + Date.now(), label, password });
          await invoke('save_passwords', state.passwords);
          r.querySelector('#pm-lbl').value = '';
          r.querySelector('#pm-val').value = '';
          renderList();
        };
        r.querySelector('#pm-c').onclick = closeModal;
        r.querySelector('#pm-ok').onclick = async () => {
          state.settings.default_password = r.querySelector('#pm-def').value;
          await persistSettings();
          closeModal();
          toast(state.settings.default_password ? 'Default password active' : 'Default password cleared', 'ok');
        };
      }
    });
  }

  function openAddFavoriteModal() {
    const path = state.mode === 'archive' ? state.archivePath : state.currentDir;
    openModal({
      title: 'Add to Favorites',
      widthClass: 'narrow',
      bodyHtml: `
        <div class="field"><label>Name</label><input type="text" id="fv-name" value="${esc(baseName(path) || path)}" /></div>
        <div class="field"><label>Path</label><input type="text" id="fv-path" value="${esc(path)}" /></div>
      `,
      footHtml: `<button class="btn" id="fv-c">Cancel</button><button class="btn primary" id="fv-ok">Add</button>`,
      onMount: (r) => {
        r.querySelector('#fv-c').onclick = closeModal;
        r.querySelector('#fv-ok').onclick = async () => {
          state.favorites.push({
            id: 'fav-' + Date.now(),
            name: r.querySelector('#fv-name').value.trim() || 'Favorite',
            path: r.querySelector('#fv-path').value.trim(),
            description: '',
          });
          await invoke('save_favorites', state.favorites);
          renderFavorites();
          closeModal();
          toast('Added to favorites', 'ok');
        };
      }
    });
  }

  function openOrganizeFavoritesModal() {
    openModal({
      title: 'Organize Favorites',
      bodyHtml: `<div id="of-list" class="result-list"></div>`,
      footHtml: `<button class="btn primary" id="of-ok">Done</button>`,
      onMount: (r) => {
        const box = r.querySelector('#of-list');
        function render() {
          box.innerHTML = state.favorites.map((f, i) => `
            <div class="result-row">
              <div><strong>${esc(f.name)}</strong><div class="mono" style="font-size:11px">${esc(f.path)}</div></div>
              <button class="mini-btn" data-rm="${i}">Remove</button>
            </div>
          `).join('') || `<div style="padding:12px;color:var(--text-dim)">No favorites saved.</div>`;
          box.querySelectorAll('[data-rm]').forEach(b => b.onclick = async () => {
            state.favorites.splice(Number(b.dataset.rm), 1);
            await invoke('save_favorites', state.favorites);
            renderFavorites();
            render();
          });
        }
        render();
        r.querySelector('#of-ok').onclick = closeModal;
      }
    });
  }

  async function openLogModal() {
    const logs = await invoke('get_log');
    openModal({
      title: 'Cinch Activity Log',
      widthClass: 'wide',
      bodyHtml: `<div class="result-list" style="max-height:55vh">${logs.slice().reverse().map(l => `
        <div class="result-row">
          <span class="mono" style="color:${l.level === 'error' ? 'var(--danger)' : 'var(--text-dim)'}">[${esc(l.timestamp)}] ${esc(l.operation)}</span>
          <span style="flex:1;margin-left:10px">${esc(l.message)}</span>
        </div>
      `).join('') || `<div style="padding:14px;color:var(--text-dim)">Activity log is empty.</div>`}</div>`,
      footHtml: `<button class="btn" id="lg-clr">Clear Log</button><button class="btn primary" id="lg-ok">Close</button>`,
      onMount: (r) => {
        r.querySelector('#lg-ok').onclick = closeModal;
        r.querySelector('#lg-clr').onclick = async () => {
          await invoke('clear_log');
          closeModal();
          toast('Activity log cleared', 'ok');
        };
      }
    });
  }

  function openHelpModal() {
    openModal({
      title: 'Keyboard Shortcuts & CLI Reference',
      widthClass: 'wide',
      bodyHtml: `
        <div class="info-grid">
          <div class="info-key">Alt+A / Alt+E / Alt+W</div><div class="info-val">Add to Archive / Extract To / Extract Here</div>
          <div class="info-key">Alt+T / Alt+V / Alt+I</div><div class="info-val">Test Archive / Built-in Viewer / Archive Info</div>
          <div class="info-key">Alt+P / Alt+R / Alt+L</div><div class="info-val">Protect (Reed-Solomon) / Repair Archive / Lock Archive</div>
          <div class="info-key">Alt+Q / Alt+X / Alt+G / Alt+B</div><div class="info-val">Convert / Build SFX / Generate Report / Benchmark</div>
          <div class="info-key">Ctrl+O / Ctrl+P / Ctrl+S</div><div class="info-val">Open Archive / Passwords / Settings</div>
          <div class="info-key">Ctrl+H / Ctrl+T / Ctrl+L</div><div class="info-val">Flat Folders View / Folder Tree / Activity Log</div>
          <div class="info-key">F2 / F3 / F5 / Del / Backspace</div><div class="info-val">Rename / Find Files / Refresh / Delete / Up Folder</div>
        </div>
        <pre class="viewer-pre" style="margin-top:8px">CLI Examples:
  cinch a backup.zip ./docs -m5 -pSecret -t     # AES-256 Best ZIP + verify
  cinch a vault.cinch ./data -rr10              # Self-healing CINCH w/ 10% Reed-Solomon
  cinch a pack.7z ./folder -he -pMyPass         # Solid LZMA2 7Z w/ encrypted headers
  cinch x archive.zip ./out                     # Extract with relative paths
  cinch t archive.zip                           # Test CRC32 & recovery record
  cinch r damaged.zip ./repaired                # Repair via RS or ZIP header carver
  cinch s archive.zip installer.exe             # Build standalone Windows SFX .exe
  cinch bench                                   # Multi-core throughput benchmark</pre>
      `,
      footHtml: `<button class="btn primary" id="hp-ok">Got It</button>`,
      onMount: (r) => { r.querySelector('#hp-ok').onclick = closeModal; }
    });
  }

  function openAboutModal() {
    const assets = window.__CINCH_ASSETS__ || {};
    openModal({
      title: 'About Cinch',
      bodyHtml: `
        ${assets.banner ? `<img class="about-banner" src="${assets.banner}" alt="Cinch" />` : ''}
        <div style="display:flex;align-items:center;gap:14px">
          ${assets.icon ? `<img src="${assets.icon}" width="48" height="48" style="object-fit:contain" alt="Cinch" />` : ''}
          <div>
            <div style="font-size:18px;font-weight:800">Cinch v${esc(state.version)}</div>
            <div style="color:var(--text-muted);font-size:12.5px"><em>"Tie it tight. Make it a cinch."</em></div>
          </div>
        </div>
        <p style="margin:4px 0 0;color:var(--text-muted);line-height:1.5">
          Clean-room Rust Windows archive suite supporting ZIP (Deflate/BZip2/LZMA/XZ + AES-256), CINCH (inline GF(2&sup8;) Reed-Solomon recovery), 7Z (solid LZMA2 + AES-256), TAR/GZ/BZ2/XZ/ZST, CAB, ISO, RAR4/RAR5 inspection, multi-volume split archives, structural ZIP repair, real-time extraction/compression progress, and standalone Windows SFX executables.
        </p>
      `,
      footHtml: `<button class="btn primary" id="ab-ok">Close</button>`,
      onMount: (r) => { r.querySelector('#ab-ok').onclick = closeModal; }
    });
  }

  // ---------------- Menubar, Drag-Drop & Keyboard Wiring ----------------
  function closeMenus() {
    document.querySelectorAll('.menu-item.open').forEach(m => m.classList.remove('open'));
  }

  function wireChrome() {
    // Menubar dropdowns
    document.querySelectorAll('.menu-item').forEach(item => {
      const trig = item.querySelector('.menu-trigger');
      trig.addEventListener('click', (e) => {
        e.stopPropagation();
        const wasOpen = item.classList.contains('open');
        closeMenus();
        if (!wasOpen) item.classList.add('open');
      });
      trig.addEventListener('mouseenter', () => {
        if (document.querySelector('.menu-item.open')) {
          closeMenus();
          item.classList.add('open');
        }
      });
    });

    document.querySelectorAll('[data-action]').forEach(btn => {
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        runAction(btn.dataset.action);
      });
    });

    document.addEventListener('click', () => { closeMenus(); hideContextMenu(); });

    // Theme cycler pill
    document.getElementById('btn-theme-cycle').onclick = async () => {
      const order = ['daylight', 'obsidian', 'heritage'];
      const cur = order.indexOf(state.settings.theme || 'daylight');
      state.settings.theme = order[(cur + 1) % order.length];
      await persistSettings();
    };

    // Navigation buttons
    document.getElementById('btn-back').onclick = () => goHistory(-1);
    document.getElementById('btn-forward').onclick = () => goHistory(1);
    document.getElementById('btn-up').onclick = goUp;
    document.getElementById('btn-refresh').onclick = refreshCurrent;
    document.getElementById('btn-close-archive').onclick = () => navigateDisk(dirName(state.archivePath));

    document.getElementById('drive-select').onchange = (e) => navigateDisk(e.target.value);

    const addrInp = document.getElementById('address-input');
    addrInp.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') openPathSmart(addrInp.value.trim());
    });

    const flt = document.getElementById('filter-input');
    const fltClr = document.getElementById('filter-clear');
    flt.oninput = () => {
      state.filterText = flt.value;
      fltClr.classList.toggle('hidden', !flt.value);
      renderTable();
    };
    fltClr.onclick = () => {
      flt.value = '';
      state.filterText = '';
      fltClr.classList.add('hidden');
      renderTable();
    };

    // Resizable sidebar splitter
    const splitter = document.getElementById('sidebar-splitter');
    const sidebar = document.getElementById('sidebar');
    let dragging = false;
    splitter.addEventListener('mousedown', () => { dragging = true; });
    window.addEventListener('mousemove', (e) => {
      if (!dragging) return;
      sidebar.style.width = Math.max(150, Math.min(420, e.clientX)) + 'px';
    });
    window.addEventListener('mouseup', () => { dragging = false; });

    // Global Keyboard Shortcuts (matching WinRAR MENUACC / FILEACC / LISTACC)
    window.addEventListener('keydown', (e) => {
      const modalOpen = !document.getElementById('modal-root').classList.contains('hidden');
      if (e.key === 'Escape') {
        if (modalOpen) closeModal();
        else { closeMenus(); hideContextMenu(); }
        return;
      }
      if (modalOpen) return;
      const inInput = ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
      if (inInput && !e.ctrlKey && !e.altKey) return;

      const k = (e.key || '').toLowerCase();
      if (e.ctrlKey && !e.altKey) {
        const map = { o: 'open_archive', d: 'focus_drive', p: 'passwords', a: 'select_all', f: 'add_favorite', h: 'toggle_flat', t: 'toggle_tree', s: 'settings', l: 'view_log' };
        if (map[k]) { e.preventDefault(); runAction(map[k]); return; }
      }
      if (e.altKey && !e.ctrlKey) {
        if (e.key === 'ArrowLeft') { e.preventDefault(); goHistory(-1); return; }
        if (e.key === 'ArrowRight') { e.preventDefault(); goHistory(1); return; }
        if (e.key === 'ArrowUp') { e.preventDefault(); goUp(); return; }
        const map = { a: 'add', e: 'extract_to', w: 'extract_here', t: 'test', v: 'view', m: 'comment', p: 'protect', l: 'lock', q: 'convert', r: 'repair', x: 'sfx', i: 'info', g: 'report', b: 'benchmark' };
        if (map[k]) { e.preventDefault(); runAction(map[k]); return; }
      }
      if (!e.ctrlKey && !e.altKey) {
        if (e.key === 'F2') { e.preventDefault(); runAction('rename'); }
        else if (e.key === 'F3') { e.preventDefault(); runAction('find'); }
        else if (e.key === 'F5') { e.preventDefault(); refreshCurrent(); }
        else if (e.key === 'Delete') { e.preventDefault(); runAction('delete'); }
        else if (e.key === 'Backspace') { e.preventDefault(); goUp(); }
        else if (e.key === 'Enter') {
          const sel = getSelectedEntries();
          if (sel.length === 1) handleRowOpen(sel[0]);
        } else if (e.code === 'NumpadAdd') { e.preventDefault(); runAction('select_group'); }
        else if (e.code === 'NumpadSubtract') { e.preventDefault(); runAction('deselect_group'); }
        else if (e.code === 'NumpadMultiply') { e.preventDefault(); runAction('invert_selection'); }
      }
    });

    // Native Drag-and-Drop from Windows Explorer
    window.__cinchDrop = async (paths) => {
      if (!paths || !paths.length) return;
      if (paths.length === 1) {
        const chk = await invoke('is_archive_path', { path: paths[0] });
        if (chk.is_archive) {
          navigateArchive(paths[0]);
          return;
        }
      }
      openAddArchiveModal(paths);
    };
  }

  // ---------------- Bootstrap ----------------
  async function init() {
    wireChrome();
    try {
      const boot = await invoke('bootstrap', {}, 'Starting Cinch');
      state.version = boot.version;
      state.settings = boot.settings;
      state.profiles = boot.profiles;
      state.favorites = boot.favorites;
      state.passwords = boot.passwords;
      state.drives = boot.drives;
      state.logicalCores = boot.logical_cores;
      state.sfxReady = boot.sfx_ready;
      state.unrarReady = boot.unrar_ready;

      applySettingsUI();
      renderDrivesAndTree();

      const launch = window.__CINCH_LAUNCH__ || {};
      if (launch.initial_path) {
        await openPathSmart(launch.initial_path);
      } else {
        await navigateDisk(boot.home_dir || 'C:\\');
      }
      if (launch.open_add_for && launch.open_add_for.length) {
        openAddArchiveModal(launch.open_add_for);
      } else if (launch.open_extract_for) {
        openExtractModal(launch.open_extract_for);
      } else if (launch.open_test_for) {
        runAction('test');
      }
    } catch (err) {
      toast('Initialization error: ' + err.message, 'err');
    }
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
