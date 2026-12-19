// HarkOS Orb Commander — App controller, IPC bridge, smooth bounds, drag/click & Live bus
(() => {
  const stage = document.getElementById('stage');
  const shell = document.getElementById('orbShell');
  const canvas = document.getElementById('orbCanvas');
  const pillBar = document.getElementById('pillBar');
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
      .replace(/"/g, '&quot;');
  }

  // Smooth bounds sync: expand immediately so nothing clips; delay shrink 250ms so exit transitions finish cleanly.
  let lastExpanded = false;
  let shrinkTimer = 0;
  function syncBounds() {
    const expanded =
      stage.classList.contains('arc-open') ||
      stage.classList.contains('card-open') ||
      pillBar.classList.contains('visible');
    if (expanded) {
      clearTimeout(shrinkTimer);
      shrinkTimer = 0;
      if (!lastExpanded) {
        lastExpanded = true;
        callInvoke('set_orb_bounds', { expanded: true });
      }
    } else if (lastExpanded && !shrinkTimer) {
      shrinkTimer = setTimeout(() => {
        shrinkTimer = 0;
        const stillNeeded =
          stage.classList.contains('arc-open') ||
          stage.classList.contains('card-open') ||
          pillBar.classList.contains('visible');
        if (!stillNeeded && lastExpanded) {
          lastExpanded = false;
          callInvoke('set_orb_bounds', { expanded: false });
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
        updateActiveBtn('live');
        const model = res.data?.model || 'gemini-4-live';
        showPill(`กำลังเชื่อมต่อ ${model}...`, 'amber', 0);
      } else {
        liveActive = false;
        engine.setMood('error');
        updateActiveBtn(currentCard);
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
  });

  function updateActiveBtn(mode) {
    document.querySelectorAll('.arc-btn').forEach((btn) => {
      const isLive = btn.dataset.mode === 'live' && liveActive;
      btn.classList.toggle('active', btn.dataset.mode === mode || isLive);
    });
  }

  function closeCard() {
    currentCard = null;
    stage.classList.remove('card-open');
    updateActiveBtn(null);
    syncBounds();
  }

  async function toggleArc(force) {
    const next = typeof force === 'boolean' ? force : !stage.classList.contains('arc-open');
    if (next) {
      // Expand window first so the radial arc fans out without clipping
      stage.classList.remove('card-open');
      currentCard = null;
      const sp = await callInvoke('get_orb_space');
      const rightSpace = sp.ok ? Number(sp.data?.space_right ?? 0) : 0;
      stage.classList.toggle('edge-right', rightSpace < 110);
      stage.classList.add('arc-open');
      syncBounds();
      return;
    }
    stage.classList.remove('arc-open');
    closeCard();
  }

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
          updateActiveBtn('live');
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
        updateActiveBtn(currentCard);
        engine.setMood('idle');
        showPill(res.ok ? 'วางสายแล้ว' : `หยุด Live ผิดพลาด: ${res.error}`, res.ok ? 'default' : 'error', 2200);
      }
    } finally {
      liveBusy = false;
    }
  }

  async function openMode(mode) {
    if (mode === 'live') {
      toggleArc(false);
      return toggleLive();
    }
    if (mode === 'stealth') {
      toggleArc(false);
      const r = await callInvoke('set_stealth_mode', {});
      if (r.ok) showPill(r.data ? 'Stealth เปิดแล้ว (ซ่อนจากการแชร์จอ)' : 'Stealth ปิดแล้ว', 'amber', 2200);
      return;
    }
    if (mode === 'quit') {
      toggleArc(false);
      await callInvoke('quit_app');
      return;
    }
    const handler = modes[mode];
    if (!handler) return;
    currentCard = mode;
    stage.classList.add('card-open');
    stage.classList.remove('arc-open');
    updateActiveBtn(mode);
    syncBounds();
    const out = await handler();
    syncPillOffset();
    return out;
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
      if (stage.classList.contains('arc-open')) toggleArc(false);
    }
    const dpr = window.devicePixelRatio || 1;
    const dx = Math.round((sx - lastScreenX) * dpr);
    const dy = Math.round((sy - lastScreenY) * dpr);
    if (dx !== 0 || dy !== 0) {
      lastScreenX = sx;
      lastScreenY = sy;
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
    if (e.button !== 0 || didDrag) return;
    if (currentCard) { closeCard(); return; }
    if (stage.classList.contains('arc-open')) { toggleArc(false); return; }
    toggleLive();
  }
  shell.addEventListener('pointerup', finishPointer);
  shell.addEventListener('pointercancel', finishPointer);

  shell.addEventListener('contextmenu', (e) => { e.preventDefault(); toggleArc(); });
  cardClose.addEventListener('click', closeCard);

  document.querySelectorAll('.arc-btn').forEach((btn) => {
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      openMode(btn.dataset.mode);
    });
  });

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { closeCard(); toggleArc(false); }
  });

  let dictateBusy = false;
  async function toggleDictate() {
    if (dictateBusy) return;
    dictateBusy = true;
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
          const lang = String(res.data?.target_lang || 'en').toUpperCase();
          const tone = m === 'translate' ? 'cyan' : (m === 'verbatim' ? 'default' : 'amber');
          const badge = m === 'translate' ? `● Translate → ${lang}` : (m === 'verbatim' ? '● Verbatim' : '● Smart');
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
    if (d.kind === 'live_stopped' || d.kind === 'disconnected') {
      liveActive = false;
      updateActiveBtn(currentCard);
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

  // Capture any uncaught JS error to %LOCALAPPDATA%\HarkOS\runtime.log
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
      const ctx = canvas.getContext('2d');
      const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
      let nonZero = 0, amber = 0;
      for (let i = 0; i < data.length; i += 4) {
        if (data[i + 3] > 20) {
          nonZero++;
          if (data[i] > 180 && data[i + 1] > 100 && data[i + 2] < 120) amber++;
        }
      }
      callInvoke('report_client_diag', {
        event: 'orb_ready',
        detail: `canvas=${canvas.width}x${canvas.height} painted=${nonZero} amber=${amber} tauri=${Boolean(window.__TAURI_INTERNALS__?.invoke)}`,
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
      updateActiveBtn('live');
    } else {
      showPill('HarkOS พร้อมใช้งาน · คลิกซ้าย Live · คลิกขวา เมนู', 'amber', 3200);
    }
  })();
})();
