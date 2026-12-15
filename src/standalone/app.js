/* hark v3 — Standalone Web App ES Module Entrypoint
   Wires /engine.js globals (createGeminiLiveEngine, harkCreateOrb) into ./js/main.js */

import { bootApp } from './js/main.js'

bootApp({
  createGeminiLiveEngine: window.createGeminiLiveEngine,
  harkCreateOrb: window.harkCreateOrb
})

/* ── HarkOS Native Memory Page Controller ────────────────────────────────────────────────────── */
(() => {
  const listEl = document.getElementById('memList');
  const statsEl = document.getElementById('memStatsBar');
  const digestsEl = document.getElementById('memDigests');
  const capturesEl = document.getElementById('memCaptures');
  const addForm = document.getElementById('memAddForm');
  const typeInput = document.getElementById('memTypeInput');
  const contentInput = document.getElementById('memContentInput');
  const searchInput = document.getElementById('memSearchInput');
  const filtersEl = document.getElementById('memFilters');
  if (!listEl || !addForm) return;

  let activeType = '';
  let supersedeId = '';
  let searchTimer = null;

  function uiHeaders() {
    const h = { 'Content-Type': 'application/json' };
    const tok = window.__HARK_UI_TOKEN__ || document.querySelector('meta[name="hark-ui-token"]')?.content || '';
    if (tok) h['X-Hark-UI-Token'] = tok;
    return h;
  }

  function esc(s) {
    return String(s || '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }

  async function loadMemoryView() {
    const q = encodeURIComponent((searchInput?.value || '').trim());
    const t = encodeURIComponent(activeType);
    try {
      const r = await fetch(`/api/plugins/hark/memory?q=${q}&mem_type=${t}&limit=60`);
      const data = await r.json();
      const st = data.native_stats || {};
      const bt = st.by_type || {};
      if (statsEl) {
        statsEl.textContent = `100% Local SQLite · ${st.active || 0} active (${bt.fact || 0} fact · ${bt.preference || 0} pref · ${bt.decision || 0} decision · ${bt.lesson || 0} lesson)`;
      }
      const items = data.items || [];
      listEl.innerHTML = items.length
        ? items.map(it => `
          <div class="mem-card" data-id="${esc(it.id)}">
            <div class="mem-card__main">
              <div class="mem-card__top">
                <span class="mem-badge" data-type="${esc(it.type)}">${esc(it.type)}</span>
                <span class="mono" style="font-size:11px;color:var(--text-muted)">${esc((it.updated_at || '').slice(0, 16).replace('T', ' '))}</span>
              </div>
              <div class="mem-card__text">${esc(it.content)}</div>
            </div>
            <div class="mem-card__actions">
              <button type="button" class="btn btn--ghost btn--sm" data-act="supersede" data-id="${esc(it.id)}" data-type="${esc(it.type)}" data-text="${esc(it.content)}">Update</button>
              <button type="button" class="btn btn--ghost btn--sm" data-act="delete" data-id="${esc(it.id)}">Delete</button>
            </div>
          </div>`).join('')
        : '<div class="mem-card"><div class="mem-card__text" style="color:var(--text-muted)">ยังไม่มีความจำในหมวดนี้ — พิมพ์ด้านบนเพื่อสอน HarkOS ได้เลย</div></div>';

      if (digestsEl) {
        const dg = data.digests || [];
        digestsEl.innerHTML = dg.length
          ? dg.map(d => `<div style="padding:6px 0;border-bottom:1px solid var(--border)">${esc(d.summary || d.id)}</div>`).join('')
          : '<div style="color:var(--text-muted)">No call digests yet</div>';
      }
      if (capturesEl) {
        const caps = data.captures || [];
        capturesEl.innerHTML = caps.length
          ? caps.map(c => `<div style="padding:4px 0;border-bottom:1px solid var(--border)">${esc(c)}</div>`).join('')
          : '<div style="color:var(--text-muted)">No quick captures yet</div>';
      }
    } catch (_) {}
  }

  addForm.addEventListener('submit', async e => {
    e.preventDefault();
    const content = (contentInput?.value || '').trim();
    if (!content) return;
    const body = { content, type: typeInput?.value || 'fact' };
    if (supersedeId) body.supersede_id = supersedeId;
    const r = await fetch('/api/plugins/hark/memory', { method: 'POST', headers: uiHeaders(), body: JSON.stringify(body) });
    if (r.ok) {
      contentInput.value = '';
      supersedeId = '';
      loadMemoryView();
    }
  });

  listEl.addEventListener('click', async e => {
    const btn = e.target.closest('button[data-act]');
    if (!btn) return;
    const act = btn.dataset.act;
    const id = btn.dataset.id;
    if (act === 'delete' && id) {
      await fetch(`/api/plugins/hark/memory/${encodeURIComponent(id)}`, { method: 'DELETE', headers: uiHeaders() });
      loadMemoryView();
    } else if (act === 'supersede' && id) {
      supersedeId = id;
      if (typeInput && btn.dataset.type) typeInput.value = btn.dataset.type;
      if (contentInput) {
        contentInput.value = btn.dataset.text || '';
        contentInput.focus();
      }
    }
  });

  filtersEl?.addEventListener('click', e => {
    const btn = e.target.closest('.mem-filter');
    if (!btn) return;
    activeType = btn.dataset.type || '';
    filtersEl.querySelectorAll('.mem-filter').forEach(b => b.classList.toggle('mem-filter--active', b === btn));
    loadMemoryView();
  });

  searchInput?.addEventListener('input', () => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(loadMemoryView, 180);
  });

  document.querySelectorAll('.nav-item[data-view="memory"]').forEach(btn => {
    btn.addEventListener('click', () => setTimeout(loadMemoryView, 40));
  });
})();
