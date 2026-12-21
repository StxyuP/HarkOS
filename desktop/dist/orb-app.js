// HarkOS Orb Commander — 360° The Sims Nested Radial Orbit, Borderless Drag, Smooth Bounds & Live Bus
(() => {
  const stage = document.getElementById('stage');
  const shell = document.getElementById('orbShell');
  const canvas = document.getElementById('orbCanvas');
  const pillBar = document.getElementById('pillBar');
  const capVerb = document.getElementById('capVerb');
  const capDetail = document.getElementById('capDetail');
  const capAction = document.getElementById('capAction');
  const orbitCrumb = document.getElementById('orbitCrumb');
  const arcMenu = document.getElementById('arcMenu');
  const modeCard = document.getElementById('modeCard');
  const cardTitle = document.getElementById('cardTitle');
  const cardBody = document.getElementById('cardBody');
  const cardClose = document.getElementById('cardClose');

  async function callInvoke(cmd, args = {}) {
    if (!window.__TAURI_INTERNALS__?.invoke) {
      return { ok: false, error: 'Tauri runtime not available' };
    }
    try {
      const data = await window.__TAURI_INTERNALS__.invoke(cmd, args);
      return { ok: true, data };
    } catch (err) {
      return { ok: false, error: typeof err === 'string' ? err : (err?.message || String(err)) };
    }
  }
  const callCore = (method, params = {}) => callInvoke('core_call', { method, params });

  function esc(str) {
    return String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  // 3-mode smooth bounds: 'compact' (176x176) | 'orbit' (420x420, 360° centered) | 'card' (488x440)
  // Expand immediately; delay shrink 250ms so exit transitions finish cleanly without snapping.
  let lastMode = 'compact';
  let shrinkTimer = 0;
  let boundsSeq = 0;
  function desiredWindowMode() {
    if (stage.classList.contains('card-open')) return 'card';
    if (stage.classList.contains('arc-open')) return 'orbit';
    if (pillBar.classList.contains('visible')) return 'card';
    return 'compact';
  }
  function applyLayoutClass(mode) {
    stage.classList.toggle('layout-card', mode === 'card');
    stage.classList.toggle('layout-orbit', mode === 'orbit');
  }
  function requestBounds(mode) {
    const seq = ++boundsSeq;
    lastMode = mode;
    callInvoke('set_orb_bounds', { mode }).then((res) => {
      if (seq === boundsSeq && !res.ok) {
        lastMode = '';
      }
    });
  }
  function syncBounds() {
    const next = desiredWindowMode();
    if (next !== 'compact') {
      clearTimeout(shrinkTimer);
      shrinkTimer = 0;
      applyLayoutClass(next);
      if (next !== lastMode) {
        requestBounds(next);
      }
    } else if (lastMode !== 'compact' && !shrinkTimer) {
      shrinkTimer = setTimeout(() => {
        shrinkTimer = 0;
        const still = desiredWindowMode();
        if (still === 'compact' && lastMode !== 'compact') {
          applyLayoutClass('compact');
          requestBounds('compact');
        }
      }, 250);
    }
  }

  // Keep pillBar docked cleanly 10px above the actual rendered height of modeCard.
  function syncPillOffset() {
    if (!stage.classList.contains('card-open')) return;
    requestAnimationFrame(() => {
      const h = modeCard.offsetHeight;
      if (h > 40) stage.style.setProperty('--card-h', `${h}px`);
    });
  }
  if (typeof ResizeObserver === 'function') {
    new ResizeObserver(() => syncPillOffset()).observe(modeCard);
  }

  let pillTimer = 0;
  let currentCapsuleAction = null;
  if (capAction) {
    capAction.addEventListener('click', (e) => {
      e.stopPropagation();
      const fn = currentCapsuleAction;
      currentCapsuleAction = null;
      capAction.hidden = true;
      if (typeof fn === 'function') fn();
    });
  }
  function showCapsule({ verb, detail = '', tone = 'default', duration = 3600, actionLabel = '', onAction = null }) {
    if (!verb && !detail) return;
    if (capVerb) capVerb.textContent = verb || detail;
    if (capDetail) capDetail.textContent = verb ? detail : '';
    if (capAction) {
      if (actionLabel && typeof onAction === 'function') {
        capAction.textContent = actionLabel;
        currentCapsuleAction = onAction;
        capAction.hidden = false;
      } else {
        capAction.hidden = true;
        currentCapsuleAction = null;
      }
    }
    pillBar.classList.toggle('amber', tone === 'amber');
    pillBar.classList.toggle('sky', tone === 'sky');
    pillBar.classList.toggle('rose', tone === 'error');
    pillBar.classList.toggle('cyan', tone === 'cyan');
    pillBar.classList.toggle('emerald', tone === 'emerald');
    syncPillOffset();
    pillBar.classList.add('visible');
    syncBounds();
    clearTimeout(pillTimer);
    if (duration > 0) {
      pillTimer = setTimeout(() => {
        pillBar.classList.remove('visible');
        syncBounds();
      }, duration);
    }
  }
  function showPill(text, tone = 'default', duration = 3600) {
    if (!text) return;
    const parts = String(text).split(/\s+·\s+/);
    showCapsule({
      verb: parts[0],
      detail: parts.slice(1).join(' · '),
      tone,
      duration,
    });
  }

  const engine = window.createOrbEngine(canvas, stage, shell);
  let liveActive = false, liveBusy = false, currentCard = null;
  let orbitPath = []; // [] = Level-1 root ring, ['dictate'] = Level-2 Dictate sub-ring, etc.
  let orbitSwapTimer = 0;

  async function restartLive() {
    if (!liveActive || liveBusy) return;
    liveBusy = true;
    try {
      engine.setMood('working');
      showPill('กำลังเชื่อม Live ใหม่ด้วยค่าล่าสุด...', 'amber', 0);
      await callInvoke('live_stop');
      const res = await callInvoke('live_start', { params: {} });
      if (res.ok) {
        liveActive = true;
        const model = res.data?.model || 'gemini-4-live';
        showPill(`กำลังเชื่อมต่อ ${model}...`, 'amber', 0);
      } else {
        liveActive = false;
        engine.setMood('error');
        showPill(`เชื่อม Live ใหม่ไม่สำเร็จ: ${res.error}`, 'error', 4800);
      }
    } finally {
      liveBusy = false;
    }
  }

  const modes = window.createOrbModes({
    callInvoke,
    callCore,
    showPill,
    esc,
    cardTitle,
    cardBody,
    isLiveActive: () => liveActive,
    restartLive,
    testGhost: runTestGhost,
    testSafety: runTestSafety,
  });

  // ── Data-driven Minimal Nested 360° Orbit (loaded from orbit-menu.json) ──
  let stealthActive = false;
  let feedUnread = false;
  let menuManifest = {
    root: [
      { id: 'live', label: 'Live', dot: 'amber', action: 'toggle_live', state: 'liveActive' },
      { id: 'dictate', label: 'Dictate', dot: 'cyan', submenu: 'dictate' },
      { id: 'capture', label: 'Capture', dot: 'sky', submenu: 'capture' },
      { id: 'feed', label: 'Feed', dot: 'emerald', action: 'open_card:feed', badge: 'feedUnread' },
      { id: 'read', label: 'Read', dot: 'amber', submenu: 'read' },
      { id: 'system', label: 'System', dot: 'default', submenu: 'system' },
    ],
    submenus: {
      dictate: {
        title: 'Dictate',
        items: [
          { id: 'dictate_toggle', label: 'เริ่ม / หยุด', dot: 'amber', action: 'toggle_dictate' },
          { id: 'dictate_smart', label: 'Smart', dot: 'amber', action: 'dictate_mode:smart' },
          { id: 'dictate_verbatim', label: 'Verbatim', dot: 'sky', action: 'dictate_mode:verbatim' },
          { id: 'dictate_translate', label: 'Translate', dot: 'cyan', action: 'dictate_mode:translate' },
          { id: 'dictate_panel', label: 'ตั้งค่า Dictate', dot: 'emerald', action: 'open_card:dictate' },
        ],
      },
      capture: {
        title: 'Capture',
        items: [
          { id: 'cap_desktop', label: 'ทั้งจอ', dot: 'sky', action: 'capture_save:desktop' },
          { id: 'cap_window', label: 'หน้าต่างนี้', dot: 'amber', action: 'capture_save:window' },
          { id: 'cap_cursor', label: 'รอบเมาส์', dot: 'cyan', action: 'capture_save:cursor' },
          { id: 'cap_read_clip', label: 'อ่านคลิปบอร์ด', dot: 'emerald', action: 'read_clipboard' },
        ],
      },
      read: {
        title: 'Read',
        items: [
          { id: 'read_clip', label: 'คลิปบอร์ด', dot: 'amber', action: 'read_clipboard' },
          { id: 'read_next', label: 'ถัดไป', dot: 'sky', action: 'read_next' },
          { id: 'read_prev', label: 'ก่อนหน้า', dot: 'sky', action: 'read_prev' },
          { id: 'read_stop', label: 'หยุดอ่าน', dot: 'rose', action: 'read_stop' },
          { id: 'read_panel', label: 'แผง Read', dot: 'emerald', action: 'open_card:read' },
        ],
      },
      system: {
        title: 'System',
        items: [
          { id: 'sys_bg', label: 'ซ่อนใน Tray', dot: 'sky', action: 'headless_hide' },
          { id: 'sys_stealth', label: 'ซ่อนแชร์จอ', dot: 'cyan', action: 'toggle_stealth', state: 'stealthActive' },
          { id: 'sys_settings', label: 'Settings', dot: 'default', action: 'open_card:settings' },
          { id: 'sys_quit', label: 'Quit', dot: 'rose', danger: true, action: 'quit' },
        ],
      },
    },
  };
  fetch('orbit-menu.json').then((r) => r.ok ? r.json() : null).then((data) => {
    if (data?.root?.length && data?.submenus) menuManifest = data;
  }).catch(() => {});

  function stateFlag(key) {
    if (key === 'liveActive') return liveActive;
    if (key === 'stealthActive') return stealthActive;
    if (key === 'feedUnread') return feedUnread;
    return false;
  }

  async function quickCapture(mode) {
    closeOrbit();
    showCapsule({ verb: 'กำลังแคปหน้าจอ...', detail: mode, tone: 'sky', duration: 0 });
    const res = await callCore('tool.call', {
      name: 'act',
      args: { action: 'system', op: 'screenshot_save', value: mode, open: true },
    });
    if (res.ok && !res.data?.error) {
      showCapsule({
        verb: 'แคปหน้าจอเสร็จแล้ว',
        detail: res.data?.path ? res.data.path.split(/[\\/]/).pop() : mode,
        tone: 'emerald',
        duration: 4200,
        actionLabel: 'เปิดโฟลเดอร์',
        onAction: () => {
          if (res.data?.path) {
            callCore('tool.call', { name: 'act', args: { action: 'system', op: 'reveal', target: res.data.path } });
          }
        },
      });
    } else {
      showCapsule({ verb: 'แคปหน้าจอไม่สำเร็จ', detail: res.data?.error || res.error || '', tone: 'error', duration: 4000 });
    }
  }

  function enterHeadlessMode() {
    closeOrbit();
    closeCard();
    engine.pause();
    callInvoke('toggle_native_orb', { enabled: false });
  }

  function runMenuAction(action) {
    if (!action) return;
    if (action === 'toggle_live') { closeOrbit(); return toggleLive(); }
    if (action === 'toggle_dictate') return toggleDictate();
    if (action.startsWith('dictate_mode:')) return quickDictateMode(action.split(':')[1]);
    if (action.startsWith('capture_save:')) return quickCapture(action.split(':')[1]);
    if (action.startsWith('open_card:')) {
      const card = action.split(':')[1];
      if (card === 'feed') feedUnread = false;
      return openCard(card);
    }
    if (action === 'read_clipboard') return quickRead({ action: 'start', source: 'clipboard', speak: 'local' }, 'กำลังอ่านจากคลิปบอร์ด...');
    if (action === 'read_next') return quickRead({ action: 'next', speak: 'local' }, 'อ่านย่อหน้าถัดไป');
    if (action === 'read_prev') return quickRead({ action: 'previous', speak: 'local' }, 'ย้อนกลับย่อหน้าก่อนหน้า');
    if (action === 'read_stop') return quickRead({ action: 'stop' }, 'หยุดอ่านแล้ว');
    if (action === 'toggle_stealth') return quickStealth();
    if (action === 'headless_hide') return enterHeadlessMode();
    if (action === 'quit') return callInvoke('quit_app');
  }

  function getOrbitNodes(path) {
    const key = path[path.length - 1] || '';
    if (key && menuManifest.submenus?.[key]) {
      const sub = menuManifest.submenus[key];
      const mapped = (sub.items || []).map((item) => ({
        id: item.id,
        label: item.label,
        dot: item.dot,
        active: item.state ? stateFlag(item.state) : false,
        badge: item.badge ? stateFlag(item.badge) : false,
        danger: Boolean(item.danger),
        children: Boolean(item.submenu),
        run: () => item.submenu ? enterSubRing(item.submenu) : runMenuAction(item.action),
      }));
      mapped.push({ id: 'back', label: '‹ กลับ', back: true, run: () => stepOrbitBack() });
      return { title: sub.title || key, nodes: mapped };
    }
    const rootNodes = (menuManifest.root || []).map((item) => ({
      id: item.id,
      label: item.state === 'liveActive' && liveActive ? 'Live · ON' : item.label,
      dot: item.dot,
      active: item.state ? stateFlag(item.state) : false,
      badge: item.badge ? stateFlag(item.badge) : false,
      danger: Boolean(item.danger),
      children: Boolean(item.submenu),
      run: () => item.submenu ? enterSubRing(item.submenu) : runMenuAction(item.action),
    }));
    return { title: '', nodes: rootNodes };
  }

  function renderOrbitRing() {
    clearTimeout(orbitSwapTimer);
    const { title, nodes } = getOrbitNodes(orbitPath);
    const count = nodes.length;
    const radius = count >= 6 ? 118 : 112;
    const startDeg = -90; // 12 o'clock top
    stage.classList.toggle('sub-ring', orbitPath.length > 0);
    if (orbitCrumb) orbitCrumb.textContent = title;

    arcMenu.innerHTML = '';
    nodes.forEach((item, idx) => {
      const deg = startDeg + (360 / count) * idx;
      const rad = (deg * Math.PI) / 180;
      const tx = Math.cos(rad) * radius;
      const ty = Math.sin(rad) * radius;

      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'arc-btn';
      btn.setAttribute('role', 'menuitem');
      btn.setAttribute('aria-label', item.label);
      if (item.active) btn.classList.add('active');
      if (item.back) btn.classList.add('is-back');
      if (item.danger) btn.classList.add('is-danger');
      btn.style.setProperty('--tx', `${tx.toFixed(1)}px`);
      btn.style.setProperty('--ty', `${ty.toFixed(1)}px`);
      btn.style.setProperty('--delay', `${idx * 22}ms`);

      const dotHtml = item.back
        ? ''
        : `<span class="dot ${item.dot && item.dot !== 'default' ? `dot-${item.dot}` : ''}"></span>`;
      const badgeHtml = item.badge ? '<span class="arc-badge"></span>' : '';
      const chevHtml = item.children ? '<span class="chev">›</span>' : '';
      btn.innerHTML = `${dotHtml}<span>${esc(item.label)}</span>${badgeHtml}${chevHtml}`;

      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        item.run();
      });
      arcMenu.appendChild(btn);
    });

    // Trigger staggered spring fan-out on next paint frame
    requestAnimationFrame(() => {
      arcMenu.querySelectorAll('.arc-btn').forEach((b) => b.classList.add('in'));
    });
  }

  function enterSubRing(subKey) {
    engine.triggerShock();
    arcMenu.querySelectorAll('.arc-btn').forEach((b) => b.classList.remove('in'));
    orbitPath = [...orbitPath, subKey];
    clearTimeout(orbitSwapTimer);
    orbitSwapTimer = setTimeout(() => renderOrbitRing(), 120);
  }

  function stepOrbitBack() {
    if (!orbitPath.length) {
      closeOrbit();
      return;
    }
    engine.triggerShock();
    arcMenu.querySelectorAll('.arc-btn').forEach((b) => b.classList.remove('in'));
    orbitPath = orbitPath.slice(0, -1);
    clearTimeout(orbitSwapTimer);
    orbitSwapTimer = setTimeout(() => renderOrbitRing(), 120);
  }

  function openOrbit() {
    if (currentCard) {
      currentCard = null;
      modes.cancel?.();
      stage.classList.remove('card-open');
    }
    pillBar.classList.remove('visible');
    orbitPath = [];
    stage.classList.add('arc-open');
    syncBounds();
    renderOrbitRing();
  }

  function closeOrbit() {
    clearTimeout(orbitSwapTimer);
    orbitPath = [];
    stage.classList.remove('arc-open', 'sub-ring');
    arcMenu.querySelectorAll('.arc-btn').forEach((b) => b.classList.remove('in'));
    syncBounds();
  }

  function toggleOrbit() {
    if (stage.classList.contains('arc-open')) {
      if (orbitPath.length > 0) stepOrbitBack();
      else closeOrbit();
    } else {
      openOrbit();
    }
  }

  function closeCard() {
    currentCard = null;
    modes.cancel?.();
    stage.classList.remove('card-open');
    syncBounds();
  }

  async function openCard(mode) {
    const handler = modes[mode];
    if (!handler) return;
    closeOrbit();
    currentCard = mode;
    stage.classList.add('card-open');
    syncBounds();
    const out = await handler();
    syncPillOffset();
    return out;
  }

  // Quick actions invoked directly from Level-2 Sims Sub-Rings
  async function quickDictateMode(mode) {
    closeOrbit();
    // Omit targetLang/style so existing user language & formatting preferences are preserved.
    const res = await callInvoke('set_dictate_prefs', { mode });
    if (res.ok) {
      const tone = mode === 'translate' ? 'cyan' : (mode === 'verbatim' ? 'default' : 'amber');
      showPill(`ตั้งค่า Dictate เป็นโหมด ${mode.toUpperCase()} แล้ว`, tone, 2600);
    }
  }
  async function quickRead(args, okLabel) {
    closeOrbit();
    const r = await callCore('tool.call', { name: 'read_aloud', args });
    if (r.ok && !r.data?.error) showPill(okLabel || r.data?.title || 'Read Aloud OK', 'amber', 2600);
    else showPill(r.data?.error || r.error || 'อ่านไม่สำเร็จ', 'error', 3400);
  }
  async function quickStealth() {
    closeOrbit();
    const r = await callInvoke('set_stealth_mode', {});
    if (r.ok) {
      stealthActive = Boolean(r.data);
      showCapsule({
        verb: stealthActive ? 'ซ่อนจากการแชร์จอแล้ว' : 'เลิกซ่อนจากการแชร์จอ',
        detail: stealthActive ? 'ตาพี่ยังเห็นปกติ แต่ OBS/Meet จะไม่เห็น' : '',
        tone: stealthActive ? 'cyan' : 'default',
        duration: 2800,
      });
    }
  }
  async function runTestGhost() {
    const res = await callInvoke('ghost_cursor_move', {
      x: Math.round(window.screen.width * 0.45),
      y: Math.round(window.screen.height * 0.45),
      label: 'Ready',
      mood: liveActive ? 'sky' : 'amber',
      click: true,
      physical: false,
    });
    if (!res.ok) showPill(`Ghost Cursor ผิดพลาด: ${res.error}`, 'error', 3200);
  }
  async function runTestSafety() {
    showPill('กำลังทดสอบ Decisions API...', 'sky', 2000);
    const res = await callInvoke('test_safety_reviewer', { command: 'git status' });
    const d = res.ok ? res.data : null;
    if (d?.ok) {
      const score = typeof d.p_readonly === 'number'
        ? `P(safe)=${(d.p_readonly * 100).toFixed(0)}%`
        : (d.safe ? 'SAFE' : 'BLOCK');
      showPill(`${d.model} OK · ${score} · ${d.latency_ms}ms`, 'amber', 3800);
    } else {
      showPill(`Safety Gate ผิดพลาด: ${d?.error || res.error || 'unknown'}`, 'error', 4200);
    }
  }
  function quickTestGhost() { closeOrbit(); return runTestGhost(); }
  function quickTestSafety() { closeOrbit(); return runTestSafety(); }

  async function toggleLive() {
    if (liveBusy) return;
    liveBusy = true;
    engine.triggerShock();
    try {
      if (!liveActive) {
        engine.setMood('working');
        showPill('กำลังเชื่อมต่อ Gemini Live...', 'amber', 0);
        const res = await callInvoke('live_start', { params: {} });
        if (res.ok) {
          liveActive = true;
          const model = res.data?.model || 'gemini-4-live';
          showPill(`กำลังเชื่อมต่อ ${model}... รอสัญญาณพร้อมฟัง`, 'amber', 0);
        } else {
          engine.setMood('error');
          showPill(`เริ่ม Live ไม่สำเร็จ: ${res.error}`, 'error', 4800);
          setTimeout(() => { if (!liveActive) engine.setMood('idle'); }, 2600);
        }
      } else {
        showPill('กำลังวางสาย...', 'default', 0);
        const res = await callInvoke('live_stop');
        liveActive = false;
        engine.setMood('idle');
        showPill(res.ok ? 'วางสายแล้ว' : `หยุด Live ผิดพลาด: ${res.error}`, res.ok ? 'default' : 'error', 2200);
      }
    } finally {
      liveBusy = false;
    }
  }

  // Borderless Win32 SetWindowPos drag (>4px -> move_orb_by, ZERO rectangular DWM drag box!) vs click -> toggleLive
  let downScreenX = 0, downScreenY = 0, lastScreenX = 0, lastScreenY = 0;
  let pointerDown = false, didDrag = false, activePointerId = -1;
  let pendingDx = 0, pendingDy = 0, dragRaf = 0;

  function flushDrag() {
    dragRaf = 0;
    if (pendingDx === 0 && pendingDy === 0) return;
    const dx = pendingDx, dy = pendingDy;
    pendingDx = 0; pendingDy = 0;
    callInvoke('move_orb_by', { dx, dy });
  }

  shell.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    pointerDown = true;
    didDrag = false;
    activePointerId = e.pointerId;
    downScreenX = lastScreenX = e.screenX;
    downScreenY = lastScreenY = e.screenY;
    try { shell.setPointerCapture(e.pointerId); } catch (_) {}
  });
  shell.addEventListener('pointermove', (e) => {
    if (!pointerDown) return;
    const sx = e.screenX, sy = e.screenY;
    if (!didDrag) {
      if (Math.hypot(sx - downScreenX, sy - downScreenY) <= 4) return;
      didDrag = true;
      shell.classList.add('dragging');
      if (stage.classList.contains('arc-open')) closeOrbit();
    }
    const dpr = window.devicePixelRatio || 1;
    const dx = Math.round((sx - lastScreenX) * dpr);
    const dy = Math.round((sy - lastScreenY) * dpr);
    if (dx !== 0 || dy !== 0) {
      lastScreenX += dx / dpr;
      lastScreenY += dy / dpr;
      pendingDx += dx;
      pendingDy += dy;
      if (!dragRaf) dragRaf = requestAnimationFrame(flushDrag);
    }
  });
  function finishPointer(e) {
    if (!pointerDown) return;
    pointerDown = false;
    if (activePointerId >= 0) {
      try { shell.releasePointerCapture(activePointerId); } catch (_) {}
      activePointerId = -1;
    }
    if (dragRaf) { cancelAnimationFrame(dragRaf); flushDrag(); }
    shell.classList.remove('dragging');
    if (e.type === 'pointercancel' || e.button !== 0 || didDrag) return;
    if (currentCard) { closeCard(); return; }
    if (stage.classList.contains('arc-open')) { closeOrbit(); return; }
    toggleLive();
  }
  shell.addEventListener('pointerup', finishPointer);
  shell.addEventListener('pointercancel', finishPointer);

  shell.addEventListener('contextmenu', (e) => { e.preventDefault(); toggleOrbit(); });
  cardClose.addEventListener('click', closeCard);

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (currentCard) closeCard();
      else if (orbitPath.length > 0) stepOrbitBack();
      else closeOrbit();
    }
  });

  let dictateBusy = false;
  async function toggleDictate() {
    if (dictateBusy) return;
    dictateBusy = true;
    closeOrbit();
    engine.triggerShock();
    try {
      const st = await callInvoke('dictate_status');
      const active = Boolean(st.ok && st.data?.active);
      if (!active) {
        engine.setMood('working');
        showPill('กำลังเปิด Live Dictate...', 'amber', 0);
        const res = await callInvoke('dictate_start', { autoType: true });
        if (res.ok) {
          engine.setMood('listening');
          const m = res.data?.mode || 'smart';
          const st = res.data?.style || 'smart';
          const lang = String(res.data?.target_lang || 'en').toUpperCase();
          const tone = m === 'translate' ? 'cyan' : (m === 'verbatim' ? 'default' : 'amber');
          const styleTag = st === 'natural' ? ' · Natural' : (st === 'formal' ? ' · Formal' : '');
          const badge = m === 'translate' ? `● Translate → ${lang}` : (m === 'verbatim' ? '● Verbatim' : `● Smart${styleTag}`);
          showPill(`${badge} · พูดได้เลย (Alt+Shift+D หยุด)`, tone, 3200);
        } else {
          engine.setMood('error');
          showPill(`เปิด Dictate ไม่สำเร็จ: ${res.error}`, 'error', 4200);
          setTimeout(() => { if (!liveActive) engine.setMood('idle'); }, 2200);
        }
      } else {
        await callInvoke('dictate_stop');
        if (!liveActive) engine.setMood('idle');
        showPill('ปิด Live Dictate แล้ว', 'default', 2200);
      }
      if (currentCard === 'dictate') { await modes.dictate(); syncPillOffset(); }
    } finally {
      dictateBusy = false;
    }
  }

  window.addEventListener('hark:toggle-live', () => toggleLive());
  window.addEventListener('hark:toggle-dictate', () => toggleDictate());
  function classifyDroppedFile(path) {
    const ext = (String(path || '').split('.').pop() || '').toLowerCase();
    if (['png', 'jpg', 'jpeg', 'webp', 'bmp', 'gif'].includes(ext)) return 'image';
    if (['txt', 'md', 'pdf', 'log', 'json', 'csv', 'rs', 'js', 'ts', 'py', 'html', 'css', 'toml'].includes(ext)) return 'text';
    return 'other';
  }

  function openDropActionCard(filePath) {
    const name = String(filePath).split(/[\\/]/).pop() || filePath;
    const kind = classifyDroppedFile(filePath);
    closeOrbit();
    currentCard = 'drop';
    stage.classList.add('card-open');
    syncBounds();
    cardTitle.textContent = kind === 'image' ? 'ไฟล์รูปภาพ' : (kind === 'text' ? 'เอกสาร / โค้ด' : 'ไฟล์ที่วาง');
    const actions = kind === 'image'
      ? [
          { id: 'dropOpen', label: 'เปิดดูภาพ', cls: 'btn-primary', run: () => callCore('tool.call', { name: 'act', args: { action: 'open', target: filePath } }) },
          { id: 'dropCopy', label: 'คัดลอก path', cls: 'btn-mini', run: () => callCore('tool.call', { name: 'act', args: { action: 'system', op: 'copy', value: filePath } }) },
          { id: 'dropReveal', label: 'แสดงในโฟลเดอร์', cls: 'btn-mini', run: () => callCore('tool.call', { name: 'act', args: { action: 'system', op: 'reveal', target: filePath } }) },
        ]
      : kind === 'text'
      ? [
          { id: 'dropRead', label: 'อ่านออกเสียง', cls: 'btn-primary', run: () => callCore('tool.call', { name: 'read_aloud', args: { action: 'start', source: filePath, speak: 'local' } }) },
          { id: 'dropOpen', label: 'เปิดไฟล์', cls: 'btn-mini', run: () => callCore('tool.call', { name: 'act', args: { action: 'open', target: filePath } }) },
          { id: 'dropReveal', label: 'แสดงในโฟลเดอร์', cls: 'btn-mini', run: () => callCore('tool.call', { name: 'act', args: { action: 'system', op: 'reveal', target: filePath } }) },
        ]
      : [
          { id: 'dropOpen', label: 'เปิดไฟล์', cls: 'btn-primary', run: () => callCore('tool.call', { name: 'act', args: { action: 'open', target: filePath } }) },
          { id: 'dropReveal', label: 'แสดงในโฟลเดอร์', cls: 'btn-mini', run: () => callCore('tool.call', { name: 'act', args: { action: 'system', op: 'reveal', target: filePath } }) },
        ];
    cardBody.innerHTML = `
      <div class="card-section">
        <div class="row-title">${esc(name)}</div>
        <div class="row-sub">${esc(filePath)}</div>
      </div>
      ${actions.map((a) => `<button type="button" class="${a.cls}" id="${a.id}">${esc(a.label)}</button>`).join('')}`;
    actions.forEach((a) => {
      const btn = document.getElementById(a.id);
      if (btn) {
        btn.onclick = async () => {
          btn.disabled = true;
          const res = await a.run();
          if (res.ok && !res.data?.error) {
            closeCard();
            showCapsule({ verb: 'ทำตามคำสั่งแล้ว', detail: name, tone: 'emerald', duration: 2800 });
          } else {
            showCapsule({ verb: 'ทำไม่สำเร็จ', detail: res.data?.error || res.error || '', tone: 'error', duration: 3600 });
            btn.disabled = false;
          }
        };
      }
    });
    syncPillOffset();
  }

  window.addEventListener('hark:native-drop', (e) => {
    const files = e.detail || [];
    if (files.length > 0) openDropActionCard(files[0]);
  });
  window.addEventListener('hark:core-event', (e) => {
    const d = e.detail || {};
    engine.resume?.();
    if (d.status) engine.setMood(d.status);
    if (d.kind === 'connected' || d.kind === 'live') {
      liveActive = true;
    } else if (d.kind === 'live_stopped' || d.kind === 'disconnected') {
      liveActive = false;
    } else if (d.kind === 'stealth_changed') {
      stealthActive = Boolean(d.stealth);
    } else if (d.kind === 'proactive_event') {
      feedUnread = true;
      showCapsule({
        verb: d.event_kind === 'handoff_paused' ? 'รอพี่จัดการต่อ' : (d.step || 'แจ้งเตือน'),
        detail: d.detail || '',
        tone: d.tone || 'amber',
        duration: 6000,
        actionLabel: 'ดู Feed',
        onAction: () => { feedUnread = false; openCard('feed'); },
      });
      if (currentCard === 'feed') modes.feed();
      return;
    }
    const line = d.detail || d.step || '';
    if (line) {
      const tone = d.tone || (d.status === 'error' ? 'error' : (d.status === 'listening' ? 'amber' : 'default'));
      const dur = d.status === 'idle' ? 2200 : 4200;
      showPill(line, tone, dur);
    }
    if (currentCard === 'feed' && (d.kind === 'receipt' || d.kind === 'tool_done')) modes.feed();
    if (currentCard === 'dictate' && (d.kind === 'dictate_interim' || d.kind === 'dictate_confirmed' || d.kind === 'dictate_learned' || d.kind === 'dictate_status' || d.kind === 'dictate_stopped')) {
      const box = document.getElementById('dictateLiveBox');
      if (box && d.detail) box.textContent = d.detail;
      if (d.kind === 'dictate_stopped' || d.kind === 'dictate_learned') modes.dictate();
    }
  });

  // Capture any uncaught JS error to runtime log
  window.addEventListener('error', (e) => {
    callInvoke('report_client_diag', { event: 'js_error', detail: `${e.message} @ ${e.filename}:${e.lineno}` });
  });
  window.addEventListener('unhandledrejection', (e) => {
    callInvoke('report_client_diag', { event: 'promise_rejection', detail: String(e.reason || 'unknown') });
  });

  // Render frame 1 while hidden, then reveal the transparent window + fade Orb in (zero startup white flash).
  engine.start();
  requestAnimationFrame(() => {
    callInvoke('orb_ready_show').finally(() => {
      requestAnimationFrame(() => stage.classList.add('orb-ready'));
    });
    try {
      callInvoke('report_client_diag', {
        event: 'orb_ready',
        detail: `canvas=${canvas.width}x${canvas.height} tauri=${Boolean(window.__TAURI_INTERNALS__?.invoke)}`,
      });
    } catch (err) {
      callInvoke('report_client_diag', { event: 'orb_probe_err', detail: String(err) });
    }
  });
  (async () => {
    const [st, stMode] = await Promise.all([callInvoke('live_status'), callInvoke('get_stealth_mode')]);
    if (stMode.ok) stealthActive = Boolean(stMode.data);
    callInvoke('report_client_diag', { event: 'live_status', detail: JSON.stringify(st) });
    if (st.ok && st.data?.active) {
      liveActive = true;
      engine.setMood('listening');
    } else {
      showCapsule({
        verb: 'HarkOS พร้อมแล้ว',
        detail: 'คลิกซ้ายคุย · คลิกขวาเปิดวงโคจรเมนู',
        tone: 'amber',
        duration: 3200,
      });
    }
  })();
})();
