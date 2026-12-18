// Pluggable Mode Registry for HarkOS Orb Commander — add new modes as single entries here.
window.createOrbModes = function createOrbModes({ callInvoke, callCore, showPill, esc, cardTitle, cardBody, isLiveActive }) {
  async function feed() {
    cardTitle.textContent = 'Feed · Receipts';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดประวัติคำสั่ง...</div>';
    const res = await callCore('receipt.recent', { limit: 8 });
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
    cardTitle.textContent = 'Dictate · Dictionary';
    cardBody.innerHTML = '<div class="muted-note">กำลังโหลดข้อมูล Dictate...</div>';
    const [histRes, dictRes] = await Promise.all([
      callCore('tool.call', { name: 'dictate', args: { action: 'history', limit: 4 } }),
      callCore('tool.call', { name: 'dictate', args: { action: 'dictionary_list' } }),
    ]);
    const items = histRes.ok ? (histRes.data?.items || []) : [];
    const pmap = dictRes.ok ? (dictRes.data?.phonetic_map || {}) : {};
    const entries = Object.entries(pmap);

    const dictHtml = entries.length
      ? entries.slice(0, 6).map(([spoken, canonical]) => `
          <div class="row">
            <div class="row-main"><div class="row-title">${esc(spoken)} → ${esc(canonical)}</div></div>
            <button type="button" class="btn-mini" data-del-term="${esc(spoken)}">ลบ</button>
          </div>`).join('')
      : '<div class="muted-note">ยังไม่มีคำศัพท์เฉพาะที่สอนไว้</div>';

    const histHtml = items.length
      ? items.slice(0, 3).map((it) => {
          const txt = it.final_text || it.raw_text || String(it);
          return `<div class="row"><div class="row-main"><div class="row-title">${esc(txt)}</div></div></div>`;
        }).join('')
      : '<div class="muted-note">ยังไม่มีประวัติการพิมพ์ด้วยเสียง</div>';

    cardBody.innerHTML = `
      <div class="sec-label">สอนคำศัพท์ใหม่ (Spoken → Canonical)</div>
      <div class="input-row">
        <input class="field" id="dictSpoken" placeholder="คำที่พูด เช่น ฮาร์ค" />
        <input class="field" id="dictCanon" placeholder="คำที่ถูก เช่น HarkOS" />
      </div>
      <button type="button" class="btn-primary" id="btnAddTerm">เพิ่มคำศัพท์</button>
      <div class="sec-label">คำศัพท์ที่สอนไว้ (${entries.length})</div>
      ${dictHtml}
      <div class="sec-label">ประวัติล่าสุด (${items.length})</div>
      ${histHtml}`;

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
    cardTitle.textContent = 'Read Aloud · Local TTS';
    const stRes = await callCore('tool.call', { name: 'read_aloud', args: { action: 'status' } });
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

    async function runRead(args, okLabel) {
      const r = await callCore('tool.call', { name: 'read_aloud', args });
      if (r.ok && !r.data?.error) {
        showPill(okLabel || r.data?.title || 'Read Aloud OK', 'amber', 2600);
        read();
      } else {
        showPill(r.data?.error || r.error || 'อ่านไม่สำเร็จ', 'error', 3600);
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
    cardTitle.textContent = 'Settings · System';
    cardBody.innerHTML = '<div class="muted-note">กำลังอ่านสถานะระบบจริง...</div>';
    const [stRes, audRes, keyRes, stealthRes, liveRes] = await Promise.all([
      callCore('tool.call', { name: 'self_inspect', args: { action: 'status' } }),
      callCore('audio.devices'),
      callInvoke('get_key_pool_status'),
      callInvoke('get_stealth_mode'),
      callInvoke('live_status'),
    ]);
    const st = stRes.ok ? stRes.data : {};
    const aud = audRes.ok ? audRes.data : {};
    const keys = keyRes.ok ? keyRes.data : {};
    const stealth = stealthRes.ok ? Boolean(stealthRes.data) : false;
    const live = liveRes.ok ? liveRes.data : {};
    const mic = aud?.inputs?.[0]?.name || 'ไม่พบไมโครโฟน';
    const spk = aud?.outputs?.[0]?.name || 'ไม่พบลำโพง';
    const keyLabel = keys.ready ? `พร้อมใช้ (${keys.pool_count || 1} keys)` : 'ยังไม่พบ API Key';

    cardBody.innerHTML = `
      <div class="kv"><span>Core</span><strong>${esc(st?.core || 'hark-core')} · ${esc(st?.tools || 13)} tools</strong></div>
      <div class="kv"><span>Gemini Keys</span><strong>${esc(keyLabel)}</strong></div>
      <div class="kv"><span>Live Session</span><strong>${live?.active ? `Active (${esc(live.model || 'live')})` : 'Idle'}</strong></div>
      <div class="kv"><span>Shortcut</span><strong>Alt + \`</strong></div>
      <div class="kv"><span>Mic</span><strong>${esc(mic)}</strong></div>
      <div class="kv"><span>Speaker</span><strong>${esc(spk)}</strong></div>
      <div class="btn-row">
        <button type="button" class="btn-mini" id="btnToggleStealth">Stealth: ${stealth ? 'ON' : 'OFF'}</button>
        <button type="button" class="btn-mini" id="btnTestGhost">Ghost Cursor</button>
      </div>`;

    document.getElementById('btnToggleStealth').onclick = async () => {
      const next = await callInvoke('set_stealth_mode', { enabled: !stealth });
      if (next.ok) settings();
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
  }

  return { feed, dictate, read, settings };
};
