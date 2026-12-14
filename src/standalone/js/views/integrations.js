/* hark v3 — View 4: Integrations (4-stat Health Banner, Trinity Cards, MCP Manager, Forge & Capabilities) */

import { api } from '../api.js'
import { esc, state, toast } from '../state.js'

const TRINITY_META = [
  {
    key: 'memcore',
    settingKey: 'trinity_memcore',
    title: 'MemCore',
    desc: 'Long-term memory that understands Thai/English terms and remembers past lessons before running tools.',
    tag: 'memcore'
  },
  {
    key: 'skill_proof',
    settingKey: 'trinity_skill_proof',
    title: 'Skill Proof',
    desc: 'Selects matching guides automatically when running background tasks.',
    tag: 'skill-proof'
  },
  {
    key: 'trimtok',
    settingKey: 'trinity_trimtok',
    title: 'Trimtok',
    desc: 'Trims huge command output while keeping every error line intact.',
    tag: 'trimtok'
  }
]

const CORE_CAPABILITIES = [
  {
    id: 'desktop',
    title: 'PC & Window Control',
    settingKey: 'desktop_tools',
    desc: 'Open installed apps, snap windows across monitors, control browser tabs, and adjust OS sound/brightness.',
    tags: ['windows', 'tabs', 'os audio']
  },
  {
    id: 'vision',
    title: 'Screen & Clipboard Vision',
    settingKey: 'screen_look',
    desc: 'See the active app window, area around your mouse, whole screen, or copied clipboard images.',
    tags: ['screen', 'clipboard', 'cursor-crop']
  },
  {
    id: 'files',
    title: 'Files & Terminal Commands',
    settingKey: 'file_tools',
    desc: 'Read and search folders (Word/PDF/Downloads supported) and run safe commands with approval.',
    tags: ['files', 'downloads', 'undo']
  },
  {
    id: 'web',
    title: 'Quick Web Lookup',
    settingKey: 'google_search',
    desc: 'Look up fresh facts online and summarize them cleanly without blocking your voice call.',
    tags: ['ask_web']
  },
  {
    id: 'reader',
    title: 'Read Aloud & Local Voice',
    settingKey: 'desktop_tools',
    desc: 'Read documents, web pages, or clipboard text aloud with bookmarks.',
    tags: ['read_aloud', 'edge-tts']
  },
  {
    id: 'mcp',
    title: 'MCP Tool Connectors',
    settingKey: 'mcp_tools',
    desc: 'Connect extra local or cloud MCP servers from your HarkOS data folder.',
    tags: ['local_mcp']
  },
  {
    id: 'memory',
    title: 'Memory & Past Calls',
    settingKey: 'call_journal',
    desc: 'Remember facts, preferences, and short summaries between voice calls.',
    tags: ['recall_memory', 'remember']
  },
  {
    id: 'timers',
    title: 'Timers & Process Watchers',
    settingKey: 'desktop_tools',
    desc: 'Set countdown reminders or get alerted when a download or app finishes.',
    tags: ['set_timer', 'watch']
  }
]

export function createIntegrationsView(ctx) {
  const $ = id => document.getElementById(id)
  const el = {
    refreshBtn: $('refreshToolsBtn'),
    liveKeyCard: $('liveKeyCard'),
    poolKeysCard: $('poolKeysCard'),
    brainProviderCard: $('brainProviderCard'),
    statBrain: $('poolMode'),
    statPool: $('poolKeys'),
    statTrinity: $('poolModel'),
    statMcp: $('poolMemory'),
    trinityGrid: $('trinityGrid'),
    mcpName: $('mcpAddName'),
    mcpCmd: $('mcpAddCmd'),
    mcpArgs: $('mcpAddArgs'),
    mcpEnv: $('mcpAddEnv'),
    mcpAddBtn: $('mcpAddBtn'),
    mcpList: $('mcpList'),
    modelRegistryList: $('modelRegistryList'),
    toolsGrid: $('toolsGrid'),
    forgeFilterBar: $('forgeFilterBar'),
    forgeWatchName: $('forgeWatchName'),
    forgeWatchBtn: $('forgeWatchBtn'),
    forgeGrid: $('forgeGrid')
  }

  let expandedMcp = new Set()
  let forgeFilter = ''
  let forgeData = { items: [], watcher: { watching: false, step_count: 0 } }
  let vaultData = null
  let keyTestMsg = ''
  let brainTestMsg = ''

  async function refresh() {
    try {
      const [tr, mcp, reg, fg, kv] = await Promise.all([
        api.trinity().catch(() => null),
        api.mcpList().catch(() => null),
        api.modelsRegistry().catch(() => null),
        api.forgeList().catch(() => null),
        api.keys().catch(() => null)
      ])
      if (tr) state.trinity = tr.plugins || tr
      if (mcp) state.mcpServers = Array.isArray(mcp) ? mcp : (mcp.servers || mcp.items || [])
      if (reg) state.modelRegistry = reg
      if (fg && Array.isArray(fg.items)) forgeData = fg
      if (kv) vaultData = kv
    } catch {}
    render()
  }

  function renderHealthBanner() {
    const st = state.status || {}
    const s = st.settings || {}
    const brain = st.brain || {}
    const brainLabel = brain.active_label || brain.model || s.brain_model || (s.brain_mode || 'auto')
    el.statBrain.textContent = brainLabel
    el.statBrain.title = brainLabel

    const pool = st.pool || {}
    const total = Number(pool.keys || 0)
    const avail = Number(pool.available != null ? pool.available : total)
    el.statPool.textContent = total > 0 ? `${avail}/${total} ready` : (st.configured ? '1 key' : 'No key')
    el.statPool.title = el.statPool.textContent

    const tr = state.trinity || (st.trinity && (st.trinity.plugins || st.trinity)) || {}
    const trKeys = ['memcore', 'skill_proof', 'trimtok']
    const trActive = trKeys.filter(k => tr[k] && tr[k].enabled).length
    const trAvail = trKeys.filter(k => tr[k] && tr[k].available).length
    el.statTrinity.textContent = `${trActive}/${trAvail || 3} active`

    const servers = state.mcpServers || []
    el.statMcp.textContent = `${servers.length} server${servers.length === 1 ? '' : 's'}`
  }

  function renderTrinity() {
    const st = state.status || {}
    const s = st.settings || {}
    const tr = state.trinity || (st.trinity && (st.trinity.plugins || st.trinity)) || {}

    el.trinityGrid.innerHTML = TRINITY_META.map(meta => {
      const info = tr[meta.key] || {}
      const avail = Boolean(info.available)
      const on = s[meta.settingKey] !== false
      const saved = info.saved_tokens || info.tokens_saved || 0
      const statBadge = meta.key === 'trimtok' && saved
        ? `<span class="tag mono">${Number(saved).toLocaleString()} tok saved</span>`
        : `<span class="tag mono">${avail ? 'detected' : 'not installed'}</span>`
      return (
        `<article class="card">` +
        `  <div class="card__top">` +
        `    <span class="card__title"><span class="status-dot ${avail && on ? 'status-dot--live' : ''}"></span>${esc(meta.title)}</span>` +
        `    <input type="checkbox" class="switch" data-trinity-key="${esc(meta.settingKey)}" aria-label="Toggle ${esc(meta.title)}"${on ? ' checked' : ''} />` +
        `  </div>` +
        `  <p class="card__desc">${esc(meta.desc)}</p>` +
        `  <div class="card__tags"><span class="tag mono">${esc(meta.tag)}</span>${statBadge}</div>` +
        `</article>`
      )
    }).join('')
  }

  function renderMcp() {
    const servers = state.mcpServers || []
    if (!servers.length) {
      el.mcpList.innerHTML = '<div class="empty-state empty-state--compact">No MCP servers configured yet. Add a stdio command or a remote https://…/mcp url above (saved to mcp.json in your HARK user data folder).</div>'
      return
    }
    el.mcpList.innerHTML = servers.map(srv => {
      const name = srv.name || srv.id || 'unnamed'
      const remote = Boolean(String(srv.url || '').trim())
      const detail = remote
        ? `HTTP ${srv.url}${srv.auth ? ` · ${srv.auth}` : ''}`
        : [srv.command || '', ...(Array.isArray(srv.args) ? srv.args : [])].filter(Boolean).join(' ') || 'stdio server'
      const tools = Array.isArray(srv.tools) ? srv.tools : []
      const open = expandedMcp.has(name)
      const enabled = srv.enabled !== false
      return (
        `<div class="mcp-item">` +
        `  <div class="mcp-item__row">` +
        `    <div class="timeline-row__body">` +
        `      <span class="timeline-row__title"><span class="status-dot ${enabled ? 'status-dot--live' : ''}"></span> ${esc(name)}</span>` +
        `      <span class="timeline-row__detail mono">${esc(detail)}</span>` +
        `    </div>` +
        `    <div class="mcp-item__actions">` +
        (remote && String(srv.auth || '').toLowerCase() === 'oauth'
          ? `      <button type="button" class="btn btn--sm btn--ghost" data-mcp-auth="${esc(name)}">Authorize</button>` +
            `      <button type="button" class="btn btn--sm btn--ghost" data-mcp-revoke="${esc(name)}">Revoke</button>`
          : '') +
        `      <button type="button" class="btn btn--sm btn--ghost" data-mcp-toggle="${esc(name)}" data-mcp-on="${enabled ? '0' : '1'}">${enabled ? 'Turn off' : 'Turn on'}</button>` +
        `      <button type="button" class="btn btn--sm btn--ghost" data-mcp-inspect="${esc(name)}">${open ? 'Hide tools' : `Inspect (${tools.length})`}</button>` +
        `      <button type="button" class="btn btn--sm btn--ghost" data-mcp-del="${esc(name)}">Remove</button>` +
        `    </div>` +
        `  </div>` +
        (open
          ? `<div class="mcp-item__tools">${tools.length ? tools.map(t => `<span class="tag mono">${esc(typeof t === 'string' ? t : (t.name || ''))}</span>`).join('') : '<span class="setting-row__hint">No tool list reported yet (server starts on demand).</span>'}</div>`
          : '') +
        `</div>`
      )
    }).join('')
  }

  function renderCapabilities() {
    const s = (state.status && state.status.settings) || {}
    el.toolsGrid.innerHTML = CORE_CAPABILITIES.map(card => {
      const on = card.settingKey === 'screen_look' ? s[card.settingKey] === true : s[card.settingKey] !== false
      return (
        `<article class="card">` +
        `  <div class="card__top">` +
        `    <span class="card__title">${esc(card.title)}</span>` +
        `    <input type="checkbox" class="switch" data-tool-key="${esc(card.settingKey)}" aria-label="Toggle ${esc(card.title)}"${on ? ' checked' : ''} />` +
        `  </div>` +
        `  <p class="card__desc">${esc(card.desc)}</p>` +
        `  <div class="card__tags">${card.tags.map(t => `<span class="tag mono">${esc(t)}</span>`).join('')}</div>` +
        `</article>`
      )
    }).join('')
  }

  function renderModelRegistry() {
    if (!el.modelRegistryList) return
    const reg = state.modelRegistry
    if (!reg || !Array.isArray(reg.models)) {
      el.modelRegistryList.innerHTML = '<div class="empty-state empty-state--compact">Loading model registry…</div>'
      return
    }
    const pool = Number(reg.pool_size || 1)
    el.modelRegistryList.innerHTML = reg.models.map(m => {
      const u = m.usage_today || {}
      const rpdLabel = m.unlimited_rpd ? 'Unlimited RPD' : `${Number(m.effective_rpd || 0).toLocaleString()} RPD (${pool} keys)`
      const tpmLabel = m.effective_tpm ? `${Math.round(m.effective_tpm / 1000).toLocaleString()}K TPM` : ''
      const subs = (m.subsystems || []).map(s => `<span class="tag mono">${esc(s)}</span>`).join('')
      const callsLabel = `${u.calls || 0} calls${u.rate_limited ? ` · ${u.rate_limited} 429` : ''}`
      return (
        `<div class="timeline-row">` +
        `  <span class="badge mono ${m.api === 'live' ? 'badge--ok' : ''}">${esc(m.api)}</span>` +
        `  <div class="timeline-row__body">` +
        `    <span class="timeline-row__title">${esc(m.display_name)} <span class="mono muted-ts">${esc(m.id)}</span></span>` +
        `    <span class="timeline-row__detail">${esc(rpdLabel)}${tpmLabel ? ` · ${esc(tpmLabel)}` : ''} · Today: ${esc(callsLabel)}</span>` +
        (subs ? `<div class="tool-card__tags" style="margin-top:4px">${subs}</div>` : '') +
        `  </div>` +
        `</div>`
      )
    }).join('')
  }

  function renderForge() {
    if (!el.forgeGrid) return
    const watcher = forgeData.watcher || {}
    if (el.forgeWatchBtn) {
      el.forgeWatchBtn.textContent = watcher.watching
        ? `Stop Watch (${watcher.step_count || 0})`
        : 'Watch & Learn'
      el.forgeWatchBtn.classList.toggle('btn--live', Boolean(watcher.watching))
      el.forgeWatchBtn.classList.toggle('btn--primary', !watcher.watching)
    }
    const items = (forgeData.items || []).filter(it => !forgeFilter || it.kind === forgeFilter)
    if (!items.length) {
      el.forgeGrid.innerHTML = '<div class="empty-state empty-state--compact">No Forge items in this category yet.</div>'
      return
    }
    el.forgeGrid.innerHTML = items.map(it => {
      const h = it.health || {}
      const pct = Math.round(Number(h.success_rate != null ? h.success_rate : 1) * 100)
      const runs = Number(h.runs || 0)
      const ver = Number(it.version || 1)
      const trigs = (it.triggers || []).slice(0, 3).map(x => `<span class="tag">${esc(x)}</span>`).join('')
      const rbBtn = ver > 1 ? `<button type="button" class="btn btn--sm btn--ghost" data-forge-rb="${esc(it.id)}">Rollback</button>` : ''
      const delBtn = !it.builtin ? `<button type="button" class="btn btn--sm btn--ghost" data-forge-del="${esc(it.id)}">Prune</button>` : ''
      return (
        `<article class="card">` +
        `  <div class="card__top">` +
        `    <span class="card__title">${esc(it.name || it.id)}</span>` +
        `    <span class="badge mono">${esc(it.kind)} · v${ver}</span>` +
        `  </div>` +
        `  <p class="card__desc">${esc(it.description || '')}</p>` +
        `  <div class="card__tags"><span class="tag mono">${pct}% · ${runs} runs</span>${trigs}</div>` +
        `  <div class="inline-badges" style="margin-top:8px">` +
        `    <button type="button" class="btn btn--sm btn--primary" data-forge-run="${esc(it.id)}">${it.kind === 'widget' ? 'Preview' : 'Run'}</button>` +
        `    ${rbBtn}${delBtn}` +
        `  </div>` +
        `</article>`
      )
    }).join('')
  }

  function renderKeyVault() {
    const s = (state.status && state.status.settings) || {}
    const v = vaultData || {}
    const live = v.live_key || {}
    const credOk = Boolean(live.configured || (state.status && state.status.configured))
    const masked = live.masked || (credOk ? 'Stored securely' : 'Not set yet')
    const sourceLbl = live.source || (state.status && state.status.key_source) || 'None'
    if (el.liveKeyCard) {
      el.liveKeyCard.innerHTML =
        `<div class="card__top">` +
        `  <span class="card__title">Gemini Voice Key</span>` +
        `  <span class="badge mono ${credOk ? 'badge--ok' : 'badge--warn'}">${credOk ? 'Connected' : 'Missing'}</span>` +
        `</div>` +
        `<div class="key-row">` +
        `  <div><div class="key-mask">${esc(masked)}</div><span class="setting-row__hint">Source: ${esc(sourceLbl)}</span></div>` +
        `  <div class="key-actions">` +
        `    <button type="button" class="btn btn--sm" id="kvTestLiveBtn">Test</button>` +
        (credOk ? `<button type="button" class="btn btn--sm btn--ghost" id="kvDelLiveBtn">Remove</button>` : '') +
        `  </div>` +
        `</div>` +
        (keyTestMsg ? `<span class="setting-row__hint mono">${esc(keyTestMsg)}</span>` : '') +
        `<div class="inline-form">` +
        `  <input type="password" class="field-input mono" id="kvLiveInput" placeholder="Paste new Gemini key to set or replace…" autocomplete="new-password" />` +
        `  <button type="button" class="btn btn--primary btn--sm" id="kvSaveLiveBtn">Save / Swap</button>` +
        `</div>`
    }

    if (el.brainProviderCard) {
      const bMode = s.brain_mode || 'auto'
      el.brainProviderCard.innerHTML =
        `<div class="card__top">` +
        `  <span class="card__title">Thinking Brain / 9router</span>` +
        `  <span class="badge mono">${esc(bMode)}</span>` +
        `</div>` +
        `<select class="field-select" id="kvBrainMode">` +
        `  <option value="auto"${bMode === 'auto' ? ' selected' : ''}>Auto (Use Gemini Pool)</option>` +
        `  <option value="openai_compat"${bMode === 'openai_compat' ? ' selected' : ''}>9router / OpenAI-Compatible API</option>` +
        `  <option value="gemini"${bMode === 'gemini' ? ' selected' : ''}>Gemini Pool Only</option>` +
        `</select>` +
        `<input type="text" class="field-input mono" id="kvBrainUrl" value="${esc(s.brain_base_url || '')}" placeholder="Base URL (e.g. http://127.0.0.1:20128/v1)" />` +
        `<div class="inline-form">` +
        `  <input type="text" class="field-input mono" id="kvBrainModel" value="${esc(s.brain_model || '')}" placeholder="Model ID (optional)" />` +
        `  <input type="password" class="field-input mono" id="kvBrainKey" value="${esc(s.brain_api_key || '')}" placeholder="Provider key (optional)" autocomplete="new-password" />` +
        `</div>` +
        `<div class="key-actions">` +
        `  <button type="button" class="btn btn--primary btn--sm" id="kvBrainSaveBtn">Save Brain</button>` +
        `  <button type="button" class="btn btn--sm" id="kvBrainTestBtn">Test Connection</button>` +
        (brainTestMsg ? `  <span class="setting-row__hint mono">${esc(brainTestMsg)}</span>` : '') +
        `</div>`
    }

    if (el.poolKeysCard) {
      const entries = Array.isArray(v.pool) ? v.pool : []
      const rowsHtml = entries.length
        ? entries.map(row => {
            const cooling = Array.isArray(row.cooling) && row.cooling.length
            const badge = cooling
              ? `<span class="badge badge--warn mono">Cooling (${esc(row.cooling.length)})</span>`
              : `<span class="badge ${row.primary ? 'badge--ok' : ''} mono">${row.primary ? 'Primary' : 'Ready'}</span>`
            return (
              `<div class="key-row${row.primary ? ' key-row--primary' : ''}">` +
              `  <div><div class="key-mask">${esc(row.masked)} <span class="muted-ts">${esc(row.label || '')}</span></div><span class="setting-row__hint">Source: ${esc(row.source || 'pool')} · ID ${esc(row.id)}</span></div>` +
              `  <div class="key-actions">${badge}` +
              (row.source === 'pool' && !row.primary ? `<button type="button" class="btn btn--sm" data-pool-promote="${esc(row.id)}">Use First</button>` : '') +
              (row.source === 'pool' ? `<button type="button" class="btn btn--sm btn--ghost" data-pool-del="${esc(row.id)}">Remove</button>` : '') +
              `  </div>` +
              `</div>`
            )
          }).join('')
        : '<div class="empty-state empty-state--compact">No pool keys added yet. Add multiple Gemini keys below so HarkOS rotates around rate limits automatically.</div>'
      el.poolKeysCard.innerHTML =
        `<div class="card__top">` +
        `  <span class="card__title">Gemini Rotation Key Pool</span>` +
        `  <span class="badge mono">${entries.length} key${entries.length === 1 ? '' : 's'}</span>` +
        `</div>` +
        rowsHtml +
        `<div class="inline-form">` +
        `  <input type="text" class="field-input" id="kvPoolLabel" placeholder="Label (e.g. Work / Personal)" />` +
        `  <input type="password" class="field-input mono" id="kvPoolKey" placeholder="Paste Gemini API key to add to pool…" autocomplete="new-password" />` +
        `  <button type="button" class="btn btn--primary btn--sm" id="kvPoolAddBtn">+ Add Key</button>` +
        `</div>`
    }
  }

  function render() {
    renderHealthBanner()
    renderKeyVault()
    renderForge()
    renderTrinity()
    renderMcp()
    renderModelRegistry()
    renderCapabilities()
  }

  // Events
  const vaultSec = $('keyVaultSection')
  if (vaultSec) {
    vaultSec.addEventListener('click', async e => {
      if (e.target.id === 'kvSaveLiveBtn') {
        const inp = $('kvLiveInput')
        const val = (inp && inp.value || '').trim()
        if (!val) return toast('Paste a Gemini key first')
        try {
          await api.saveLiveKey(val)
          if (inp) inp.value = ''
          keyTestMsg = 'Saved to OS credential vault.'
          toast('Gemini Voice Key updated')
          await ctx.loadStatus()
          await refresh()
        } catch (err) { toast(err.message || 'Could not save key') }
        return
      }
      if (e.target.id === 'kvDelLiveBtn') {
        try {
          await api.deleteLiveKey()
          keyTestMsg = 'Removed stored live key.'
          toast('Removed stored live key')
          await ctx.loadStatus()
          await refresh()
        } catch (err) { toast(err.message || 'Could not remove key') }
        return
      }
      if (e.target.id === 'kvTestLiveBtn') {
        keyTestMsg = 'Checking Gemini access…'
        renderKeyVault()
        try {
          const r = await api.models()
          const n = Array.isArray(r && r.models) ? r.models.length : 0
          keyTestMsg = r && r.ok === false ? (r.reason || 'Key check failed') : `Connected · ${n} models ready`
        } catch (err) { keyTestMsg = err.message || 'Connection failed' }
        renderKeyVault()
        return
      }
      if (e.target.id === 'kvPoolAddBtn') {
        const keyInp = $('kvPoolKey')
        const lblInp = $('kvPoolLabel')
        const k = (keyInp && keyInp.value || '').trim()
        const lbl = (lblInp && lblInp.value || '').trim()
        if (!k) return toast('Paste an API key to add')
        try {
          await api.addPoolKey(k, lbl)
          if (keyInp) keyInp.value = ''
          if (lblInp) lblInp.value = ''
          toast('Added key to pool')
          await ctx.loadStatus()
          await refresh()
        } catch (err) { toast(err.message || 'Could not add pool key') }
        return
      }
      const promBtn = e.target.closest('[data-pool-promote]')
      if (promBtn) {
        try {
          await api.promotePoolKey(promBtn.dataset.poolPromote)
          toast('Key moved to Primary')
          await refresh()
        } catch (err) { toast(err.message || 'Could not promote key') }
        return
      }
      const delPoolBtn = e.target.closest('[data-pool-del]')
      if (delPoolBtn) {
        try {
          await api.removePoolKey(delPoolBtn.dataset.poolDel)
          toast('Removed key from pool')
          await ctx.loadStatus()
          await refresh()
        } catch (err) { toast(err.message || 'Could not remove pool key') }
        return
      }
      if (e.target.id === 'kvBrainSaveBtn') {
        const patch = {
          brain_mode: ($('kvBrainMode') && $('kvBrainMode').value) || 'auto',
          brain_base_url: ($('kvBrainUrl') && $('kvBrainUrl').value.trim()) || '',
          brain_model: ($('kvBrainModel') && $('kvBrainModel').value.trim()) || '',
          brain_api_key: ($('kvBrainKey') && $('kvBrainKey').value.trim()) || ''
        }
        await ctx.saveSettings(patch, 'Saved Brain settings')
        await refresh()
        return
      }
      if (e.target.id === 'kvBrainTestBtn') {
        brainTestMsg = 'Testing…'
        renderKeyVault()
        try {
          const res = await api.testBrain({
            mode: ($('kvBrainMode') && $('kvBrainMode').value) || 'auto',
            base_url: ($('kvBrainUrl') && $('kvBrainUrl').value.trim()) || '',
            model: ($('kvBrainModel') && $('kvBrainModel').value.trim()) || '',
            api_key: ($('kvBrainKey') && $('kvBrainKey').value.trim()) || ''
          })
          brainTestMsg = res.ok !== false ? `OK · ${res.model || res.provider || 'ready'}` : (res.error || 'Failed')
        } catch (err) { brainTestMsg = err.message || 'Failed' }
        renderKeyVault()
      }
    })
  }
  el.refreshBtn.addEventListener('click', async () => {
    await ctx.loadStatus()
    await refresh()
    toast('Plugins & Pool refreshed')
  })

  el.trinityGrid.addEventListener('change', e => {
    const sw = e.target.closest('input[data-trinity-key]')
    if (!sw) return
    ctx.saveSettings({ [sw.dataset.trinityKey]: sw.checked }, `${sw.dataset.trinityKey} ${sw.checked ? 'enabled' : 'disabled'}`)
      .then(() => refresh())
  })

  el.toolsGrid.addEventListener('change', e => {
    const sw = e.target.closest('input[data-tool-key]')
    if (!sw) return
    ctx.saveSettings({ [sw.dataset.toolKey]: sw.checked }, `${sw.dataset.toolKey} ${sw.checked ? 'enabled' : 'disabled'}`)
  })

  function splitQuotedArgs(raw) {
    const out = []
    const re = /"([^"]*)"|'([^']*)'|(\S+)/g
    let m
    while ((m = re.exec(raw)) !== null) out.push(m[1] ?? m[2] ?? m[3])
    return out
  }

  function parseEnvPairs(raw) {
    const env = {}
    const txt = String(raw || '').trim()
    if (!txt) return env
    if (txt.startsWith('{')) {
      const obj = JSON.parse(txt)
      if (obj && typeof obj === 'object') {
        for (const [k, v] of Object.entries(obj)) {
          if (String(k).trim()) env[String(k).trim()] = String(v ?? '')
        }
      }
      return env
    }
    for (const part of txt.split(/[\n,]+/)) {
      const idx = part.indexOf('=')
      if (idx <= 0) continue
      const k = part.slice(0, idx).trim()
      const v = part.slice(idx + 1).trim()
      if (k) env[k] = v
    }
    return env
  }

  el.mcpAddBtn.addEventListener('click', async () => {
    const name = (el.mcpName.value || '').trim()
    const command = (el.mcpCmd.value || '').trim()
    const argsRaw = (el.mcpArgs.value || '').trim()
    const envRaw = el.mcpEnv ? (el.mcpEnv.value || '').trim() : ''
    // A url instead of a command adds a remote streamable-HTTP server.
    const remoteUrl = /^https?:\/\//i.test(command)
    if (!name || !command) return toast('Server name and a command or url are required')
    const args = !remoteUrl && argsRaw ? splitQuotedArgs(argsRaw) : []
    let env = {}
    try { env = parseEnvPairs(envRaw) } catch { return toast('Invalid env format (use KEY=$ENV_VAR or JSON)') }
    try {
      const payload = remoteUrl ? { name, url: command } : { name, command, args, env }
      await api.mcpAdd(payload)
      el.mcpName.value = ''
      el.mcpCmd.value = ''
      el.mcpArgs.value = ''
      if (el.mcpEnv) el.mcpEnv.value = ''
      toast(`Added MCP server "${name}" (${remoteUrl ? 'remote' : 'stdio'})`)
      await refresh()
    } catch (err) { toast(err.message || 'Add MCP server failed') }
  })

  el.mcpList.addEventListener('click', async e => {
    const authBtn = e.target.closest('[data-mcp-auth]')
    if (authBtn) {
      const name = authBtn.dataset.mcpAuth
      try {
        await api.mcpAuthorize(name)
        toast(`Authorizing "${name}" — finish in the browser tab that just opened`)
        for (let i = 0; i < 40; i += 1) {
          await new Promise(r => setTimeout(r, 1500))
          const st = await api.mcpAuth(name).catch(() => null)
          if (!st) continue
          if (st.state === 'authorized') { toast(`"${name}" authorized`); break }
          if (st.state === 'failed') { toast(st.error || 'Authorization failed'); break }
        }
        await refresh()
      } catch (err) { toast(err.message || 'Could not start authorization') }
      return
    }
    const revokeBtn = e.target.closest('[data-mcp-revoke]')
    if (revokeBtn) {
      const name = revokeBtn.dataset.mcpRevoke
      try {
        await api.mcpRevoke(name)
        toast(`Revoked access for "${name}"`)
        await refresh()
      } catch (err) { toast(err.message || 'Could not revoke') }
      return
    }
    const toggle = e.target.closest('[data-mcp-toggle]')
    if (toggle) {
      const name = toggle.dataset.mcpToggle
      const enabled = toggle.dataset.mcpOn === '1'
      try {
        await api.mcpEnable(name, enabled)
        toast(`${enabled ? 'Turned on' : 'Turned off'} MCP server "${name}"`)
        await refresh()
      } catch (err) { toast(err.message || 'Could not change the server') }
      return
    }
    const insp = e.target.closest('[data-mcp-inspect]')
    if (insp) {
      const name = insp.dataset.mcpInspect
      if (expandedMcp.has(name)) {
        expandedMcp.delete(name)
        renderMcp()
        return
      }
      expandedMcp.add(name)
      renderMcp()
      const srv = (state.mcpServers || []).find(s => (s.name || s.id) === name)
      if (srv && srv.enabled !== false && (!Array.isArray(srv.tools) || !srv.tools.length)) {
        try {
          const info = await api.mcpInspect(name)
          if (info && Array.isArray(info.tools)) {
            srv.tools = info.tools
            renderMcp()
          }
        } catch (err) { toast(err.message || `Inspect "${name}" failed`) }
      }
      return
    }
    const del = e.target.closest('[data-mcp-del]')
    if (del) {
      const name = del.dataset.mcpDel
      try {
        await api.mcpDelete(name)
        expandedMcp.delete(name)
        toast(`Removed MCP server "${name}"`)
        await refresh()
      } catch (err) { toast(err.message || 'Remove failed') }
    }
  })

  if (el.forgeFilterBar) {
    el.forgeFilterBar.addEventListener('click', e => {
      const btn = e.target.closest('[data-forge-filter]')
      if (!btn) return
      forgeFilter = btn.dataset.forgeFilter || ''
      el.forgeFilterBar.querySelectorAll('[data-forge-filter]').forEach(b => {
        b.classList.toggle('mode-pill--active', (b.dataset.forgeFilter || '') === forgeFilter)
      })
      renderForge()
    })
  }

  if (el.forgeWatchBtn) {
    el.forgeWatchBtn.addEventListener('click', async () => {
      const watching = Boolean(forgeData.watcher && forgeData.watcher.watching)
      try {
        if (watching) {
          const out = await api.forgeWatch({ action: 'stop' })
          toast(out.ok ? `Saved routine (${out.captured_steps || 0} steps)` : (out.error || 'Watch stopped'))
        } else {
          const name = (el.forgeWatchName && el.forgeWatchName.value.trim()) || 'custom_routine'
          await api.forgeWatch({ action: 'start', name, trigger: name })
          toast(`Watch & Learn started: ${name}`)
        }
        await refresh()
      } catch (err) { toast(err.message || 'Watch & Learn failed') }
    })
  }

  if (el.forgeGrid) {
    el.forgeGrid.addEventListener('click', async e => {
      const runBtn = e.target.closest('[data-forge-run]')
      if (runBtn) {
        const id = runBtn.dataset.forgeRun
        try {
          const out = await api.forgeRun({ id })
          toast(out.error ? out.error : (out.summary || `Ran ${id}`))
          if (out.status === 'rendered') ctx.switchView('studio')
          await refresh()
        } catch (err) { toast(err.message || 'Forge run failed') }
        return
      }
      const rbBtn = e.target.closest('[data-forge-rb]')
      if (rbBtn) {
        const id = rbBtn.dataset.forgeRb
        try { await api.forgeRollback(id); toast(`Rolled back ${id}`); await refresh() }
        catch (err) { toast(err.message || 'Rollback failed') }
        return
      }
      const delBtn = e.target.closest('[data-forge-del]')
      if (delBtn) {
        const id = delBtn.dataset.forgeDel
        try { await api.forgeDelete(id); toast(`Pruned ${id}`); await refresh() }
        catch (err) { toast(err.message || 'Prune failed') }
      }
    })
  }

  return { render, refresh }
}

export const createPluginsView = createIntegrationsView
