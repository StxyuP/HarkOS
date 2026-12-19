// Pluggable Mode Registry for HarkOS Orb Commander — add new modes as single entries here.
window.createOrbModes = function createOrbModes({ callInvoke, callCore, showPill, esc, cardTitle, cardBody, isLiveActive, restartLive }) {
  let renderSeq = 0;
  async function feed() {
    const seq = ++renderSeq;
    cardTitle.textContent = 'Feed · Receipts';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดประวัติคำสั่ง...</div>';
    const res = await callCore('receipt.recent', { limit: 8 });
    if (seq !== renderSeq) return;
    if (!res.ok) {
      cardBody.innerHTML = `<div class="err-note">โหลดไม่สำเร็จ: ${esc(res.error)}</div>`;
      return;
    }
    const rows = res.data?.receipts || [];
    if (!rows.length) {
      cardBody.innerHTML = `
        <div class="muted-note">ยังไม่มีคำสั่งที่แก้ไขไฟล์หรือระบบในเซสชันนี้</div>
        <button type="button" class="btn-mini" id="btnRefreshFeed">รีเฟรช</button>`;
      document.getElementById('btnRefreshFeed').onclick = feed;
      return;
    }
    cardBody.innerHTML = rows.map((r, idx) => {
      const title = `${r.tool || ''}.${r.action || ''}`.replace(/^\.|\.$/g, '') || 'action';
      const sub = (r.target || r.summary || r.ts || '').toString();
      const canUndo = r.tool === 'files' && r.undo && r.target;
      return `<div class="row">
        <span class="dot-ok"></span>
        <div class="row-main">
          <div class="row-title">${esc(title)}</div>
          <div class="row-sub">${esc(sub || 'completed')}</div>
        </div>
        ${canUndo ? `<button type="button" class="btn-mini" data-undo-idx="${idx}">Undo</button>` : ''}
      </div>`;
    }).join('') + `<button type="button" class="btn-mini" id="btnRefreshFeed">รีเฟรช</button>`;

    document.getElementById('btnRefreshFeed').onclick = feed;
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
          showPill(`ย้อนกลับไฟล์แล้ว: ${item.target}`, 'amber', 2600);
          feed();
        } else {
          showPill(`Undo ไม่สำเร็จ: ${u.data?.error || u.error}`, 'error', 3600);
          btn.disabled = false;
        }
      });
    });
  }

  async function dictate() {
    const seq = ++renderSeq;
    cardTitle.textContent = 'Dictate · 3 Modes';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดข้อมูล Dictate...</div>';
    const [statusRes, cfgRes, histRes, dictRes] = await Promise.all([
      callInvoke('dictate_status'),
      callInvoke('get_app_settings'),
      callCore('tool.call', { name: 'dictate', args: { action: 'history', limit: 4 } }),
      callCore('tool.call', { name: 'dictate', args: { action: 'dictionary_list' } }),
    ]);
    if (seq !== renderSeq) return;
    const isActive = statusRes.ok && Boolean(statusRes.data?.active);
    let selectedMode = (isActive ? statusRes.data?.mode : cfgRes.data?.dictate_mode) || 'smart';
    const rawStyle = (isActive ? statusRes.data?.style : cfgRes.data?.dictate_style) || 'smart';
    let selectedStyle = ['smart', 'natural', 'formal'].includes(rawStyle) ? rawStyle : 'smart';
    let selectedLang = (isActive ? statusRes.data?.target_lang : cfgRes.data?.dictate_target_lang) || 'en';
    const items = histRes.ok ? (histRes.data?.items || []) : [];
    const pmap = dictRes.ok ? (dictRes.data?.phonetic_map || {}) : {};
    const entries = Object.entries(pmap);

    const styleHint = {
      smart: 'ตัดคำฟุ่มเฟือย + แก้คำกลางประโยค + จำคำใหม่ลงพจนานุกรมอัตโนมัติ',
      natural: 'คงน้ำเสียงพูดที่เป็นธรรมชาติ เกลาเฉพาะคำติดปากเบา ๆ ไม่เปลี่ยนสำนวน',
      formal: 'เรียบเรียงภาษาสุภาพเป็นทางการ เหมาะกับอีเมลและเอกสาร',
    };
    const modeHint = {
      smart: styleHint[selectedStyle] || styleHint.smart,
      verbatim: 'พิมพ์ตรงตามที่พูด 100% ไม่ตัดคำ (เหมาะกับนิยาย/บทพูด/ชื่อเฉพาะ)',
      translate: 'พูดไทย → พิมพ์เป็นภาษาปลายทางสดๆ รอบเดียว (Single-Hop)',
    };

    const dictHtml = entries.length
      ? entries.slice(0, 5).map(([spoken, canonical]) => `
          <div class="row">
            <div class="row-main"><div class="row-title">${esc(spoken)} → ${esc(canonical)}</div></div>
            <button type="button" class="btn-mini" data-del-term="${esc(spoken)}">ลบ</button>
          </div>`).join('')
      : '<div class="muted-note">ยังไม่มีคำศัพท์เฉพาะที่สอนไว้</div>';

    const histHtml = items.length
      ? items.slice(0, 3).map((it) => {
          const txt = it.final_text || it.raw_text || String(it);
          const tag = it.mode ? `[${it.mode}] ` : '';
          return `<div class="row"><div class="row-main"><div class="row-title">${esc(tag + txt)}</div></div></div>`;
        }).join('')
      : '<div class="muted-note">ยังไม่มีประวัติการพิมพ์ด้วยเสียง</div>';

    const styleRowHtml = selectedMode === 'smart'
      ? `<div class="seg-group" id="dictStyleRow">
          ${[['smart', 'Smart'], ['natural', 'Natural'], ['formal', 'Formal']].map(([k, lbl]) => `<button type="button" class="seg-btn ${selectedStyle === k ? 'active' : ''}" data-dict-style="${k}">${lbl}</button>`).join('')}
        </div>`
      : '';

    const langRowHtml = selectedMode === 'translate'
      ? `<div class="seg-group" id="dictLangRow">
          ${['en', 'jp', 'ko', 'cn'].map((c) => `<button type="button" class="seg-btn ${selectedLang === c ? 'active cyan' : ''}" data-dict-lang="${c}">${c.toUpperCase()}</button>`).join('')}
        </div>`
      : '';

    cardBody.innerHTML = `
      <div class="card-section">
        <div class="seg-group" id="dictModeRow">
          <button type="button" class="seg-btn ${selectedMode === 'smart' ? 'active' : ''}" data-dict-mode="smart">Smart</button>
          <button type="button" class="seg-btn ${selectedMode === 'verbatim' ? 'active silver' : ''}" data-dict-mode="verbatim">Verbatim</button>
          <button type="button" class="seg-btn ${selectedMode === 'translate' ? 'active cyan' : ''}" data-dict-mode="translate">Translate</button>
        </div>
        ${styleRowHtml}${langRowHtml}
        <div class="muted-note">${esc(modeHint[selectedMode] || modeHint.smart)}</div>
        <button type="button" class="btn-primary" id="btnToggleLiveDictate">${isActive ? 'หยุดพิมพ์สด (Stop)' : 'เริ่มพิมพ์สด (Alt+Shift+D)'}</button>
        <label class="toggle-row">
          <span>พิมพ์ลงเคอร์เซอร์อัตโนมัติ</span>
          <input type="checkbox" class="toggle-input" id="chkAutoType" checked />
          <span class="toggle-track"></span>
        </label>
        <div class="live-box" id="dictateLiveBox">${esc(statusRes.data?.text || (isActive ? 'กำลังฟัง… พูดได้เลยครับ' : 'วางเคอร์เซอร์ไว้ในช่องพิมพ์ แล้วกด Alt+Shift+D'))}</div>
      </div>
      <div class="card-section">
        <div class="sec-label">สอนคำศัพท์ใหม่ (Spoken → Canonical)</div>
        <div class="input-row">
          <input class="field" id="dictSpoken" placeholder="คำที่พูด เช่น ฮาร์ค" />
          <input class="field" id="dictCanon" placeholder="คำที่ถูก เช่น HarkOS" />
        </div>
        <button type="button" class="btn-mini" id="btnAddTerm">เพิ่มคำศัพท์</button>
      </div>
      <div class="sec-label">คำศัพท์ที่สอนไว้ (${entries.length})</div>
      ${dictHtml}
      <div class="sec-label">ประวัติล่าสุด (${items.length})</div>
      ${histHtml}`;

    cardBody.querySelectorAll('[data-dict-mode]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        selectedMode = btn.dataset.dictMode;
        await callInvoke('set_dictate_prefs', { mode: selectedMode, targetLang: selectedLang, style: selectedStyle });
        dictate();
      });
    });

    cardBody.querySelectorAll('[data-dict-style]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        selectedStyle = btn.dataset.dictStyle;
        await callInvoke('set_dictate_prefs', { mode: selectedMode, targetLang: selectedLang, style: selectedStyle });
        dictate();
      });
    });

    cardBody.querySelectorAll('[data-dict-lang]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        selectedLang = btn.dataset.dictLang;
        await callInvoke('set_dictate_prefs', { mode: selectedMode, targetLang: selectedLang, style: selectedStyle });
        dictate();
      });
    });

    document.getElementById('btnToggleLiveDictate').onclick = async () => {
      const btn = document.getElementById('btnToggleLiveDictate');
      btn.disabled = true;
      if (!isActive) {
        const autoType = Boolean(document.getElementById('chkAutoType')?.checked);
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
          showPill(`Dictate (${tag}) เริ่มแล้ว — พูดเพื่อพิมพ์สด`, tone, 2800);
          dictate();
        } else {
          showPill(`เริ่ม Dictate ไม่สำเร็จ: ${startRes.error}`, 'error', 3600);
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
        showPill('กรอกทั้งคำที่พูดและคำที่ต้องการก่อนครับ', 'error', 2600);
        return;
      }
      const add = await callCore('tool.call', {
        name: 'dictate',
        args: { action: 'dictionary_add', spoken, canonical, kind: 'term' },
      });
      if (add.ok && !add.data?.error) {
        showPill(`บันทึกคำศัพท์: ${spoken} → ${canonical}`, 'amber', 2600);
        dictate();
      } else {
        showPill(`เพิ่มไม่สำเร็จ: ${add.data?.error || add.error}`, 'error', 3400);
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
          showPill(`ลบคำศัพท์: ${spoken}`, 'default', 2200);
          dictate();
        } else {
          showPill(`ลบไม่สำเร็จ: ${del.data?.error || del.error}`, 'error', 3200);
        }
      });
    });
  }

  async function read() {
    const seq = ++renderSeq;
    cardTitle.textContent = 'Read Aloud · Local TTS';
    const stRes = await callCore('tool.call', { name: 'read_aloud', args: { action: 'status' } });
    if (seq !== renderSeq) return;
    const st = stRes.ok ? stRes.data : {};
    const isReading = st?.status === 'reading' || st?.status === 'speaking_local' || Boolean(st?.speaking);
    const statusLine = st?.title
      ? `${isReading ? '🔊 กำลังอ่าน' : '⏸ พักอยู่'}: ${st.title} (${st.chunk || 1}/${st.total_chunks || 1})`
      : 'พร้อมอ่านข้อความจากคลิปบอร์ด ไฟล์ หรือ URL ด้วยเสียงเครื่อง';

    cardBody.innerHTML = `
      <div class="muted-note" id="readStatusLine">${esc(statusLine)}</div>
      <div class="input-row">
        <input class="field" id="readSourceInput" placeholder="วาง URL หรือ path ไฟล์ (เว้นว่าง=คลิปบอร์ด)" />
        <button type="button" class="btn-mini" id="btnReadGo">▶ อ่าน</button>
      </div>
      <div class="btn-row">
        <button type="button" class="btn-mini" id="btnReadClip">▶ คลิปบอร์ด</button>
        <button type="button" class="btn-mini" id="btnReadStop">■ หยุด</button>
      </div>
      <div class="btn-row">
        <button type="button" class="btn-mini" id="btnReadPrev">← ก่อนหน้า</button>
        <button type="button" class="btn-mini" id="btnReadNext">ถัดไป →</button>
      </div>`;

    let readBusy = false;
    async function runRead(args, okLabel) {
      if (readBusy) return;
      readBusy = true;
      try {
        const r = await callCore('tool.call', { name: 'read_aloud', args });
        if (r.ok && !r.data?.error) {
          showPill(okLabel || r.data?.title || 'Read Aloud OK', 'amber', 2600);
          if (seq === renderSeq) read();
        } else {
          showPill(r.data?.error || r.error || 'อ่านไม่สำเร็จ', 'error', 3600);
        }
      } finally {
        readBusy = false;
      }
    }

    document.getElementById('btnReadGo').onclick = () => {
      const src = document.getElementById('readSourceInput').value.trim() || 'clipboard';
      runRead({ action: 'start', source: src, speak: 'local' }, `กำลังอ่าน: ${src}`);
    };
    document.getElementById('btnReadClip').onclick = () =>
      runRead({ action: 'start', source: 'clipboard', speak: 'local' }, 'กำลังอ่านจากคลิปบอร์ด...');
    document.getElementById('btnReadStop').onclick = () =>
      runRead({ action: 'stop' }, 'หยุดอ่านแล้ว');
    document.getElementById('btnReadPrev').onclick = () =>
      runRead({ action: 'previous', speak: 'local' }, 'ย้อนกลับย่อหน้าก่อนหน้า');
    document.getElementById('btnReadNext').onclick = () =>
      runRead({ action: 'next', speak: 'local' }, 'อ่านย่อหน้าถัดไป');
  }

  async function settings() {
    const seq = ++renderSeq;
    cardTitle.textContent = 'Settings · HarkOS';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดการตั้งค่าระบบจริง...</div>';
    const [stRes, audRes, keyRes, cfgRes, liveRes] = await Promise.all([
      callCore('tool.call', { name: 'self_inspect', args: { action: 'status' } }),
      callCore('audio.devices'),
      callInvoke('get_key_pool_status'),
      callInvoke('get_app_settings'),
      callInvoke('live_status'),
    ]);
    if (seq !== renderSeq) return;
    const st = stRes.ok ? stRes.data : {};
    const aud = audRes.ok ? audRes.data : {};
    const keys = keyRes.ok ? keyRes.data : {};
    const cfg = cfgRes.ok && cfgRes.data ? cfgRes.data : {
      live_model: 'gemini-4-live',
      vision_model: 'gemini-3.5-flash-lite',
      safety_reviewer_model: 'gemini-decision-2',
      voice: 'Aoede',
      google_search: true,
      stealth: false,
      system_instruction: '',
    };
    const live = liveRes.ok ? liveRes.data : {};
    const mic = aud?.inputs?.[0]?.name || 'ไม่พบไมโครโฟน';
    const spk = aud?.outputs?.[0]?.name || 'ไม่พบลำโพง';
    const keyLabel = keys.ready ? `พร้อมใช้ (${keys.pool_count || 1} keys)` : 'ยังไม่พบ API Key';

    const opt = (list, cur) => list.map(([v, label]) =>
      `<option value="${esc(v)}"${v === cur ? ' selected' : ''}>${esc(label)}</option>`
    ).join('');

    const liveModels = [
      ['gemini-4-live', 'Gemini 4 Live (Default · 65K TPM)'],
      ['gemini-live-1', 'Gemini Live 1 (Production · 20 RPD)'],
      ['gemini-live-duplex-1', 'Gemini Live Duplex 1 (5 RPD)'],
      ['gemini-3.1-flash-live-preview', 'Gemini 3.1 Flash Live (Legacy)'],
    ];
    const visionModels = [
      ['gemini-3.5-flash-lite', 'Gemini 3.5 Flash-Lite (Default · 500 RPD)'],
      ['gemini-2.5-flash-lite', 'Gemini 2.5 Flash-Lite (Fast · Free)'],
      ['gemma-4-31b-it', 'Gemma 4 31B (Multimodal · Free)'],
      ['gemma-4-26b-a4b-it', 'Gemma 4 26B MoE (Free)'],
      ['gemini-4-hydrogen', 'Gemini 4 Hydrogen (Free · Slower)'],
      ['gemini-4-neon', 'Gemini 4 Neon (Paid · Deep)'],
      ['gemini-4-carbon', 'Gemini 4 Carbon (Paid · Flagship)'],
    ];
    const safetyModels = [
      ['gemini-decision-2', 'Gemini Decision 2 (Default · 10K RPD)'],
      ['gemini-3.5-flash-lite', 'Gemini 3.5 Flash-Lite (500 RPD)'],
      ['gemini-2.5-flash-lite', 'Gemini 2.5 Flash-Lite (Free)'],
    ];
    const voices = [
      ['Aoede', 'Aoede'], ['Puck', 'Puck'], ['Charon', 'Charon'],
      ['Kore', 'Kore'], ['Fenrir', 'Fenrir'], ['Zephyr', 'Zephyr'],
    ];

    let curSearch = Boolean(cfg.google_search);
    let curStealth = Boolean(cfg.stealth);

    cardBody.innerHTML = `
      <div class="card-section">
        <div class="sec-label">โมเดลและเสียง</div>
        <div class="set-row">
          <span>Live Model</span>
          <select class="field select-field" id="setLiveModel">${opt(liveModels, cfg.live_model)}</select>
        </div>
        <div class="set-row">
          <span>Vision / Work</span>
          <select class="field select-field" id="setVisionModel">${opt(visionModels, cfg.vision_model)}</select>
        </div>
        <div class="set-row">
          <span>Safety Gate</span>
          <select class="field select-field" id="setSafetyModel">${opt(safetyModels, cfg.safety_reviewer_model || 'gemini-decision-2')}</select>
        </div>
        <div class="set-row">
          <span>Voice</span>
          <select class="field select-field" id="setVoice">${opt(voices, cfg.voice)}</select>
        </div>
      </div>
      <div class="card-section">
        <div class="sec-label">บุคลิก / คำสั่งเริ่มต้น</div>
        <input class="field" id="setInstruction" value="${esc(cfg.system_instruction || '')}" placeholder="เช่น ตอบภาษาไทยกระชับ เป็นกันเอง" />
        <div class="btn-row">
          <button type="button" class="btn-mini ${curSearch ? 'on' : ''}" id="btnSetSearch">Search: ${curSearch ? 'ON' : 'OFF'}</button>
          <button type="button" class="btn-mini ${curStealth ? 'on' : ''}" id="btnSetStealth">Stealth: ${curStealth ? 'ON' : 'OFF'}</button>
        </div>
        <button type="button" class="btn-primary" id="btnSaveSettings">บันทึกการตั้งค่า</button>
      </div>
      <div class="card-section">
        <div class="sec-label">สถานะฮาร์ดแวร์และระบบ</div>
        <div class="kv"><span>Core</span><strong>${esc(st?.core || 'hark-core')} · ${esc(st?.tools || 13)} tools</strong></div>
        <div class="kv"><span>Gemini Keys</span><strong>${esc(keyLabel)}</strong></div>
        <div class="kv"><span>Live</span><strong>${live?.active ? `Active (${esc(live.model || cfg.live_model)})` : 'Idle'}</strong></div>
        <div class="kv"><span>Mic</span><strong>${esc(mic)}</strong></div>
        <div class="kv"><span>Speaker</span><strong>${esc(spk)}</strong></div>
        <div class="btn-row">
          <button type="button" class="btn-mini" id="btnTestSafety">ทดสอบ Safety</button>
          <button type="button" class="btn-mini" id="btnTestGhost">ทดสอบ Ghost</button>
        </div>
      </div>
      <button type="button" class="btn-danger" id="btnQuitApp">ออกจากโปรแกรม (Quit HarkOS)</button>`;

    const btnSearch = document.getElementById('btnSetSearch');
    const btnStealth = document.getElementById('btnSetStealth');
    btnSearch.onclick = () => {
      curSearch = !curSearch;
      btnSearch.textContent = `Search: ${curSearch ? 'ON' : 'OFF'}`;
      btnSearch.classList.toggle('on', curSearch);
    };
    btnStealth.onclick = () => {
      curStealth = !curStealth;
      btnStealth.textContent = `Stealth: ${curStealth ? 'ON' : 'OFF'}`;
      btnStealth.classList.toggle('on', curStealth);
    };

    const btnSave = document.getElementById('btnSaveSettings');
    btnSave.onclick = async () => {
      if (btnSave.disabled) return;
      btnSave.disabled = true;
      try {
        const payload = {
          live_model: document.getElementById('setLiveModel').value,
          vision_model: document.getElementById('setVisionModel').value,
          safety_reviewer_model: document.getElementById('setSafetyModel').value,
          voice: document.getElementById('setVoice').value,
          google_search: curSearch,
          stealth: curStealth,
          system_instruction: document.getElementById('setInstruction').value.trim(),
          dictate_mode: cfg.dictate_mode || 'smart',
          dictate_style: cfg.dictate_style || 'smart',
          dictate_target_lang: cfg.dictate_target_lang || 'en',
        };
        const liveChanged =
          payload.live_model !== cfg.live_model ||
          payload.voice !== cfg.voice ||
          payload.google_search !== Boolean(cfg.google_search) ||
          payload.system_instruction !== (cfg.system_instruction || '').trim();
        const saved = await callInvoke('save_app_settings', { settings: payload });
        if (saved.ok) {
          if (isLiveActive() && liveChanged && typeof restartLive === 'function') {
            await restartLive();
          } else {
            showPill(`บันทึกแล้ว (${payload.live_model} · ${payload.voice})`, 'amber', 2800);
          }
          if (seq === renderSeq) settings();
        } else {
          showPill(`บันทึกไม่สำเร็จ: ${saved.error}`, 'error', 3600);
        }
      } finally {
        btnSave.disabled = false;
      }
    };

    const btnSafety = document.getElementById('btnTestSafety');
    btnSafety.onclick = async () => {
      if (btnSafety.disabled) return;
      btnSafety.disabled = true;
      try {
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
      } finally {
        btnSafety.disabled = false;
      }
    };

    document.getElementById('btnTestGhost').onclick = async () => {
      const res = await callInvoke('ghost_cursor_move', {
        x: Math.round(window.screen.width * 0.45),
        y: Math.round(window.screen.height * 0.45),
        label: 'Ready',
        mood: isLiveActive() ? 'sky' : 'amber',
        click: true,
        physical: false,
      });
      if (!res.ok) showPill(`Ghost Cursor ผิดพลาด: ${res.error}`, 'error', 3200);
    };

    document.getElementById('btnQuitApp').onclick = () => {
      callInvoke('quit_app');
    };
  }

  async function more() {
    const seq = ++renderSeq;
    cardTitle.textContent = 'More · Quick Actions';
    const stRes = await callInvoke('get_stealth_mode');
    if (seq !== renderSeq) return;
    let stealthOn = stRes.ok && Boolean(stRes.data);
    cardBody.innerHTML = `
      <div class="card-section">
        <div class="muted-note">เมนูลัดด้านบนจะขยายอัตโนมัติเมื่อมีพื้นที่รอบ Orb</div>
        <button type="button" class="btn-mini ${stealthOn ? 'on' : ''}" id="btnMoreStealth">Stealth: ${stealthOn ? 'ON' : 'OFF'}</button>
      </div>
      <button type="button" class="btn-danger" id="btnMoreQuit">ออกจากโปรแกรม (Quit HarkOS)</button>`;
    const btnMoreStealth = document.getElementById('btnMoreStealth');
    btnMoreStealth.onclick = async () => {
      if (btnMoreStealth.disabled) return;
      btnMoreStealth.disabled = true;
      try {
        const r = await callInvoke('set_stealth_mode', { enabled: !stealthOn });
        if (r.ok) {
          stealthOn = Boolean(r.data);
          btnMoreStealth.textContent = `Stealth: ${stealthOn ? 'ON' : 'OFF'}`;
          btnMoreStealth.classList.toggle('on', stealthOn);
          showPill(stealthOn ? 'Stealth เปิดแล้ว (ซ่อนจากการแชร์จอ)' : 'Stealth ปิดแล้ว', 'amber', 2200);
        }
      } finally {
        btnMoreStealth.disabled = false;
      }
    };
    document.getElementById('btnMoreQuit').onclick = () => callInvoke('quit_app');
  }

  function cancel() {
    ++renderSeq;
  }

  return { feed, dictate, read, settings, more, cancel };
};
