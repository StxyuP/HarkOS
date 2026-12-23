// Pluggable Mode Registry for HarkOS Orb Commander — Obsidian Minimal UI
window.createOrbModes = function createOrbModes({
  callInvoke,
  callCore,
  showPill,
  esc,
  cardTitle,
  cardBody,
  cardTabs,
  cardFooter,
  cardDirtyPill,
  modeCard,
  stage,
  isLiveActive,
  restartLive,
  testGhost,
  testSafety,
  closeCardForce,
}) {
  let renderSeq = 0;
  let activeSettingsTab = 'general';
  let settingsCtx = null; // live state object while Settings dialog is open
  let previewTimer = 0;

  const ALL_SETTINGS_KEYS = [
    'live_model',
    'vision_model',
    'safety_reviewer_model',
    'voice',
    'google_search',
    'stealth',
    'display_mode',
    'persona_preset',
    'persona_traits',
    'assistant_name',
    'user_call_name',
    'reply_length',
    'system_instruction',
    'dictate_mode',
    'dictate_style',
    'dictate_target_lang',
    'dictate_auto_type',
    'screen_stream_mode',
    'screen_stream_max_width',
    'screen_stream_cooldown_ms',
    'vad_end_sensitivity',
    'vad_silence_ms',
    'privacy_mask_enabled',
  ];

  const LIVE_RECONNECT_KEYS = [
    'live_model',
    'voice',
    'google_search',
    'persona_preset',
    'persona_traits',
    'assistant_name',
    'user_call_name',
    'reply_length',
    'system_instruction',
    'screen_stream_mode',
    'screen_stream_max_width',
    'screen_stream_cooldown_ms',
    'vad_end_sensitivity',
    'vad_silence_ms',
  ];

  const SETTINGS_TABS = [
    { id: 'general', label: 'ทั่วไป' },
    { id: 'persona', label: 'บุคลิก' },
    { id: 'models', label: 'เสียง & โมเดล' },
    { id: 'privacy', label: 'จอ & ส่วนตัว' },
    { id: 'system', label: 'ระบบ & คีย์' },
  ];

  function resetCardChrome() {
    clearTimeout(previewTimer);
    previewTimer = 0;
    settingsCtx = null;
    if (cardTabs) {
      cardTabs.hidden = true;
      cardTabs.innerHTML = '';
    }
    if (cardFooter) {
      cardFooter.hidden = true;
      cardFooter.innerHTML = '';
    }
    if (cardDirtyPill) cardDirtyPill.hidden = true;
    cardBody.classList.remove('is-settings');
    modeCard?.classList.remove('is-settings');
    stage?.classList.remove('settings-open');
  }

  function humanizeReceipt(r) {
    const tool = r.tool || '';
    const act = r.action || '';
    if (tool === 'files' && act === 'write') return 'บันทึกไฟล์';
    if (tool === 'files' && act === 'move') return 'ย้ายไฟล์';
    if (tool === 'files' && act === 'mkdir') return 'สร้างโฟลเดอร์';
    if (tool === 'act' && act.startsWith('system:screenshot_save')) return 'แคปหน้าจอ';
    if (tool === 'act' && act.startsWith('system:handoff_pause')) return 'หยุดรอคำสั่งต่อ';
    if (tool === 'act' && act.startsWith('system:handoff_clear')) return 'ล้างจุดค้าง';
    if (tool === 'act' && act.startsWith('system:kill')) return 'ปิดโปรแกรม';
    if (tool === 'act' && act === 'open') return 'เปิดแอป/เว็บ';
    if (tool === 'act' && act === 'window') return 'จัดหน้าต่าง';
    if (tool === 'shell') return 'รันคำสั่งเครื่อง';
    return `${tool} ${act}`.trim() || 'ทำงานแล้ว';
  }

  function normalizeTraits(arr) {
    if (!Array.isArray(arr)) return [];
    const seen = new Set();
    const out = [];
    for (const item of arr) {
      const id = String(item || '').trim();
      if (id && !seen.has(id)) {
        seen.add(id);
        out.push(id);
      }
    }
    return out;
  }

  function cloneSettings(src, defaults = {}) {
    const merged = { ...defaults, ...src };
    const out = {};
    for (const key of ALL_SETTINGS_KEYS) {
      if (key === 'persona_traits') {
        out[key] = normalizeTraits(merged[key]);
      } else if (
        key === 'google_search' ||
        key === 'stealth' ||
        key === 'dictate_auto_type' ||
        key === 'privacy_mask_enabled'
      ) {
        out[key] = Boolean(merged[key]);
      } else if (
        key === 'screen_stream_max_width' ||
        key === 'screen_stream_cooldown_ms' ||
        key === 'vad_silence_ms'
      ) {
        out[key] = Number(merged[key]);
      } else {
        out[key] = merged[key] == null ? '' : String(merged[key]);
      }
    }
    return out;
  }

  function sameSettingValue(a, b, key) {
    if (key === 'persona_traits') {
      const aa = normalizeTraits(a);
      const bb = normalizeTraits(b);
      return aa.length === bb.length && aa.every((v, i) => v === bb[i]);
    }
    if (
      key === 'system_instruction' ||
      key === 'assistant_name' ||
      key === 'user_call_name'
    ) {
      return String(a || '').trim() === String(b || '').trim();
    }
    return a === b;
  }

  function isSettingsDirty(ctx = settingsCtx) {
    if (!ctx) return false;
    return ALL_SETTINGS_KEYS.some((k) => !sameSettingValue(ctx.draft[k], ctx.saved[k], k));
  }

  function needsLiveReconnect(ctx = settingsCtx) {
    if (!ctx) return false;
    return LIVE_RECONNECT_KEYS.some((k) => !sameSettingValue(ctx.draft[k], ctx.saved[k], k));
  }

  function modelSupportsSearch(catalog, modelId) {
    const entry = (catalog?.live_models || []).find((m) => m.id === modelId);
    return Boolean(entry?.supports_search);
  }

  function optionListHtml(items, currentId, showNote = true) {
    const list = Array.isArray(items) ? items : [];
    const found = list.some((it) => it.id === currentId);
    const html = list.map((it) => {
      const label = showNote && it.note ? `${it.label} · ${it.note}` : it.label;
      return `<option value="${esc(it.id)}"${it.id === currentId ? ' selected' : ''}>${esc(label)}</option>`;
    });
    if (currentId && !found) {
      html.push(`<option value="${esc(currentId)}" selected>${esc(currentId)} (กำหนดเอง)</option>`);
    }
    return html.join('');
  }

  function scopeBadge(kind) {
    if (kind === 'reconnect') {
      return '<span class="scope-badge reconnect">ต่อ Live ใหม่</span>';
    }
    return '<span class="scope-badge instant">มีผลทันที</span>';
  }

  function maskHint(err) {
    return String(err || 'เกิดข้อผิดพลาด').slice(0, 140);
  }

  // ── FEED ──
  async function feed() {
    resetCardChrome();
    const seq = ++renderSeq;
    cardTitle.textContent = 'Feed · กิจกรรม';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดกิจกรรม...</div>';
    const [recRes, evRes, hoRes] = await Promise.all([
      callCore('receipt.recent', { limit: 6 }),
      callCore('events.list', { limit: 5, unread_only: false }),
      callCore('tool.call', { name: 'act', args: { action: 'system', op: 'handoff_status' } }),
    ]);
    if (seq !== renderSeq) return;
    if (!recRes.ok && !evRes.ok) {
      cardBody.innerHTML = `<div class="err-note">โหลดไม่สำเร็จ: ${esc(recRes.error || evRes.error)}</div><button type="button" class="btn-mini" id="btnRefreshFeed">ลองใหม่</button>`;
      document.getElementById('btnRefreshFeed').onclick = feed;
      return;
    }

    const handoff = hoRes.ok && hoRes.data?.has_handoff ? hoRes.data.handoff : null;
    const events = evRes.ok ? (evRes.data?.events || []) : [];
    const rows = recRes.ok ? (recRes.data?.receipts || []) : [];

    const handoffHtml = handoff
      ? `<div class="handoff-banner">
          <div class="row-title">รอจัดการต่อ · ${esc(handoff.goal || 'งานที่ค้างไว้')}</div>
          <div class="row-sub">${esc(handoff.blocked_detail || handoff.next_step || 'จัดการเสร็จแล้วสั่งให้ทำต่อได้')}</div>
          <div class="btn-row">
            <button type="button" class="btn-mini on" id="btnClearHandoff">ล้างจุดค้าง</button>
          </div>
        </div>`
      : '';

    const eventsHtml = events.length
      ? `<div class="sec-label">แจ้งเตือน (${events.length})</div>` +
        events.map((ev) => `
          <div class="row">
            <span class="dot-ok ${ev.acked ? 'is-muted' : ''}"></span>
            <div class="row-main">
              <div class="row-title">${esc(ev.title || ev.kind || 'แจ้งเตือน')}</div>
              <div class="row-sub">${esc(ev.detail || ev.source || '')}</div>
            </div>
            ${ev.acked ? '' : `<button type="button" class="btn-mini" data-ack-id="${esc(ev.id)}">รับทราบ</button>`}
          </div>`).join('')
      : '';

    const receiptsHtml = rows.length
      ? `<div class="sec-label">สิ่งที่เพิ่งทำ (${rows.length})</div>` +
        rows.map((r, idx) => {
          const title = humanizeReceipt(r);
          const sub = (r.target || r.summary || r.ts || '').toString();
          const canUndo = r.tool === 'files' && r.undo && r.target;
          return `<div class="row">
            <span class="dot-ok"></span>
            <div class="row-main">
              <div class="row-title">${esc(title)}</div>
              <div class="row-sub">${esc(sub || 'เสร็จแล้ว')}</div>
            </div>
            ${canUndo ? `<button type="button" class="btn-mini" data-undo-idx="${idx}">ย้อนกลับ</button>` : ''}
          </div>`;
        }).join('')
      : '<div class="muted-note">ยังไม่มีรายการแก้ไขไฟล์ในรอบนี้</div>';

    cardBody.innerHTML = `${handoffHtml}${eventsHtml}${receiptsHtml}<button type="button" class="btn-mini" id="btnRefreshFeed">รีเฟรช</button>`;

    document.getElementById('btnRefreshFeed').onclick = feed;
    const btnClear = document.getElementById('btnClearHandoff');
    if (btnClear) {
      btnClear.onclick = async () => {
        await callCore('tool.call', { name: 'act', args: { action: 'system', op: 'handoff_clear' } });
        showPill('ล้างจุดค้างแล้ว', 'emerald', 2200);
        feed();
      };
    }
    cardBody.querySelectorAll('[data-ack-id]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        await callCore('events.ack', { id: btn.dataset.ackId });
        feed();
      });
    });
    cardBody.querySelectorAll('[data-undo-idx]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const item = rows[Number(btn.dataset.undoIdx)];
        if (!item?.target) return;
        btn.disabled = true;
        const u = await callCore('tool.call', {
          name: 'files',
          args: { action: 'undo', path: item.target },
        });
        if (u.ok && !u.data?.error) {
          showPill(`ย้อนกลับไฟล์แล้ว · ${item.target}`, 'amber', 2600);
          feed();
        } else {
          showPill(`ย้อนกลับไม่สำเร็จ · ${u.data?.error || u.error}`, 'error', 3600);
          btn.disabled = false;
        }
      });
    });
  }

  // ── DICTATE ──
  async function dictate() {
    resetCardChrome();
    const seq = ++renderSeq;
    cardTitle.textContent = 'Dictate · พิมพ์ตามเสียง';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดข้อมูล Dictate...</div>';
    const [statusRes, cfgRes, catRes, histRes, dictRes] = await Promise.all([
      callInvoke('dictate_status'),
      callInvoke('get_app_settings'),
      callInvoke('get_settings_catalog'),
      callCore('tool.call', { name: 'dictate', args: { action: 'history', limit: 4 } }),
      callCore('tool.call', { name: 'dictate', args: { action: 'dictionary_list' } }),
    ]);
    if (seq !== renderSeq) return;

    if (!catRes.ok || !catRes.data) {
      cardBody.innerHTML = `<div class="err-note">โหลดตัวเลือก Dictate ไม่สำเร็จ: ${esc(maskHint(catRes.error))}</div><button type="button" class="btn-mini" id="btnRetryDictate">ลองใหม่</button>`;
      document.getElementById('btnRetryDictate').onclick = dictate;
      return;
    }

    const cat = catRes.data;
    const modesList = Array.isArray(cat.dictate_modes) ? cat.dictate_modes : [];
    const stylesList = Array.isArray(cat.dictate_styles) ? cat.dictate_styles : [];
    const langsList = Array.isArray(cat.dictate_langs) ? cat.dictate_langs : [];

    const isActive = statusRes.ok && Boolean(statusRes.data?.active);
    let selectedMode = (isActive ? statusRes.data?.mode : cfgRes.data?.dictate_mode) || cat.defaults?.dictate_mode || (modesList[0]?.id || 'smart');
    const rawStyle = (isActive ? statusRes.data?.style : cfgRes.data?.dictate_style) || cat.defaults?.dictate_style || (stylesList[0]?.id || 'smart');
    let selectedStyle = stylesList.some((s) => s.id === rawStyle) ? rawStyle : (stylesList[0]?.id || 'smart');
    let selectedLang = (isActive ? statusRes.data?.target_lang : cfgRes.data?.dictate_target_lang) || cat.defaults?.dictate_target_lang || (langsList[0]?.id || 'en');
    let autoType = isActive
      ? statusRes.data?.auto_type !== false
      : (cfgRes.data?.dictate_auto_type ?? cat.defaults?.dictate_auto_type ?? true);

    const items = histRes.ok ? (histRes.data?.items || []) : [];
    const pmap = dictRes.ok ? (dictRes.data?.phonetic_map || {}) : {};
    const entries = Object.entries(pmap);

    const styleHint = {
      smart: 'เกลาคำให้อัตโนมัติ รองรับทุกภาษาตามที่พูด',
      natural: 'คงน้ำเสียงพูดที่เป็นธรรมชาติ รองรับทุกภาษาตามที่พูด',
      formal: 'เรียบเรียงภาษาสุภาพเป็นทางการ รองรับทุกภาษาตามที่พูด',
    };
    const modeHint = {
      smart: styleHint[selectedStyle] || styleHint.smart,
      verbatim: 'พิมพ์ตรงทุกคำ ไม่ตัดคำ รองรับทุกภาษาตามที่พูด',
      translate: `แปลสดเป็น ${String(selectedLang).toUpperCase()} — เลือกหรือพิมพ์ภาษาใดก็ได้`,
    };

    const modeLabelById = Object.fromEntries(modesList.map((m) => [m.id, m.label]));

    const dictHtml = entries.length
      ? entries.slice(0, 5).map(([spoken, canonical]) => `
          <div class="row">
            <div class="row-main"><div class="row-title">${esc(spoken)} → ${esc(canonical)}</div></div>
            <button type="button" class="btn-mini" data-del-term="${esc(spoken)}" aria-label="ลบคำว่า ${esc(spoken)}">ลบ</button>
          </div>`).join('')
      : '<div class="muted-note">ยังไม่มีคำศัพท์เฉพาะที่สอนไว้</div>';

    const histHtml = items.length
      ? items.slice(0, 3).map((it) => {
          const txt = it.final_text || it.raw_text || String(it);
          const m = String(it.mode || '').toLowerCase();
          const pillCls = m === 'verbatim' ? 'verbatim' : (m === 'translate' ? 'translate' : '');
          const pillLabel = m ? (modeLabelById[m] || m) : '';
          const pill = pillLabel ? `<span class="history-pill ${pillCls}">${esc(pillLabel)}</span>` : '';
          return `<div class="row"><div class="row-main"><div class="row-title">${pill}${esc(txt)}</div></div></div>`;
        }).join('')
      : '<div class="muted-note">ยังไม่มีประวัติการพิมพ์ด้วยเสียง</div>';

    const styleRowHtml = selectedMode === 'smart' && stylesList.length
      ? `<div class="seg-group" id="dictStyleRow" role="group" aria-label="สไตล์ Smart">
          ${stylesList.map((s) => `<button type="button" class="seg-btn ${selectedStyle === s.id ? 'active' : ''}" data-dict-style="${esc(s.id)}" aria-pressed="${selectedStyle === s.id}">${esc(s.label)}</button>`).join('')}
        </div>`
      : '';

    const isCustomLang = selectedLang && !langsList.some((l) => l.id.toLowerCase() === String(selectedLang).toLowerCase());
    const langRowHtml = selectedMode === 'translate'
      ? `${langsList.length
          ? `<div class="seg-group" id="dictLangRow" role="group" aria-label="ภาษาปลายทาง">
              ${langsList.map((l) => `<button type="button" class="seg-btn ${String(selectedLang).toLowerCase() === l.id.toLowerCase() ? 'active cyan' : ''}" data-dict-lang="${esc(l.id)}" aria-pressed="${String(selectedLang).toLowerCase() === l.id.toLowerCase()}">${esc(l.label)}</button>`).join('')}
            </div>`
          : ''}
        <div class="input-row">
          <input class="field" id="dictLangCustom" value="${esc(isCustomLang ? selectedLang : '')}" placeholder="เช่น French, Spanish, Vietnamese" aria-label="ภาษาปลายทางเพิ่มเติม" />
          <button type="button" class="btn-mini" id="btnSetDictLang">ใช้</button>
        </div>`
      : '';

    const modeSegClass = (id) => id === 'verbatim' ? 'active silver' : (id === 'translate' ? 'active cyan' : 'active');

    cardBody.innerHTML = `
      <div class="card-section">
        <div class="seg-group" id="dictModeRow" role="group" aria-label="โหมด Dictate">
          ${modesList.map((m) => `<button type="button" class="seg-btn ${selectedMode === m.id ? modeSegClass(m.id) : ''}" data-dict-mode="${esc(m.id)}" aria-pressed="${selectedMode === m.id}">${esc(m.label)}</button>`).join('')}
        </div>
        ${styleRowHtml}${langRowHtml}
        <div class="muted-note">${esc(modeHint[selectedMode] || modeHint.smart)}</div>
        <button type="button" class="btn-primary" id="btnToggleLiveDictate">${isActive ? 'หยุดพิมพ์สด' : 'เริ่มพิมพ์สด (Alt+Shift+D)'}</button>
        <label class="toggle-row">
          <span>พิมพ์ลงเคอร์เซอร์อัตโนมัติ</span>
          <input type="checkbox" class="toggle-input" id="chkAutoType" ${autoType ? 'checked' : ''} />
          <span class="toggle-track"></span>
        </label>
        <div class="live-box" id="dictateLiveBox">${esc(statusRes.data?.text || (isActive ? 'กำลังฟัง พูดได้เลย' : 'วางเคอร์เซอร์ไว้ในช่องพิมพ์ แล้วกด Alt+Shift+D'))}</div>
      </div>
      <div class="card-section">
        <div class="sec-label">สอนคำศัพท์ใหม่</div>
        <div class="input-row">
          <input class="field" id="dictSpoken" placeholder="เช่น ฮาร์ค" aria-label="คำที่พูด" />
          <input class="field" id="dictCanon" placeholder="เช่น HarkOS" aria-label="คำที่ต้องการให้พิมพ์" />
        </div>
        <button type="button" class="btn-mini" id="btnAddTerm">เพิ่มคำศัพท์</button>
      </div>
      <div class="sec-label">คำศัพท์ที่สอนไว้ (${entries.length})</div>
      ${dictHtml}
      <div class="sec-label">ประวัติล่าสุด (${items.length})</div>
      ${histHtml}`;

    const savePrefs = () => callInvoke('set_dictate_prefs', {
      mode: selectedMode,
      targetLang: selectedLang,
      style: selectedStyle,
      autoType,
    });

    cardBody.querySelectorAll('[data-dict-mode]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        selectedMode = btn.dataset.dictMode;
        await savePrefs();
        dictate();
      });
    });

    cardBody.querySelectorAll('[data-dict-style]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        selectedStyle = btn.dataset.dictStyle;
        await savePrefs();
        dictate();
      });
    });

    cardBody.querySelectorAll('[data-dict-lang]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        selectedLang = btn.dataset.dictLang;
        await savePrefs();
        dictate();
      });
    });

    const inputCustomLang = document.getElementById('dictLangCustom');
    const btnSetLang = document.getElementById('btnSetDictLang');
    const applyCustomLang = async () => {
      const val = (inputCustomLang?.value || '').trim();
      if (!val) return;
      selectedLang = val;
      const res = await savePrefs();
      if (res.ok) {
        showPill(`ภาษาปลายทาง: ${val}`, 'cyan', 2200);
        dictate();
      } else {
        showPill(`ตั้งภาษาไม่สำเร็จ · ${maskHint(res.error)}`, 'error', 3000);
      }
    };
    if (btnSetLang) btnSetLang.onclick = applyCustomLang;
    if (inputCustomLang) {
      inputCustomLang.addEventListener('keydown', (e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          applyCustomLang();
        }
      });
    }

    const chkAuto = document.getElementById('chkAutoType');
    if (chkAuto) {
      chkAuto.addEventListener('change', async () => {
        autoType = Boolean(chkAuto.checked);
        const res = await savePrefs();
        if (res.ok) {
          showPill(autoType ? 'พิมพ์ลงเคอร์เซอร์: เปิด' : 'พิมพ์ลงเคอร์เซอร์: ปิด', 'amber', 2000);
        } else {
          showPill(`บันทึกไม่สำเร็จ · ${maskHint(res.error)}`, 'error', 3000);
        }
      });
    }

    document.getElementById('btnToggleLiveDictate').onclick = async () => {
      const btn = document.getElementById('btnToggleLiveDictate');
      btn.disabled = true;
      if (!isActive) {
        const startRes = await callInvoke('dictate_start', {
          model: null,
          mode: selectedMode,
          style: selectedStyle,
          targetLang: selectedLang,
          autoType,
        });
        if (startRes.ok) {
          const tone = selectedMode === 'translate' ? 'cyan' : (selectedMode === 'verbatim' ? 'default' : 'amber');
          const tag = selectedMode === 'smart' && selectedStyle !== 'smart' ? `${selectedMode} · ${selectedStyle}` : selectedMode;
          showPill(`เริ่ม Dictate (${tag}) · พูดเพื่อพิมพ์สด`, tone, 2800);
          dictate();
        } else {
          showPill(`เริ่ม Dictate ไม่สำเร็จ · ${maskHint(startRes.error)}`, 'error', 3600);
          btn.disabled = false;
        }
      } else {
        await callInvoke('dictate_stop');
        showPill('หยุด Dictate แล้ว', 'default', 2200);
        dictate();
      }
    };

    document.getElementById('btnAddTerm').onclick = async () => {
      const spoken = document.getElementById('dictSpoken').value.trim();
      const canonical = document.getElementById('dictCanon').value.trim();
      if (!spoken || !canonical) {
        showPill('กรอกทั้งคำที่พูดและคำที่ต้องการก่อน', 'error', 2600);
        return;
      }
      const add = await callCore('tool.call', {
        name: 'dictate',
        args: { action: 'dictionary_add', spoken, canonical, kind: 'term' },
      });
      if (add.ok && !add.data?.error) {
        showPill(`บันทึกคำศัพท์ · ${spoken} → ${canonical}`, 'amber', 2600);
        dictate();
      } else {
        showPill(`เพิ่มไม่สำเร็จ · ${add.data?.error || add.error}`, 'error', 3400);
      }
    };

    cardBody.querySelectorAll('[data-del-term]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const spoken = btn.dataset.delTerm;
        const del = await callCore('tool.call', {
          name: 'dictate',
          args: { action: 'dictionary_remove', spoken },
        });
        if (del.ok && !del.data?.error) {
          showPill(`ลบคำศัพท์ · ${spoken}`, 'default', 2200);
          dictate();
        } else {
          showPill(`ลบไม่สำเร็จ · ${del.data?.error || del.error}`, 'error', 3200);
        }
      });
    });
  }

  // ── READ ──
  async function read() {
    resetCardChrome();
    const seq = ++renderSeq;
    cardTitle.textContent = 'Read · อ่านออกเสียง';
    const stRes = await callCore('tool.call', { name: 'read_aloud', args: { action: 'status' } });
    if (seq !== renderSeq) return;
    const st = stRes.ok ? stRes.data : {};
    const isReading = st?.status === 'reading' || st?.status === 'speaking_local' || Boolean(st?.speaking);
    const statusLine = st?.title
      ? `${isReading ? 'กำลังอ่าน' : 'พักอยู่'}: ${st.title} (${st.chunk || 1}/${st.total_chunks || 1})`
      : 'พร้อมอ่านข้อความจากคลิปบอร์ด ไฟล์ หรือ URL ด้วยเสียงเครื่อง';

    cardBody.innerHTML = `
      <div class="muted-note" id="readStatusLine">${esc(statusLine)}</div>
      <div class="input-row">
        <input class="field" id="readSourceInput" placeholder="เช่น https://... หรือ path ไฟล์" aria-label="แหล่งข้อความ" />
        <button type="button" class="btn-mini" id="btnReadGo">อ่าน</button>
      </div>
      <button type="button" class="btn-primary" id="btnReadClip">อ่านคลิปบอร์ด</button>
      <div class="btn-row">
        <button type="button" class="btn-mini" id="btnReadPrev">ก่อนหน้า</button>
        <button type="button" class="btn-mini" id="btnReadStop">หยุด</button>
        <button type="button" class="btn-mini" id="btnReadNext">ถัดไป</button>
      </div>`;

    let readBusy = false;
    async function runRead(args, okLabel) {
      if (readBusy) return;
      readBusy = true;
      try {
        const r = await callCore('tool.call', { name: 'read_aloud', args });
        if (r.ok && !r.data?.error) {
          showPill(okLabel || r.data?.title || 'พร้อมอ่านแล้ว', 'amber', 2600);
          if (seq === renderSeq) read();
        } else {
          showPill(r.data?.error || r.error || 'อ่านไม่สำเร็จ', 'error', 3600);
        }
      } finally {
        readBusy = false;
      }
    }

    const inputEl = document.getElementById('readSourceInput');
    const goRead = () => {
      const src = inputEl.value.trim() || 'clipboard';
      runRead({ action: 'start', source: src, speak: 'local' }, `กำลังอ่าน · ${src}`);
    };
    document.getElementById('btnReadGo').onclick = goRead;
    inputEl.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        goRead();
      }
    });
    document.getElementById('btnReadClip').onclick = () =>
      runRead({ action: 'start', source: 'clipboard', speak: 'local' }, 'กำลังอ่านจากคลิปบอร์ด');
    document.getElementById('btnReadStop').onclick = () =>
      runRead({ action: 'stop' }, 'หยุดอ่านแล้ว');
    document.getElementById('btnReadPrev').onclick = () =>
      runRead({ action: 'previous', speak: 'local' }, 'ย้อนกลับย่อหน้าก่อนหน้า');
    document.getElementById('btnReadNext').onclick = () =>
      runRead({ action: 'next', speak: 'local' }, 'อ่านย่อหน้าถัดไป');
  }

  // ── SETTINGS (5-Tab Obsidian Console, 456×480, Sticky Dirty Footer) ──
  function renderSettingsChrome(ctx) {
    if (cardDirtyPill) cardDirtyPill.hidden = !isSettingsDirty(ctx);
    renderSettingsTabs(ctx);
    renderSettingsFooter(ctx);
  }

  function renderSettingsTabs(ctx) {
    if (!cardTabs) return;
    cardTabs.hidden = false;
    cardTabs.innerHTML = SETTINGS_TABS.map((t) => {
      const selected = ctx.tab === t.id;
      return `<button type="button" class="tab-btn" role="tab" id="tab-${t.id}" aria-controls="panel-${t.id}" aria-selected="${selected}" tabindex="${selected ? '0' : '-1'}" data-tab="${t.id}">${esc(t.label)}</button>`;
    }).join('');

    const tabBtns = Array.from(cardTabs.querySelectorAll('[role="tab"]'));
    tabBtns.forEach((btn, idx) => {
      btn.addEventListener('click', () => switchSettingsTab(btn.dataset.tab, false));
      btn.addEventListener('keydown', (e) => {
        let nextIdx = -1;
        if (e.key === 'ArrowRight') nextIdx = (idx + 1) % tabBtns.length;
        else if (e.key === 'ArrowLeft') nextIdx = (idx - 1 + tabBtns.length) % tabBtns.length;
        else if (e.key === 'Home') nextIdx = 0;
        else if (e.key === 'End') nextIdx = tabBtns.length - 1;
        if (nextIdx >= 0) {
          e.preventDefault();
          switchSettingsTab(tabBtns[nextIdx].dataset.tab, true);
        }
      });
    });
  }

  function switchSettingsTab(tabId, moveFocus) {
    if (!settingsCtx) return;
    activeSettingsTab = tabId;
    settingsCtx.tab = tabId;
    if (cardTabs) {
      cardTabs.querySelectorAll('[role="tab"]').forEach((btn) => {
        const selected = btn.dataset.tab === tabId;
        btn.setAttribute('aria-selected', String(selected));
        btn.setAttribute('tabindex', selected ? '0' : '-1');
        if (selected && moveFocus) btn.focus();
      });
    }
    cardBody.querySelectorAll('[role="tabpanel"]').forEach((panel) => {
      panel.hidden = panel.dataset.panel !== tabId;
    });
    cardBody.scrollTop = 0;
    if (tabId === 'persona' && settingsCtx.previewOpen) {
      schedulePromptPreview(settingsCtx);
    }
  }

  function updateFooterState(ctx = settingsCtx) {
    if (!ctx || !cardFooter) return;
    const dirty = isSettingsDirty(ctx);
    const willReconnect = dirty && isLiveActive() && needsLiveReconnect(ctx);
    if (cardDirtyPill) cardDirtyPill.hidden = !dirty;

    const btnSave = document.getElementById('btnSaveSettings');
    const btnReset = document.getElementById('btnResetDraft');
    const hintEl = document.getElementById('footerReconnectHint');
    if (hintEl) {
      hintEl.hidden = !(willReconnect && !ctx.confirmDiscard);
    }
    if (btnSave) {
      btnSave.disabled = !dirty || ctx.saving;
      btnSave.textContent = ctx.saving
        ? 'กำลังบันทึก...'
        : (willReconnect ? 'บันทึกและต่อ Live ใหม่' : 'บันทึกการตั้งค่า');
    }
    if (btnReset) {
      btnReset.disabled = !dirty || ctx.saving;
    }
  }

  function renderSettingsFooter(ctx) {
    if (!cardFooter) return;
    cardFooter.hidden = false;
    const dirty = isSettingsDirty(ctx);
    const willReconnect = dirty && isLiveActive() && needsLiveReconnect(ctx);
    const saveLabel = ctx.saving
      ? 'กำลังบันทึก...'
      : (willReconnect ? 'บันทึกและต่อ Live ใหม่' : 'บันทึกการตั้งค่า');

    const confirmHtml = ctx.confirmDiscard
      ? `<div class="confirm-strip" role="alert">
          <span>มีค่าที่ยังไม่บันทึก</span>
          <div class="confirm-strip-actions">
            <button type="button" class="btn-mini" id="btnStaySettings">กลับไปบันทึก</button>
            <button type="button" class="btn-mini danger-ghost" id="btnDiscardSettings">ทิ้งการเปลี่ยนแปลง</button>
          </div>
        </div>`
      : '';

    cardFooter.innerHTML = `
      ${confirmHtml}
      <div class="footer-hint" id="footerReconnectHint" ${willReconnect && !ctx.confirmDiscard ? '' : 'hidden'}>จะต่อสาย Live ใหม่อัตโนมัติ (1–2 วิ)</div>
      <div class="footer-actions">
        <button type="button" class="btn-ghost" id="btnResetDraft" ${!dirty || ctx.saving ? 'disabled' : ''}>คืนค่าเดิม</button>
        <div class="footer-right">
          <button type="button" class="btn-primary" id="btnSaveSettings" ${!dirty || ctx.saving ? 'disabled' : ''}>${esc(saveLabel)}</button>
        </div>
      </div>`;

    const btnStay = document.getElementById('btnStaySettings');
    if (btnStay) {
      btnStay.onclick = () => {
        ctx.confirmDiscard = false;
        renderSettingsFooter(ctx);
      };
    }
    const btnDiscard = document.getElementById('btnDiscardSettings');
    if (btnDiscard) {
      btnDiscard.onclick = () => {
        ctx.confirmDiscard = false;
        closeCardForce?.();
      };
    }
    document.getElementById('btnResetDraft').onclick = () => {
      if (!isSettingsDirty(ctx) || ctx.saving) return;
      ctx.draft = cloneSettings(ctx.saved, ctx.defaults);
      ctx.confirmDiscard = false;
      renderSettingsPanels(ctx);
      renderSettingsFooter(ctx);
      showPill('คืนค่าเดิมแล้ว', 'default', 1800);
    };
    document.getElementById('btnSaveSettings').onclick = () => saveCurrentSettings();
  }

  function schedulePromptPreview(ctx) {
    clearTimeout(previewTimer);
    previewTimer = setTimeout(async () => {
      if (settingsCtx !== ctx || ctx.seq !== renderSeq) return;
      const pre = document.getElementById('promptPreviewBody');
      if (!pre) return;
      pre.textContent = 'กำลังสร้างตัวอย่าง...';
      const res = await callInvoke('preview_persona_prompt', {
        personaPreset: ctx.draft.persona_preset,
        personaTraits: ctx.draft.persona_traits,
        systemInstruction: ctx.draft.system_instruction,
        assistantName: ctx.draft.assistant_name,
        userCallName: ctx.draft.user_call_name,
        replyLength: ctx.draft.reply_length,
      });
      if (settingsCtx !== ctx || ctx.seq !== renderSeq) return;
      const preNow = document.getElementById('promptPreviewBody');
      if (!preNow) return;
      if (res.ok) {
        const text = String(res.data || '').trim();
        ctx.previewText = text || '(ว่าง — ใช้พฤติกรรมเริ่มต้นของโมเดล)';
        preNow.textContent = ctx.previewText;
      } else {
        preNow.textContent = `โหลดตัวอย่างไม่สำเร็จ: ${maskHint(res.error)}`;
      }
    }, 150);
  }

  function renderKeyListHtml(keysData) {
    const list = Array.isArray(keysData?.keys) ? keysData.keys : [];
    if (!list.length) {
      return '<div class="muted-note">ยังไม่มี API Key — วางคีย์ด้านล่างเพื่อเริ่มใช้งาน</div>';
    }
    return `<div class="key-list">${list.map((k) => `
      <div class="key-row">
        <div class="key-main">
          <div class="key-label">${esc(k.label || 'Gemini Key')}</div>
          <div class="key-mask">${esc(k.masked || '••••')}</div>
        </div>
        <span class="src-badge ${k.source === 'env' ? 'env' : 'file'}">${k.source === 'env' ? 'env' : 'ไฟล์'}</span>
        ${k.source === 'file' ? `<button type="button" class="btn-mini danger-ghost" data-del-key="${esc(k.id)}" aria-label="ลบคีย์ ${esc(k.label || k.masked)}">ลบ</button>` : ''}
      </div>`).join('')}</div>`;
  }

  function renderPrivacyTagsHtml(excludes) {
    const list = Array.isArray(excludes) ? excludes : [];
    if (!list.length) {
      return '<div class="muted-note">ยังไม่มีคำที่เพิ่มเอง (ระบบบังแอปธนาคารและรหัสผ่านให้อยู่แล้ว)</div>';
    }
    return `<div class="tag-list">${list.map((pat) => `
      <span class="tag-chip">
        <span>${esc(pat)}</span>
        <button type="button" class="tag-del" data-del-exclude="${esc(pat)}" aria-label="ลบคำว่า ${esc(pat)}">×</button>
      </span>`).join('')}</div>`;
  }

  function renderSettingsPanels(ctx) {
    const { catalog, draft, keysData, excludes, audio, inspect, live, nativeOrbRunning } = ctx;
    const d = draft;
    const supportsSearch = modelSupportsSearch(catalog, d.live_model);
    const presets = (catalog.persona_presets || []).filter((p) => p.id !== 'custom');
    const customPreset = (catalog.persona_presets || []).find((p) => p.id === 'custom') || {
      id: 'custom',
      label: 'กำหนดเอง',
      summary: 'ใช้เฉพาะนิสัยย่อยกับคำสั่งเสริมด้านล่าง',
    };
    const traits = catalog.persona_traits || [];
    const replyLengths = catalog.reply_lengths || [];
    const displayModes = catalog.display_modes || [];
    const screenModes = catalog.screen_stream_modes || [];
    const keyCount = Array.isArray(keysData?.keys) ? keysData.keys.length : 0;
    const keyReady = Boolean(keysData?.ready && keyCount > 0);
    const mic = audio?.inputs?.[0]?.name || 'ไม่พบไมโครโฟน';
    const spk = audio?.outputs?.[0]?.name || 'ไม่พบลำโพง';

    const generalHtml = `
      <section class="tab-panel" role="tabpanel" id="panel-general" aria-labelledby="tab-general" data-panel="general" ${ctx.tab !== 'general' ? 'hidden' : ''}>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">การแสดงผล Orb</span>
            ${scopeBadge('instant')}
          </div>
          <div class="seg-group" id="setDisplayModeRow" role="group" aria-label="การแสดงผล Orb">
            ${displayModes.map((m) => `<button type="button" class="seg-btn ${d.display_mode === m.id ? 'active' : ''}" data-display-mode="${esc(m.id)}" aria-pressed="${d.display_mode === m.id}">${esc(m.label)}</button>`).join('')}
          </div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">ซ่อนจากการแชร์จอ (Stealth)</span>
            ${scopeBadge('instant')}
          </div>
          <label class="toggle-row">
            <span class="setting-sub">ตาเรายังเห็นปกติ แต่ OBS / Meet / Zoom จะไม่เห็น</span>
            <input type="checkbox" class="toggle-input" id="setStealth" ${d.stealth ? 'checked' : ''} />
            <span class="toggle-track"></span>
          </label>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">โหมดแสดงผลพิเศษ (ทดลอง)</span>
            ${scopeBadge('instant')}
          </div>
          <div class="set-row">
            <span class="setting-sub">ใช้เมื่อภาพ Orb กระตุก</span>
            <button type="button" class="btn-mini ${nativeOrbRunning ? 'on' : ''}" id="btnNativeDcompOrb">${nativeOrbRunning ? 'ปิดโหมดพิเศษ' : 'เปิดโหมดพิเศษ'}</button>
          </div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">ปุ่มลัดระบบ</span>
          </div>
          <div class="kv"><span>เปิด / ซ่อน Orb</span><span class="kbd">Alt+\`</span></div>
          <div class="kv"><span>เริ่ม / หยุดพิมพ์ตามเสียง</span><span class="kbd">Alt+Shift+D</span></div>
          <div class="kv"><span>บันทึกการตั้งค่า</span><span class="kbd">Ctrl+S</span></div>
          <div class="hint-line">ปุ่มลัดระบบ (อ่านอย่างเดียว)</div>
        </div>
      </section>`;

    const personaHtml = `
      <section class="tab-panel" role="tabpanel" id="panel-persona" aria-labelledby="tab-persona" data-panel="persona" ${ctx.tab !== 'persona' ? 'hidden' : ''}>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">ตัวตน &amp; ความยาวคำตอบ</span>
            ${scopeBadge('reconnect')}
          </div>
          <div class="persona-id-grid">
            <div class="persona-id-field">
              <label for="setAssistantName">ชื่อผู้ช่วย</label>
              <input class="field" id="setAssistantName" maxlength="40" value="${esc(d.assistant_name)}" placeholder="เช่น ฮาร์ค, เจมมี่, จาร์วิส" />
            </div>
            <div class="persona-id-field">
              <label for="setUserCallName">ให้เรียกเราว่า</label>
              <input class="field" id="setUserCallName" maxlength="40" value="${esc(d.user_call_name)}" placeholder="เช่น พี่, บอส, ชื่อเล่น" />
            </div>
          </div>
          <div class="seg-group" id="setReplyLengthRow" role="group" aria-label="ความยาวคำตอบ">
            ${replyLengths.map((r) => `<button type="button" class="seg-btn ${d.reply_length === r.id ? 'active' : ''}" data-reply-length="${esc(r.id)}" aria-pressed="${d.reply_length === r.id}">${esc(r.label)}</button>`).join('')}
          </div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">บุคลิกเริ่มต้น (Persona)</span>
            ${scopeBadge('reconnect')}
          </div>
          <div class="persona-grid" role="group" aria-label="เลือกบุคลิกเริ่มต้น">
            ${presets.map((p) => `
              <button type="button" class="persona-tile" data-persona-preset="${esc(p.id)}" aria-pressed="${d.persona_preset === p.id}">
                <span class="persona-tile-title">${esc(p.label)}</span>
                <span class="persona-tile-sub">${esc(p.summary || '')}</span>
              </button>`).join('')}
          </div>
          <button type="button" class="persona-custom-btn" data-persona-preset="${esc(customPreset.id)}" aria-pressed="${d.persona_preset === customPreset.id}">
            <span>${esc(customPreset.label)}</span>
            <span class="setting-sub">${esc(customPreset.summary || '')}</span>
          </button>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">นิสัยย่อย (Traits)</span>
            ${scopeBadge('reconnect')}
          </div>
          <div class="trait-grid" role="group" aria-label="เลือกนิสัยย่อย">
            ${traits.map((tr) => {
              const active = d.persona_traits.includes(tr.id);
              return `<button type="button" class="trait-chip" data-trait-id="${esc(tr.id)}" aria-pressed="${active}" title="${esc(tr.hint || '')}">${esc(tr.label)}</button>`;
            }).join('')}
          </div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <label class="setting-label" for="setInstruction">คำสั่งเสริม (ถ้ามี)</label>
            ${scopeBadge('reconnect')}
          </div>
          <textarea class="field textarea-field" id="setInstruction" rows="4" maxlength="2000" placeholder="เช่น เรียกว่าพี่ ตอบตรงสั้นๆ กล้าเตือนถ้าเห็นจุดพลาด">${esc(d.system_instruction)}</textarea>
          <div class="char-count" id="instructionCount">${d.system_instruction.length} / 2000</div>
        </div>
        <details class="prompt-preview" id="promptPreviewDetails" ${ctx.previewOpen ? 'open' : ''}>
          <summary>ดูข้อความจริงที่ส่งให้โมเดล</summary>
          <pre id="promptPreviewBody">${esc(ctx.previewText || 'กดเปิดเพื่อดูข้อความที่ระบบประกอบจากบุคลิกและนิสัยย่อย')}</pre>
        </details>
      </section>`;

    const modelsHtml = `
      <section class="tab-panel" role="tabpanel" id="panel-models" aria-labelledby="tab-models" data-panel="models" ${ctx.tab !== 'models' ? 'hidden' : ''}>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">โมเดลคุยสด (Live)</span>
            ${scopeBadge('reconnect')}
          </div>
          <div class="select-stack">
            <label for="setLiveModel">โมเดลหลัก</label>
            <select class="field select-field" id="setLiveModel">${optionListHtml(catalog.live_models, d.live_model)}</select>
          </div>
          <div class="select-stack">
            <label for="setVoice">เสียงพูด</label>
            <select class="field select-field" id="setVoice">${optionListHtml(catalog.voices, d.voice, false)}</select>
          </div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">ค้นเว็บอัตโนมัติ</span>
            ${scopeBadge('reconnect')}
          </div>
          <label class="toggle-row ${!supportsSearch ? 'is-disabled' : ''}">
            <span class="setting-sub">ให้โมเดลค้นข้อมูลเว็บสดระหว่างคุย</span>
            <input type="checkbox" class="toggle-input" id="setGoogleSearch" ${supportsSearch && d.google_search ? 'checked' : ''} ${!supportsSearch ? 'disabled' : ''} />
            <span class="toggle-track"></span>
          </label>
          ${!supportsSearch ? '<div class="hint-line warn">รุ่นนี้ยังค้นเว็บสดไม่ได้ (ระบบปิดไว้กันคุยแล้วหลุด)</div>' : ''}
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">โมเดลอ่านจอ &amp; ตรวจความปลอดภัย</span>
            ${scopeBadge('instant')}
          </div>
          <div class="select-stack">
            <label for="setVisionModel">อ่านหน้าจอ (Vision)</label>
            <select class="field select-field" id="setVisionModel">${optionListHtml(catalog.vision_models, d.vision_model)}</select>
          </div>
          <div class="select-stack">
            <label for="setSafetyModel">ตรวจความปลอดภัย</label>
            <select class="field select-field" id="setSafetyModel">${optionListHtml(catalog.safety_models, d.safety_reviewer_model)}</select>
          </div>
        </div>
      </section>`;

    const privacyHtml = `
      <section class="tab-panel" role="tabpanel" id="panel-privacy" aria-labelledby="tab-privacy" data-panel="privacy" ${ctx.tab !== 'privacy' ? 'hidden' : ''}>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">ส่งภาพหน้าจอให้ Live</span>
            ${scopeBadge('reconnect')}
          </div>
          <div class="seg-group" id="setScreenModeRow" role="group" aria-label="ส่งภาพหน้าจอให้ Live">
            ${screenModes.map((m) => `<button type="button" class="seg-btn ${d.screen_stream_mode === m.id ? 'active' : ''}" data-screen-mode="${esc(m.id)}" aria-pressed="${d.screen_stream_mode === m.id}">${esc(m.label)}</button>`).join('')}
          </div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">บังหน้าต่างส่วนตัวอัตโนมัติ</span>
            ${scopeBadge('instant')}
          </div>
          <label class="toggle-row">
            <span class="setting-sub">ถมดำหน้าต่างรหัสผ่าน ธนาคาร และแท็บส่วนตัวก่อนส่งภาพ</span>
            <input type="checkbox" class="toggle-input" id="setPrivacyMask" ${d.privacy_mask_enabled ? 'checked' : ''} />
            <span class="toggle-track"></span>
          </label>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">คำที่ต้องการบังเพิ่มเติม</span>
            ${scopeBadge('instant')}
          </div>
          <div class="hint-line">ระบบบังรหัสผ่าน ธนาคาร และแท็บส่วนตัวให้อัตโนมัติอยู่แล้ว</div>
          <div class="input-row">
            <input class="field" id="inputPrivacyExclude" placeholder="เช่น Bitwarden, ธนาคาร, Incognito" aria-label="เพิ่มคำที่ต้องการบัง" />
            <button type="button" class="btn-mini" id="btnAddExclude">เพิ่ม</button>
          </div>
          <div id="privacyTagContainer">${renderPrivacyTagsHtml(excludes)}</div>
        </div>
      </section>`;

    const systemHtml = `
      <section class="tab-panel" role="tabpanel" id="panel-system" aria-labelledby="tab-system" data-panel="system" ${ctx.tab !== 'system' ? 'hidden' : ''}>
        <div class="setting-group">
          ${!keyReady
            ? `<div class="onboard-banner" role="note">
                <div class="onboard-title">เริ่มใช้งานครั้งแรก — ใส่คีย์ Gemini เพื่อเริ่มคุย</div>
                <div class="onboard-steps">
                  <span>1. สร้างคีย์ฟรีที่ Google AI Studio</span>
                  <span>2. วางคีย์ในช่องด้านล่าง</span>
                  <span>3. กดเพิ่มคีย์ แล้วคลิก Orb เพื่อคุย</span>
                </div>
              </div>`
            : ''}
          <div class="setting-head">
            <span class="setting-label">API Keys (Gemini)</span>
            ${scopeBadge('instant')}
          </div>
          <div class="kv">
            <span>สถานะ</span>
            <strong><span class="${keyReady ? 'dot-ok' : 'dot-err'} inline-dot"></span>${keyReady ? `พร้อมใช้ ${keyCount} คีย์` : 'ยังไม่มี API Key'}</strong>
          </div>
          <div id="apiKeyListContainer">${renderKeyListHtml(keysData)}</div>
          <div class="key-add-grid">
            <input class="field" type="password" autocomplete="off" id="inputNewApiKey" placeholder="เช่น AIzaSy... (วางคีย์จาก Google AI Studio)" aria-label="Gemini API Key" />
            <input class="field" id="inputNewApiLabel" placeholder="เช่น คีย์สำรอง" aria-label="ชื่อคีย์" />
            <button type="button" class="btn-mini on" id="btnAddApiKey">เพิ่มคีย์</button>
          </div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">อุปกรณ์เสียง (ระบบ Windows)</span>
          </div>
          <div class="kv"><span>ไมค์</span><strong>${esc(mic)}</strong></div>
          <div class="kv"><span>ลำโพง</span><strong>${esc(spk)}</strong></div>
          <div class="hint-line">ใช้ตามค่าเริ่มต้นของ Windows (ยังไม่รองรับการสลับจากหน้านี้)</div>
        </div>
        <div class="setting-group">
          <div class="setting-head">
            <span class="setting-label">สถานะเครื่อง &amp; ทดสอบ</span>
          </div>
          <div class="kv"><span>Core</span><strong>${esc(inspect?.core || 'hark-core')} · ${esc(inspect?.tools ?? '—')} เครื่องมือ</strong></div>
          <div class="kv"><span>Live</span><strong>${live?.active ? `เชื่อมต่ออยู่ (${esc(live.model || d.live_model)})` : 'พร้อมเชื่อมต่อ'}</strong></div>
          <div class="btn-row">
            <button type="button" class="btn-mini" id="btnTestSafety">ทดสอบ Safety</button>
            <button type="button" class="btn-mini" id="btnTestGhost">ทดสอบ Ghost</button>
          </div>
          <div class="hint-line">ค่าละเอียด (ขนาดภาพ, จังหวะตัดพูด, รายการแอปยกเว้น) แก้ได้ที่ settings.json</div>
        </div>
        <div class="setting-group">
          ${ctx.confirmQuit
            ? `<div class="confirm-strip danger" role="alert">
                <span>ออกจาก HarkOS ตอนนี้?</span>
                <div class="confirm-strip-actions">
                  <button type="button" class="btn-mini" id="btnCancelQuit">ยกเลิก</button>
                  <button type="button" class="btn-mini danger-ghost" id="btnConfirmQuit">ยืนยันออก</button>
                </div>
              </div>`
            : '<button type="button" class="btn-danger" id="btnQuitApp">ออกจาก HarkOS</button>'}
        </div>
      </section>`;

    cardBody.innerHTML = generalHtml + personaHtml + modelsHtml + privacyHtml + systemHtml;
    wireSettingsEvents(ctx);
  }

  function wireSettingsEvents(ctx) {
    // Tab 1: General
    cardBody.querySelectorAll('[data-display-mode]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const mode = btn.dataset.displayMode;
        const res = await callInvoke('set_display_mode', { mode });
        if (!res.ok) {
          showPill(`เปลี่ยนโหมดไม่สำเร็จ · ${maskHint(res.error)}`, 'error', 3200);
          return;
        }
        ctx.saved.display_mode = mode;
        ctx.draft.display_mode = mode;
        cardBody.querySelectorAll('[data-display-mode]').forEach((b) => {
          const on = b.dataset.displayMode === mode;
          b.classList.toggle('active', on);
          b.setAttribute('aria-pressed', String(on));
        });
        showPill(mode === 'headless' ? 'ซ่อนใน Tray แล้ว (กด Alt+` เรียกกลับ)' : 'เปลี่ยนโหมดแสดงผลแล้ว', 'amber', 2400);
        updateFooterState(ctx);
      });
    });

    const chkStealth = document.getElementById('setStealth');
    if (chkStealth) {
      chkStealth.onchange = () => {
        ctx.draft.stealth = Boolean(chkStealth.checked);
        updateFooterState(ctx);
      };
    }

    const btnNative = document.getElementById('btnNativeDcompOrb');
    if (btnNative) {
      btnNative.onclick = async () => {
        btnNative.disabled = true;
        try {
          if (ctx.nativeOrbRunning) {
            await callInvoke('stop_native_dcomp_orb');
            ctx.nativeOrbRunning = false;
            showPill('ปิดโหมดแสดงผลพิเศษแล้ว', 'default', 2200);
          } else {
            const r = await callInvoke('start_native_dcomp_orb');
            if (r.ok) {
              ctx.nativeOrbRunning = true;
              showPill('เปิดโหมดแสดงผลพิเศษแล้ว', 'emerald', 2600);
            } else {
              showPill(`เปิดไม่สำเร็จ · ${maskHint(r.error)}`, 'error', 3400);
            }
          }
          btnNative.textContent = ctx.nativeOrbRunning ? 'ปิดโหมดพิเศษ' : 'เปิดโหมดพิเศษ';
          btnNative.classList.toggle('on', ctx.nativeOrbRunning);
        } finally {
          btnNative.disabled = false;
        }
      };
    }

    // Tab 2: Persona Identity, Reply Length, Presets & Traits
    const inputAssistantName = document.getElementById('setAssistantName');
    if (inputAssistantName) {
      inputAssistantName.addEventListener('input', () => {
        ctx.draft.assistant_name = inputAssistantName.value.slice(0, 40);
        updateFooterState(ctx);
        if (ctx.previewOpen) schedulePromptPreview(ctx);
      });
    }
    const inputUserCallName = document.getElementById('setUserCallName');
    if (inputUserCallName) {
      inputUserCallName.addEventListener('input', () => {
        ctx.draft.user_call_name = inputUserCallName.value.slice(0, 40);
        updateFooterState(ctx);
        if (ctx.previewOpen) schedulePromptPreview(ctx);
      });
    }
    cardBody.querySelectorAll('[data-reply-length]').forEach((btn) => {
      btn.addEventListener('click', () => {
        ctx.draft.reply_length = btn.dataset.replyLength;
        cardBody.querySelectorAll('[data-reply-length]').forEach((b) => {
          const on = b.dataset.replyLength === ctx.draft.reply_length;
          b.classList.toggle('active', on);
          b.setAttribute('aria-pressed', String(on));
        });
        updateFooterState(ctx);
        if (ctx.previewOpen) schedulePromptPreview(ctx);
      });
    });

    cardBody.querySelectorAll('[data-persona-preset]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const id = btn.dataset.personaPreset;
        ctx.draft.persona_preset = id;
        const preset = (ctx.catalog.persona_presets || []).find((p) => p.id === id);
        if (id !== 'custom' && Array.isArray(preset?.default_traits)) {
          ctx.draft.persona_traits = normalizeTraits(preset.default_traits);
          showPill('ปรับนิสัยย่อยตามพรีเซ็ตแล้ว', 'amber', 1800);
        }
        renderSettingsPanels(ctx);
        updateFooterState(ctx);
        if (ctx.previewOpen) schedulePromptPreview(ctx);
      });
    });

    cardBody.querySelectorAll('[data-trait-id]').forEach((chip) => {
      chip.addEventListener('click', () => {
        const id = chip.dataset.traitId;
        const set = new Set(ctx.draft.persona_traits);
        if (set.has(id)) set.delete(id);
        else set.add(id);
        ctx.draft.persona_traits = normalizeTraits(Array.from(set));
        chip.setAttribute('aria-pressed', String(set.has(id)));
        updateFooterState(ctx);
        if (ctx.previewOpen) schedulePromptPreview(ctx);
      });
    });

    const txtInstr = document.getElementById('setInstruction');
    const instrCount = document.getElementById('instructionCount');
    if (txtInstr) {
      txtInstr.addEventListener('input', () => {
        ctx.draft.system_instruction = txtInstr.value.slice(0, 2000);
        if (instrCount) instrCount.textContent = `${ctx.draft.system_instruction.length} / 2000`;
        updateFooterState(ctx);
        if (ctx.previewOpen) schedulePromptPreview(ctx);
      });
    }

    const previewDetails = document.getElementById('promptPreviewDetails');
    if (previewDetails) {
      previewDetails.addEventListener('toggle', () => {
        ctx.previewOpen = previewDetails.open;
        if (ctx.previewOpen) schedulePromptPreview(ctx);
      });
    }

    // Tab 3: Voice & Models
    const selLive = document.getElementById('setLiveModel');
    if (selLive) {
      selLive.onchange = () => {
        ctx.draft.live_model = selLive.value;
        renderSettingsPanels(ctx);
        updateFooterState(ctx);
      };
    }
    const selVoice = document.getElementById('setVoice');
    if (selVoice) {
      selVoice.onchange = () => {
        ctx.draft.voice = selVoice.value;
        updateFooterState(ctx);
      };
    }
    const chkSearch = document.getElementById('setGoogleSearch');
    if (chkSearch) {
      chkSearch.onchange = () => {
        if (!modelSupportsSearch(ctx.catalog, ctx.draft.live_model)) {
          chkSearch.checked = false;
          ctx.draft.google_search = false;
        } else {
          ctx.draft.google_search = Boolean(chkSearch.checked);
        }
        updateFooterState(ctx);
      };
    }
    const selVision = document.getElementById('setVisionModel');
    if (selVision) {
      selVision.onchange = () => {
        ctx.draft.vision_model = selVision.value;
        updateFooterState(ctx);
      };
    }
    const selSafety = document.getElementById('setSafetyModel');
    if (selSafety) {
      selSafety.onchange = () => {
        ctx.draft.safety_reviewer_model = selSafety.value;
        updateFooterState(ctx);
      };
    }

    // Tab 4: Screen & Privacy
    cardBody.querySelectorAll('[data-screen-mode]').forEach((btn) => {
      btn.addEventListener('click', () => {
        ctx.draft.screen_stream_mode = btn.dataset.screenMode;
        cardBody.querySelectorAll('[data-screen-mode]').forEach((b) => {
          const on = b.dataset.screenMode === ctx.draft.screen_stream_mode;
          b.classList.toggle('active', on);
          b.setAttribute('aria-pressed', String(on));
        });
        updateFooterState(ctx);
      });
    });
    const chkMask = document.getElementById('setPrivacyMask');
    if (chkMask) {
      chkMask.onchange = () => {
        ctx.draft.privacy_mask_enabled = Boolean(chkMask.checked);
        updateFooterState(ctx);
      };
    }

    const inputEx = document.getElementById('inputPrivacyExclude');
    const btnAddEx = document.getElementById('btnAddExclude');
    const commitExcludes = async (nextList, msg) => {
      const res = await callInvoke('save_privacy_excludes', { patterns: nextList });
      if (res.ok) {
        ctx.excludes = Array.isArray(res.data) ? res.data : nextList;
        renderSettingsPanels(ctx);
        showPill(msg, 'emerald', 2000);
      } else {
        showPill(`บันทึกคำบังไม่สำเร็จ · ${maskHint(res.error)}`, 'error', 3200);
      }
    };
    const addExclude = () => {
      const val = (inputEx?.value || '').trim();
      if (!val) return;
      if (ctx.excludes.includes(val)) {
        inputEx.value = '';
        return;
      }
      commitExcludes([...ctx.excludes, val], 'บันทึกแล้ว · มีผลใน 2 วิ');
    };
    if (btnAddEx) btnAddEx.onclick = addExclude;
    if (inputEx) {
      inputEx.addEventListener('keydown', (e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          addExclude();
        }
      });
    }
    cardBody.querySelectorAll('[data-del-exclude]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const target = btn.dataset.delExclude;
        commitExcludes(ctx.excludes.filter((p) => p !== target), 'ลบคำบังแล้ว · มีผลใน 2 วิ');
      });
    });

    // Tab 5: API Keys & System
    const keyInput = document.getElementById('inputNewApiKey');
    const labelInput = document.getElementById('inputNewApiLabel');
    const btnAddKey = document.getElementById('btnAddApiKey');
    const submitNewKey = async () => {
      const rawKey = (keyInput?.value || '').trim();
      const label = (labelInput?.value || '').trim();
      if (!rawKey) {
        showPill('วาง API Key ก่อนกดเพิ่มคีย์', 'error', 2400);
        return;
      }
      if (btnAddKey) btnAddKey.disabled = true;
      try {
        const res = await callInvoke('add_api_key', {
          key: rawKey,
          label: label || null,
        });
        if (keyInput) keyInput.value = '';
        if (res.ok) {
          ctx.keysData = res.data;
          if (labelInput) labelInput.value = '';
          renderSettingsPanels(ctx);
          showPill('เพิ่ม API Key แล้ว', 'emerald', 2200);
        } else {
          showPill(`เพิ่มคีย์ไม่สำเร็จ · ${maskHint(res.error)}`, 'error', 3600);
        }
      } finally {
        if (btnAddKey) btnAddKey.disabled = false;
      }
    };
    if (btnAddKey) btnAddKey.onclick = submitNewKey;
    if (keyInput) {
      keyInput.addEventListener('keydown', (e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          submitNewKey();
        }
      });
    }

    cardBody.querySelectorAll('[data-del-key]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        btn.disabled = true;
        const res = await callInvoke('remove_api_key', { id: btn.dataset.delKey });
        if (res.ok) {
          ctx.keysData = res.data;
          renderSettingsPanels(ctx);
          showPill('ลบ API Key แล้ว', 'default', 2200);
        } else {
          showPill(`ลบคีย์ไม่สำเร็จ · ${maskHint(res.error)}`, 'error', 3400);
          btn.disabled = false;
        }
      });
    });

    const btnSafety = document.getElementById('btnTestSafety');
    if (btnSafety) {
      btnSafety.onclick = async () => {
        if (btnSafety.disabled) return;
        btnSafety.disabled = true;
        try { await testSafety?.(); } finally { btnSafety.disabled = false; }
      };
    }
    const btnGhost = document.getElementById('btnTestGhost');
    if (btnGhost) btnGhost.onclick = () => testGhost?.();

    const btnQuit = document.getElementById('btnQuitApp');
    if (btnQuit) {
      btnQuit.onclick = () => {
        ctx.confirmQuit = true;
        renderSettingsPanels(ctx);
      };
    }
    const btnCancelQuit = document.getElementById('btnCancelQuit');
    if (btnCancelQuit) {
      btnCancelQuit.onclick = () => {
        ctx.confirmQuit = false;
        renderSettingsPanels(ctx);
      };
    }
    const btnConfirmQuit = document.getElementById('btnConfirmQuit');
    if (btnConfirmQuit) {
      btnConfirmQuit.onclick = () => callInvoke('quit_app');
    }
  }

  async function saveCurrentSettings() {
    const ctx = settingsCtx;
    if (!ctx || ctx.saving || !isSettingsDirty(ctx)) return;
    ctx.saving = true;
    ctx.confirmDiscard = false;
    renderSettingsFooter(ctx);
    try {
      const supportsSearch = modelSupportsSearch(ctx.catalog, ctx.draft.live_model);
      const payload = {};
      for (const key of ALL_SETTINGS_KEYS) {
        if (key === 'google_search') {
          payload[key] = supportsSearch ? Boolean(ctx.draft.google_search) : false;
        } else if (key === 'persona_traits') {
          payload[key] = normalizeTraits(ctx.draft.persona_traits);
        } else if (key === 'system_instruction') {
          payload[key] = String(ctx.draft.system_instruction || '').trim().slice(0, 2000);
        } else if (key === 'assistant_name' || key === 'user_call_name') {
          payload[key] = String(ctx.draft[key] || '').trim().slice(0, 40);
        } else {
          payload[key] = ctx.draft[key];
        }
      }

      const willReconnect = isLiveActive() && needsLiveReconnect(ctx);
      const res = await callInvoke('save_app_settings', { settings: payload });
      if (res.ok) {
        const clean = res.data ? cloneSettings(res.data, ctx.defaults) : cloneSettings(payload, ctx.defaults);
        ctx.saved = clean;
        ctx.draft = cloneSettings(clean, ctx.defaults);
        if (ctx.seq === renderSeq && settingsCtx === ctx) {
          renderSettingsPanels(ctx);
        }
        if (willReconnect && typeof restartLive === 'function') {
          await restartLive();
        } else {
          showPill('บันทึกการตั้งค่าแล้ว', 'emerald', 2400);
        }
      } else {
        showPill(`บันทึกไม่สำเร็จ · ${maskHint(res.error)}`, 'error', 3800);
      }
    } finally {
      if (settingsCtx === ctx) {
        ctx.saving = false;
        renderSettingsFooter(ctx);
      }
    }
  }

  async function settings(initialTab = '') {
    resetCardChrome();
    const seq = ++renderSeq;
    modeCard?.classList.add('is-settings');
    stage?.classList.add('settings-open');
    cardBody.classList.add('is-settings');
    cardTitle.textContent = 'ตั้งค่า HarkOS';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดการตั้งค่า...</div>';

    const [catRes, cfgRes, keysRes, exRes, stRes, audRes, liveRes, nativeRes] = await Promise.all([
      callInvoke('get_settings_catalog'),
      callInvoke('get_app_settings'),
      callInvoke('list_api_keys'),
      callInvoke('get_privacy_excludes'),
      callCore('tool.call', { name: 'self_inspect', args: { action: 'status' } }),
      callCore('audio.devices'),
      callInvoke('live_status'),
      callInvoke('native_dcomp_orb_status'),
    ]);
    if (seq !== renderSeq) return;

    if (!catRes.ok || !catRes.data) {
      cardBody.innerHTML = `<div class="err-note">โหลดรายการตัวเลือกไม่สำเร็จ: ${esc(maskHint(catRes.error))}</div><button type="button" class="btn-mini" id="btnRetrySettings">ลองใหม่</button>`;
      document.getElementById('btnRetrySettings').onclick = () => settings(initialTab);
      return;
    }

    const catalog = catRes.data;
    const defaults = catalog.defaults || {};
    const saved = cloneSettings(cfgRes.ok && cfgRes.data ? cfgRes.data : {}, defaults);
    const keysData = keysRes.ok ? keysRes.data : { ready: false, env_key: false, keys: [] };
    const noKeys = !keysData?.ready || !(keysData?.keys || []).length;
    const chosenTab = initialTab && SETTINGS_TABS.some((t) => t.id === initialTab)
      ? initialTab
      : (noKeys ? 'system' : (activeSettingsTab || 'general'));
    activeSettingsTab = chosenTab;

    settingsCtx = {
      seq,
      tab: chosenTab,
      catalog,
      defaults,
      saved,
      draft: cloneSettings(saved, defaults),
      keysData,
      excludes: exRes.ok && Array.isArray(exRes.data) ? exRes.data : [],
      inspect: stRes.ok ? stRes.data : {},
      audio: audRes.ok ? audRes.data : {},
      live: liveRes.ok ? liveRes.data : {},
      nativeOrbRunning: Boolean(nativeRes.ok && nativeRes.data?.running),
      previewOpen: false,
      previewText: '',
      saving: false,
      confirmDiscard: false,
      confirmQuit: false,
    };

    renderSettingsChrome(settingsCtx);
    renderSettingsPanels(settingsCtx);
  }

  function hasUnsavedChanges() {
    return isSettingsDirty(settingsCtx);
  }

  function isConfirmDiscardOpen() {
    return Boolean(settingsCtx?.confirmDiscard);
  }

  function dismissConfirmDiscard() {
    if (!settingsCtx?.confirmDiscard) return false;
    settingsCtx.confirmDiscard = false;
    renderSettingsFooter(settingsCtx);
    return true;
  }

  function promptUnsavedClose() {
    if (!settingsCtx) return;
    settingsCtx.confirmDiscard = true;
    renderSettingsFooter(settingsCtx);
    const stayBtn = document.getElementById('btnStaySettings');
    if (stayBtn) stayBtn.focus();
  }

  function cancel() {
    ++renderSeq;
    resetCardChrome();
  }

  return {
    feed,
    dictate,
    read,
    settings,
    cancel,
    saveSettings: saveCurrentSettings,
    hasUnsavedChanges,
    isConfirmDiscardOpen,
    dismissConfirmDiscard,
    promptUnsavedClose,
  };
};
