/* hark v3 — Standalone Web App ES Module Entrypoint
   Wires /engine.js globals (createGeminiLiveEngine, harkCreateOrb) into ./js/main.js */

import { api } from './js/api.js'
import { t } from './js/i18n.js'
import { bootApp } from './js/main.js'
import { esc, toast } from './js/state.js'

/* ── HarkOS Native Memory Page Controller ────────────────────────────────────────────────────── */
function createMemoryController() {
  const listEl = document.getElementById('memList')
  const statsEl = document.getElementById('memStatsBar')
  const digestsEl = document.getElementById('memDigests')
  const capturesEl = document.getElementById('memCaptures')
  const addForm = document.getElementById('memAddForm')
  const typeInput = document.getElementById('memTypeInput')
  const contentInput = document.getElementById('memContentInput')
  const saveBtn = document.getElementById('memSaveBtn')
  const cancelUpdateBtn = document.getElementById('memCancelUpdateBtn')
  const searchInput = document.getElementById('memSearchInput')
  const filtersEl = document.getElementById('memFilters')
  const refreshBtn = document.getElementById('memRefreshBtn')
  if (!listEl || !addForm) return { refresh: () => Promise.resolve() }

  let activeType = ''
  let supersedeId = ''
  let searchTimer = 0
  let loading = false

  function syncUpdateMode() {
    const editing = Boolean(supersedeId)
    if (saveBtn) saveBtn.textContent = editing ? t('memory_update') : t('memory_remember')
    if (cancelUpdateBtn) cancelUpdateBtn.classList.toggle('hidden', !editing)
  }

  function clearUpdateMode() {
    supersedeId = ''
    syncUpdateMode()
  }

  async function loadMemoryView(showToastOnDone = false) {
    if (loading) return
    loading = true
    const q = (searchInput?.value || '').trim()
    try {
      const data = await api.memoryList(q, activeType, 60)
      const st = data.native_stats || {}
      const bt = st.by_type || {}
      if (statsEl) {
        statsEl.textContent = `100% Local SQLite · ${st.active || 0} active (${bt.fact || 0} fact · ${bt.preference || 0} pref · ${bt.decision || 0} decision · ${bt.lesson || 0} lesson)`
      }
      const items = Array.isArray(data.items) ? data.items : []
      listEl.innerHTML = items.length
        ? items.map(it => `
          <div class="mem-card" data-id="${esc(it.id)}">
            <div class="mem-card__main">
              <div class="mem-card__top">
                <span class="mem-badge" data-type="${esc(it.type)}">${esc(it.type)}</span>
                <span class="mono muted-ts">${esc((it.updated_at || '').slice(0, 16).replace('T', ' '))}</span>
              </div>
              <div class="mem-card__text">${esc(it.content)}</div>
            </div>
            <div class="mem-card__actions">
              <button type="button" class="btn btn--ghost btn--sm" data-act="supersede" data-id="${esc(it.id)}" data-type="${esc(it.type)}" data-text="${esc(it.content)}">Update</button>
              <button type="button" class="btn btn--ghost btn--sm" data-act="delete" data-id="${esc(it.id)}">Delete</button>
            </div>
          </div>`).join('')
        : `<div class="empty-state empty-state--compact">${esc(t('memory_empty'))}</div>`

      if (digestsEl) {
        const dg = Array.isArray(data.digests) ? data.digests : []
        digestsEl.innerHTML = dg.length
          ? dg.map(d => `<div class="mem-panel__row">${esc(d.summary || d.id)}</div>`).join('')
          : '<div class="mem-panel__empty">No call digests yet</div>'
      }
      if (capturesEl) {
        const caps = Array.isArray(data.captures) ? data.captures : []
        capturesEl.innerHTML = caps.length
          ? caps.map(c => `<div class="mem-panel__row">${esc(c)}</div>`).join('')
          : '<div class="mem-panel__empty">No quick captures yet</div>'
      }
      if (showToastOnDone) toast('Memory refreshed')
    } catch (err) {
      const msg = (err && err.message) || 'Could not load local memory'
      if (statsEl) statsEl.textContent = `Memory unavailable · ${msg}`
      listEl.innerHTML = `<div class="empty-state empty-state--compact">${esc(msg)} — press Refresh to retry.</div>`
      toast(msg)
    } finally {
      loading = false
    }
  }

  addForm.addEventListener('submit', async e => {
    e.preventDefault()
    const content = (contentInput?.value || '').trim()
    if (!content) return toast('Enter something to remember first')
    const body = { content, type: typeInput?.value || 'fact' }
    const wasUpdate = Boolean(supersedeId)
    if (supersedeId) body.supersede_id = supersedeId
    if (saveBtn) saveBtn.disabled = true
    try {
      await api.memorySave(body)
      if (contentInput) contentInput.value = ''
      clearUpdateMode()
      toast(wasUpdate ? 'Memory updated' : 'Memory saved')
      await loadMemoryView()
    } catch (err) {
      toast((err && err.message) || 'Could not save memory')
    } finally {
      if (saveBtn) saveBtn.disabled = false
    }
  })

  cancelUpdateBtn?.addEventListener('click', () => {
    clearUpdateMode()
    if (contentInput) contentInput.value = ''
  })

  refreshBtn?.addEventListener('click', () => {
    loadMemoryView(true)
  })

  listEl.addEventListener('click', async e => {
    const btn = e.target.closest('button[data-act]')
    if (!btn) return
    const act = btn.dataset.act
    const id = btn.dataset.id
    if (act === 'delete' && id) {
      btn.disabled = true
      try {
        await api.memoryDelete(id)
        if (supersedeId === id) clearUpdateMode()
        toast('Memory deleted')
        await loadMemoryView()
      } catch (err) {
        btn.disabled = false
        toast((err && err.message) || 'Could not delete memory')
      }
    } else if (act === 'supersede' && id) {
      supersedeId = id
      if (typeInput && btn.dataset.type) typeInput.value = btn.dataset.type
      if (contentInput) {
        contentInput.value = btn.dataset.text || ''
        contentInput.focus()
      }
      syncUpdateMode()
    }
  })

  filtersEl?.addEventListener('click', e => {
    const btn = e.target.closest('.mem-filter')
    if (!btn) return
    activeType = btn.dataset.type || ''
    filtersEl.querySelectorAll('.mem-filter').forEach(b => b.classList.toggle('mem-filter--active', b === btn))
    loadMemoryView()
  })

  searchInput?.addEventListener('input', () => {
    clearTimeout(searchTimer)
    searchTimer = window.setTimeout(() => loadMemoryView(), 180)
  })

  syncUpdateMode()
  return { refresh: () => loadMemoryView(false), syncLabels: syncUpdateMode }
}

const memoryView = createMemoryController()

bootApp({
  createGeminiLiveEngine: window.createGeminiLiveEngine,
  harkCreateOrb: window.harkCreateOrb,
  onMemoryView: () => memoryView.refresh(),
  onLangChange: () => memoryView.syncLabels()
})
