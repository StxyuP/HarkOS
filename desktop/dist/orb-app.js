// HarkOS Orb Commander — 360° The Sims Nested Radial Orbit, Borderless Drag, Smooth Bounds & Live Bus
(() => {
  const stage = document.getElementById('stage');
  const shell = document.getElementById('orbShell');
  const canvas = document.getElementById('orbCanvas');
  const pillBar = document.getElementById('pillBar');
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
  function desiredWindowMode() {
    if (stage.classList.contains('card-open') || pillBar.classList.contains('visible')) return 'card';
    if (stage.classList.contains('arc-open')) return 'orbit';
    return 'compact';
  }
  function applyLayoutClass(mode) {
    stage.classList.toggle('layout-card', mode === 'card');
    stage.classList.toggle('layout-orbit', mode === 'orbit');
  }
  function syncBounds() {
    const next = desiredWindowMode();
    if (next !== 'compact') {
      clearTimeout(shrinkTimer);
      shrinkTimer = 0;
      applyLayoutClass(next);
      if (next !== lastMode) {
        lastMode = next;
        callInvoke('set_orb_bounds', { mode: next });
      }
    } else if (lastMode !== 'compact' && !shrinkTimer) {
      shrinkTimer = setTimeout(() => {
        shrinkTimer = 0;
        const still = desiredWindowMode();
        if (still === 'compact' && lastMode !== 'compact') {
          lastMode = 'compact';
          applyLayoutClass('compact');
          callInvoke('set_orb_bounds', { mode: 'compact' });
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
  function showPill(text, tone = 'default', duration = 3600) {
    if (!text) return;
    pillBar.textContent = text;
    pillBar.classList.toggle('amber', tone === 'amber');
    pillBar.classList.toggle('sky', tone === 'sky');
    pillBar.classList.toggle('rose', tone === 'error');
    pillBar.classList.toggle('cyan', tone === 'cyan');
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

  // ── The Sims Nested 360° Radial Orbit Menu Tree ──
  function getOrbitNodes(path) {
    const key = path[path.length - 1] || 'root';
    if (key === 'dictate') {
      return [
        { id: 'dictate_toggle', label: 'เริ่ม / หยุด', dot: 'amber', run: () => toggleDictate() },
        { id: 'dictate_smart', label: 'Smart', dot: 'amber', run: () => quickDictateMode('smart') },
        { id: 'dictate_verbatim', label: 'Verbatim', dot: 'sky', run: () => quickDictateMode('verbatim') },
        { id: 'dictate_translate', label: 'Translate', dot: 'cyan', run: () => quickDictateMode('translate') },
        { id: 'dictate_panel', label: 'แผง Dictate', dot: 'emerald', run: () => openCard('dictate') },
        { id: 'back', label: '‹ กลับ', back: true, run: () => stepOrbitBack() },
      ];
    }
    if (key === 'read') {
      return [
        { id: 'read_clip', label: '▶ คลิปบอร์ด', dot: 'amber', run: () => quickRead({ action: 'start', source: 'clipboard', speak: 'local' }, 'กำลังอ่านจากคลิปบอร์ด...') },
        { id: 'read_next', label: 'ถัดไป →', dot: 'sky', run: () => quickRead({ action: 'next', speak: 'local' }, 'อ่านย่อหน้าถัดไป') },
        { id: 'read_stop', label: '■ หยุดอ่าน', dot: 'rose', run: () => quickRead({ action: 'stop' }, 'หยุดอ่านแล้ว') },
        { id: 'read_prev', label: '← ก่อนหน้า', dot: 'sky', run: () => quickRead({ action: 'previous', speak: 'local' }, 'ย้อนกลับย่อหน้าก่อนหน้า') },
        { id: 'read_panel', label: 'แผง Read', dot: 'emerald', run: () => openCard('read') },
        { id: 'back', label: '‹ กลับ', back: true, run: () => stepOrbitBack() },
      ];
    }
    if (key === 'system') {
      return [
        { id: 'sys_stealth', label: 'Stealth', dot: 'sky', run: () => quickStealth() },
        { id: 'sys_ghost', label: 'ทดสอบ Ghost', dot: 'amber', run: () => quickTestGhost() },
        { id: 'sys_safety', label: 'ทดสอบ Safety', dot: 'emerald', run: () => quickTestSafety() },
        { id: 'sys_quit', label: 'Quit', dot: 'rose', danger: true, run: () => callInvoke('quit_app') },
        { id: 'back', label: '‹ กลับ', back: true, run: () => stepOrbitBack() },
      ];
    }
    // Root 360° Ring (6 evenly spaced nodes around the Orb)
    return [
      { id: 'live', label: liveActive ? 'Live · ON' : 'Live', dot: 'amber', active: liveActive, run: () => { closeOrbit(); toggleLive(); } },
      { id: 'dictate', label: 'Dictate', dot: 'cyan', children: true, run: () => enterSubRing('dictate') },
      { id: 'system', label: 'System', dot: 'sky', children: true, run: () => enterSubRing('system') },
      { id: 'feed', label: 'Feed', dot: 'emerald', run: () => openCard('feed') },
      { id: 'read', label: 'Read Aloud', dot: 'amber', children: true, run: () => enterSubRing('read') },
      { id: 'settings', label: 'Settings', dot: 'default', run: () => openCard('settings') },
    ];
  }

  function renderOrbitRing() {
    clearTimeout(orbitSwapTimer);
    const nodes = getOrbitNodes(orbitPath);
    const count = nodes.length;
    const radius = count >= 6 ? 114 : 108;
    const startDeg = -90; // 12 o'clock top
    stage.classList.toggle('sub-ring', orbitPath.length > 0);

    arcMenu.innerHTML = '';
    nodes.forEach((item, idx) => {
      const deg = startDeg + (360 / count) * idx;
      const rad = (deg * Math.PI) / 180;
      const tx = Math.cos(rad) * radius;
      const ty = Math.sin(rad) * radius;

      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'arc-btn';
      if (item.active) btn.classList.add('active');
      if (item.back) btn.classList.add('is-back');
      if (item.danger) btn.classList.add('is-danger');
      btn.style.setProperty('--tx', `${tx.toFixed(1)}px`);
      btn.style.setProperty('--ty', `${ty.toFixed(1)}px`);
      btn.style.setProperty('--delay', `${idx * 24}ms`);

      const dotHtml = item.back
        ? ''
        : `<span class="dot ${item.dot && item.dot !== 'default' ? `dot-${item.dot}` : ''}"></span>`;
      const chevHtml = item.children ? '<span class="chev">›</span>' : '';
      btn.innerHTML = `${dotHtml}<span>${esc(item.label)}</span>${chevHtml}`;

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
    if (r.ok) showPill(r.data ? 'Stealth เปิดแล้ว (ซ่อนจากการแชร์จอ)' : 'Stealth ปิดแล้ว', 'amber', 2400);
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
  window.addEventListener('hark:native-drop', async (e) => {
    const files = e.detail || [];
    if (files.length > 0) {
      const res = await callCore('tool.call', {
        name: 'read_aloud',
        args: { action: 'start', source: files[0], speak: 'local' },
      });
      if (res.ok && !res.data?.error) {
        showPill(`กำลังอ่านไฟล์: ${res.data?.title || files[0]}`, 'amber', 3200);
      } else {
        showPill(res.data?.error || res.error || 'อ่านไฟล์ไม่สำเร็จ', 'error', 3600);
      }
    }
  });
  window.addEventListener('hark:core-event', (e) => {
    const d = e.detail || {};
    if (d.status) engine.setMood(d.status);
    if (d.kind === 'connected' || d.kind === 'live') {
      liveActive = true;
    } else if (d.kind === 'live_stopped' || d.kind === 'disconnected') {
      liveActive = false;
    }
    const line = d.detail || d.step || '';
    if (line) {
      const tone = d.tone || (d.status === 'error' ? 'error' : (d.status === 'listening' ? 'amber' : 'default'));
      const dur = d.kind === 'proactive_event' ? 6000 : (d.status === 'idle' ? 2200 : 4200);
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
    const st = await callInvoke('live_status');
    callInvoke('report_client_diag', { event: 'live_status', detail: JSON.stringify(st) });
    if (st.ok && st.data?.active) {
      liveActive = true;
      engine.setMood('listening');
    } else {
      showPill('HarkOS พร้อมใช้งาน · คลิกซ้าย Live · คลิกขวา วงโคจรเมนู', 'amber', 3200);
    }
  })();
})();
