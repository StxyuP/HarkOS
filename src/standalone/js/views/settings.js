/* hark v3 — View 5: Settings (3 Presets + 4 Clean Categories, Live Key Recorder, HUD & Tray) */

import { api } from '../api.js'
import { getLang, t } from '../i18n.js'
import { DICTATE_MODES, ORB_SKINS, PRESETS, TRANSLATE_LANGUAGES, esc, state, toast } from '../state.js'

const TABS = [
  { id: 'persona', title: 'Voice & Style', group: 'quick' },
  { id: 'desktop', title: 'HUD, Tray & Hotkeys', group: 'quick' },
  { id: 'safety', title: 'Safety & Folder', group: 'quick' },
  { id: 'appearance', title: 'Appearance & Memory', group: 'advanced' }
]

const LEGACY_TAB_MAP = {
  identity: 'persona',
  voice: 'persona',
  brain: 'persona',
  hotkeys: 'desktop',
  orb: 'appearance',
  memory: 'appearance'
}

const LANGUAGE_CHOICES = [
  { id: 'auto', label: 'Auto (Mirror what you speak)' },
  { id: 'th', label: 'Thai-first (ไทย + English tech terms)' },
  { id: 'en', label: 'English-first' }
]

const TTS_VOICE_CHOICES = [
  { id: 'auto', label: 'Auto (Match spoken language)' },
  { id: 'th-TH-PremwadeeNeural', label: 'Thai · Premwadee (Female)' },
  { id: 'th-TH-NiwatNeural', label: 'Thai · Niwat (Male)' },
  { id: 'en-US-AriaNeural', label: 'English · Aria (Female)' },
  { id: 'en-US-GuyNeural', label: 'English · Guy (Male)' }
]

const HOTKEY_ROWS = [
  { action: 'toggle_call', settingKey: 'hotkey_call', label: 'Start / End Voice Call', hint: 'Talk hands-free from any app.', fallback: 'alt+shift+h' },
  { action: 'toggle_mute', settingKey: 'hotkey_mute', label: 'Mute / Unmute Mic', hint: 'Pause your mic during a call.', fallback: 'alt+shift+m' },
  { action: 'toggle_dictate', settingKey: 'hotkey_dictate', label: 'Dictate (Smart Clean)', hint: 'Speak and paste clean text into any box.', fallback: 'alt+shift+d' },
  { action: 'toggle_translate', settingKey: 'hotkey_translate', label: 'Dictate & Translate', hint: 'Speak naturally and paste in your chosen language.', fallback: 'alt+shift+t' },
  { action: 'toggle_hud', settingKey: 'hotkey_hud', label: 'Mini System HUD', hint: 'Show or hide the floating live action & command bar.', fallback: 'alt+shift+space' },
  { action: 'toggle_orb', settingKey: 'hotkey_orb', label: 'Floating Desktop Orb', hint: 'Show or hide the always-on-top desktop orb.', fallback: 'alt+shift+o' },
  { action: 'point_ask', settingKey: 'hotkey_point_ask', label: 'Point & Ask (Mouse Snap)', hint: 'Snap the area around your mouse and ask about it.', fallback: 'alt+shift+a' }
]

const PERSONA_AXES = [
  { key: 'persona_warmth', label: 'Warmth', levels: ['cool', 'balanced', 'warm'] },
  { key: 'persona_pushback', label: 'Honesty / Pushback', levels: ['gentle', 'candid', 'sharp'] },
  { key: 'persona_verbosity', label: 'Answer Length', levels: ['terse', 'natural', 'detailed'] },
  { key: 'persona_playfulness', label: 'Playfulness', levels: ['serious', 'subtle', 'playful'] }
]

const APPROVAL_MODE_CHOICES = [
  { id: 'confirm', label: 'Confirm first — ask before risky or file changes' },
  { id: 'yolo', label: 'Auto-run (YOLO) — run changes right away without asking' }
]

const MODIFIER_KEYS = new Set(['Control', 'Alt', 'Shift', 'Meta', 'OS'])

function formatComboDisplay(spec) {
  const raw = String(spec || '').trim()
  if (!raw) return 'Unbound'
  return raw.split('+').map(part => {
    const p = part.trim().toLowerCase()
    if (p === 'ctrl' || p === 'control') return 'Ctrl'
    if (p === 'alt') return 'Alt'
    if (p === 'shift') return 'Shift'
    if (p === 'win' || p === 'meta' || p === 'super') return 'Win'
    if (p.length === 1) return p.toUpperCase()
    return p.charAt(0).toUpperCase() + p.slice(1)
  }).join('+')
}

function keyEventToCombo(e) {
  if (MODIFIER_KEYS.has(e.key)) return null
  const parts = []
  if (e.ctrlKey) parts.push('ctrl')
  if (e.altKey) parts.push('alt')
  if (e.shiftKey) parts.push('shift')
  if (e.metaKey) parts.push('win')

  let main = ''
  const code = String(e.code || '')
  if (/^Key([A-Z])$/.test(code)) main = code.slice(3).toLowerCase()
  else if (/^Digit([0-9])$/.test(code)) main = code.slice(5)
  else if (/^F([1-9]|1[0-2])$/.test(code)) main = code.toLowerCase()
  else if (code === 'Space') main = 'space'
  else if (code === 'Tab') main = 'tab'
  else if (code === 'Enter') main = 'enter'
  else if (code === 'Backspace') main = 'backspace'
  else if (code.startsWith('Arrow')) main = code.slice(5).toLowerCase()
  else main = String(e.key || '').trim().toLowerCase()

  if (!main || main === 'unidentified' || main === 'dead') return null
  if (!parts.length && !/^f([1-9]|1[0-2])$/.test(main)) return null
  parts.push(main)
  return parts.join('+')
}

function overlayUrl() {
  try {
    return `${window.location.origin}/overlay`
  } catch {
    return 'http://127.0.0.1:8787/overlay'
  }
}

export function createSettingsView(ctx) {
  const $ = id => document.getElementById(id)
  const el = {
    subline: $('settingsSubline'),
    sysBadges: $('settingsSysBadges'),
    nav: $('settingsNav'),
    body: $('settingsBody')
  }

  let recordingHotkey = null
  let memoryInventory = null
  let memoryInventoryLoading = false
  let memoryInventoryError = ''
  let autostartEnabled = null
  let advancedOpen = false

  async function refreshAutostart() {
    try {
      const res = await api.autostartStatus()
      if (res && typeof res.enabled === 'boolean') {
        autostartEnabled = res.enabled
        if (state.activeView === 'settings' && state.activeSettingsTab === 'desktop') render()
      }
    } catch {}
  }

  function cancelRecording() {
    if (!recordingHotkey) return
    recordingHotkey = null
    window.removeEventListener('keydown', onRecordKeyDown, true)
  }

  async function refreshHotkeys() {
    try {
      const res = await api.hotkeys()
      if (res) {
        state.hotkeys = {
          enabled: res.enabled !== false,
          bindings: res.bindings || {},
          registered: res.registered || {},
          failed: res.failed || {}
        }
        if (state.activeView === 'settings') render()
      }
    } catch {}
  }

  async function commitHotkey(action, settingKey, combo) {
    const s = (state.status && state.status.settings) || {}
    const bindings = Object.assign({}, state.hotkeys.bindings || {})
    for (const row of HOTKEY_ROWS) {
      if (!bindings[row.action]) bindings[row.action] = s[row.settingKey] || row.fallback
    }
    bindings[action] = combo
    try {
      const res = await api.saveHotkeys({
        enabled: s.hotkeys_enabled !== false,
        bindings
      })
      if (res) {
        state.hotkeys = {
          enabled: res.enabled !== false,
          bindings: res.bindings || bindings,
          registered: res.registered || {},
          failed: res.failed || {}
        }
      }
      await ctx.loadStatus()
      const failedReason = state.hotkeys.failed && state.hotkeys.failed[action]
      if (failedReason) toast(`Hotkey conflict (${formatComboDisplay(combo)}): ${failedReason}`)
      else toast(`Bound ${formatComboDisplay(combo)}`)
    } catch (err) {
      // Fallback to direct settings save if /hotkeys endpoint is unavailable
      await ctx.saveSettings({ [settingKey]: combo }, `Saved ${formatComboDisplay(combo)}`)
    }
    render()
  }

  function onRecordKeyDown(e) {
    if (!recordingHotkey) return
    e.preventDefault()
    e.stopPropagation()
    if (e.key === 'Escape') {
      cancelRecording()
      render()
      return
    }
    const combo = keyEventToCombo(e)
    if (!combo) return
    const target = recordingHotkey
    cancelRecording()
    commitHotkey(target.action, target.settingKey, combo)
  }

  const toggleRow = (key, label, hint, checked) =>
    `<label class="setting-row"><div class="setting-row__info"><span class="setting-row__label">${esc(label)}</span>${hint ? `<span class="setting-row__hint">${esc(hint)}</span>` : ''}</div>` +
    `<input type="checkbox" class="switch" data-setting="${esc(key)}"${checked ? ' checked' : ''} /></label>`

  const selectRow = (key, label, hint, val, choices) =>
    `<div class="setting-row"><div class="setting-row__info"><span class="setting-row__label">${esc(label)}</span>${hint ? `<span class="setting-row__hint">${esc(hint)}</span>` : ''}</div>` +
    `<select class="field-select" data-setting="${esc(key)}">${choices.map(c => `<option value="${esc(c.id)}"${c.id === val ? ' selected' : ''}>${esc(c.label)}</option>`).join('')}</select></div>`

  const textRow = (key, label, hint, val, placeholder = 'Not set', type = 'text', mono = true) =>
    `<div class="setting-row setting-row--stack"><div class="setting-row__info"><span class="setting-row__label">${esc(label)}</span>${hint ? `<span class="setting-row__hint">${esc(hint)}</span>` : ''}</div>` +
    `<input type="${type}" class="field-input${mono ? ' mono' : ''}" data-setting="${esc(key)}" value="${esc(val || '')}" placeholder="${esc(placeholder)}" /></div>`

  const textareaRow = (key, label, hint, val, placeholder = '', rows = 3) =>
    `<div class="setting-row setting-row--stack"><div class="setting-row__info"><span class="setting-row__label">${esc(label)}</span>${hint ? `<span class="setting-row__hint">${esc(hint)}</span>` : ''}</div>` +
    `<textarea class="field-input" data-setting="${esc(key)}" rows="${rows}" placeholder="${esc(placeholder)}">${esc(val || '')}</textarea></div>`

  function renderPersonaVoice(s) {
    const isMika = (s.persona || (state.status && state.status.persona)) === 'mika'
    const sliders = PERSONA_AXES.map(axis => {
      const cur = s[axis.key] || axis.levels[1]
      const idx = Math.max(0, axis.levels.indexOf(cur))
      return (
        `<div class="setting-row">` +
        `  <div class="setting-row__info"><span class="setting-row__label">${esc(axis.label)}</span><span class="setting-row__hint mono">${esc(axis.levels[idx])}</span></div>` +
        `  <div class="slider-wrap"><input type="range" class="range-slider" min="0" max="${axis.levels.length - 1}" step="1" value="${idx}" data-axis-key="${esc(axis.key)}" data-axis-levels="${esc(axis.levels.join(','))}" /></div>` +
        `</div>`
      )
    }).join('')

    const custom = s.custom_personas || {}
    const names = Object.keys(custom)
    const cur = state.editingPersona || { id: '', label: '', self_name: '', style: '' }
    const listHtml = names.length
      ? names.map(id => {
          const raw = custom[id]
          const item = typeof raw === 'string' ? { label: id, style: raw, self_name: '' } : (raw || {})
          const selfTag = item.self_name ? ` · name: ${item.self_name}` : ''
          return (
            `<div class="setting-row"><div class="setting-row__info">` +
            `<span class="setting-row__label">${esc(item.label || id)} <span class="mono muted-ts">(${esc(id)}${esc(selfTag)})</span></span>` +
            `<span class="setting-row__hint">${esc((item.style || '').slice(0, 110))}</span></div>` +
            `<div class="inline-badges"><button type="button" class="btn btn--sm" data-persona-edit="${esc(id)}">Edit</button>` +
            `<button type="button" class="btn btn--sm btn--ghost" data-persona-del="${esc(id)}">Delete</button></div></div>`
          )
        }).join('')
      : '<div class="setting-row"><span class="setting-row__hint">No custom styles yet. Add one below if needed.</span></div>'

    const dictateOpts = DICTATE_MODES.map(m => ({ id: m.id, label: m.label }))
    const targetLang = s.translate_target_lang || 'English'
    const langChoices = TRANSLATE_LANGUAGES.map(l => ({ id: l, label: l }))
    if (!TRANSLATE_LANGUAGES.includes(targetLang)) langChoices.unshift({ id: targetLang, label: targetLang })
    const voices = ((state.status && state.status.voices) || ['Callirrhoe', 'Aoede']).map(v => ({ id: v, label: v }))
    const personas = ((state.status && state.status.personas) || [{ id: 'mika', label: 'Mika' }]).map(p => ({ id: p.id, label: p.label }))
    const curVoice = s.voice || (state.status && state.status.voice) || 'Callirrhoe'
    const curPersona = s.persona || (state.status && state.status.persona) || 'mika'
    const curUiLang = s.ui_language || getLang()

    return (
      `<h2 class="settings-section-title">Voice &amp; Style</h2>` +
      `<div class="setting-card">` +
      textRow('user_name', 'Your Name', 'How HarkOS calls you in conversation (e.g. พี่โชค or Alex).', s.user_name, 'e.g. พี่โชค / Alex', 'text', false) +
      selectRow('persona', 'Assistant Persona', 'Active personality profile for voice calls.', curPersona, personas) +
      selectRow('voice', 'Live Voice', 'Gemini Live speaker voice used in conversation.', curVoice, voices) +
      selectRow('primary_language', 'Spoken Language', 'Preferred language when talking to the voice assistant.', s.primary_language || 'auto', LANGUAGE_CHOICES) +
      selectRow('ui_language', 'Interface Language', 'Switch app menus and labels between Thai and English.', curUiLang, [
        { id: 'th', label: 'ภาษาไทย (TH)' },
        { id: 'en', label: 'English (EN)' }
      ]) +
      textareaRow('custom_instructions', 'Extra Instructions', 'Personal rules added to every voice call.', s.custom_instructions, 'e.g. Keep answers short and natural…', 3) +
      `<div class="setting-row">` +
      `  <div class="setting-row__info"><span class="setting-row__label">API Keys &amp; Thinking Brain</span><span class="setting-row__hint">Manage unlimited Gemini API keys, custom OpenAI-compatible URLs, and 9router.</span></div>` +
      `  <button type="button" class="btn btn--sm" id="openKeysToolsBtn">Open Keys &amp; Tools &rarr;</button>` +
      `</div>` +
      `</div>` +
      `<div class="mika-card">` +
      `  <div class="mika-card__info">` +
      `    <span class="mika-card__title">Mika · มิกะ ${isMika ? '<span class="badge badge--ok">Active</span>' : '<span class="badge">Preset</span>'}</span>` +
      `    <span class="mika-card__desc">Switch to Mika voice + warm, natural, playful tone in 1 click.</span>` +
      `  </div>` +
      `  <button type="button" class="btn btn--primary btn--sm" id="loadMikaBtn">Load Mika · มิกะ</button>` +
      `</div>` +
      `<div class="setting-card">${sliders}</div>` +
      `<div class="setting-card">` +
      selectRow('turn_detection', 'Reply Timing', 'How fast HarkOS replies after you stop speaking.', s.turn_detection || 'balanced', [
        { id: 'patient', label: 'Patient (wait longer)' }, { id: 'balanced', label: 'Balanced' }, { id: 'snappy', label: 'Snappy (fast reply)' }
      ]) +
      toggleRow('tool_earcon', 'Tool Sound Cue', 'Play a soft sound when HarkOS starts a tool.', s.tool_earcon !== false) +
      toggleRow('adaptive_endpointing', 'Noisy Room Shield', 'Wait a little longer in noisy environments.', s.adaptive_endpointing !== false) +
      toggleRow('deep_think_voice', 'Deep Think Voice', 'Use deeper thinking voice model during live calls.', s.deep_think_voice === true) +
      selectRow('visual_widgets_mode', 'Visual Cards', 'When Studio pops out mini charts or summary cards.', s.visual_widgets_mode || 'on_demand', [
        { id: 'off', label: 'Off' }, { id: 'on_demand', label: 'Only when useful' }, { id: 'smart_auto', label: 'Always automatic' }
      ]) +
      toggleRow('tool_queue', 'Run Tools in Order', 'Queue overlapping requests cleanly one after another.', s.tool_queue !== false) +
      `<div class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Max Queued Tools</span></div>` +
      `<input type="number" class="field-input field-input--num mono" data-setting="tool_queue_depth" min="1" max="32" value="${esc(Number(s.tool_queue_depth) || 8)}" /></div>` +
      selectRow('app_mode', 'Startup Screen', 'Choose Assistant console or Dictate focus on launch.', s.app_mode || 'assistant', [
        { id: 'assistant', label: 'Assistant (Live + Tools)' },
        { id: 'dictate', label: 'Dictate (Speech-to-Text)' }
      ]) +
      selectRow('dictate_default_mode', 'Default Dictate Mode', 'Mode used when pressing your global Dictate hotkey.', s.dictate_default_mode || 'smart', dictateOpts) +
      selectRow('translate_target_lang', 'Default Translate Language', 'Target language when using Dictate Translate mode.', targetLang, langChoices) +
      toggleRow('dictate_restore_clipboard', 'Keep Clipboard Safe', 'Restore what you copied before Dictate auto-pasted.', s.dictate_restore_clipboard !== false) +
      toggleRow('dictate_voice', 'Voice Dictate History & Words', 'Search past dictations or teach custom words by voice.', s.dictate_voice !== false) +
      selectRow('tts_voice', 'Read-Aloud Voice', 'Voice used when reading documents or articles aloud.', s.tts_voice || 'auto', TTS_VOICE_CHOICES) +
      `</div>` +
      `<div class="setting-card">${listHtml}</div>` +
      `<div class="setting-card"><div class="setting-row setting-row--stack">` +
      `<div class="setting-row__info"><span class="setting-row__label">${cur.id ? 'Edit Custom Style' : 'New Custom Style'}</span>` +
      `<span class="setting-row__hint">Create a custom assistant personality for specific tasks.</span></div>` +
      `<div class="three-col">` +
      `  <input type="text" class="field-input mono" id="pId" placeholder="slug (e.g. writer)" value="${esc(cur.id)}" />` +
      `  <input type="text" class="field-input" id="pLabel" placeholder="Display label" value="${esc(cur.label)}" />` +
      `  <input type="text" class="field-input" id="pSelfName" placeholder="Assistant name" value="${esc(cur.self_name || '')}" />` +
      `</div>` +
      `<textarea class="field-input" id="pStyle" rows="4" placeholder="How should this assistant talk and behave?">${esc(cur.style)}</textarea>` +
      `<div class="approval-card__actions">${cur.id ? '<button type="button" class="btn btn--sm btn--ghost" id="pCancel">Cancel</button>' : ''}` +
      `<button type="button" class="btn btn--primary btn--sm" id="pSave">Save style</button></div>` +
      `</div></div>`
    )
  }

  function renderDesktopHud(s) {
    const enabled = s.hotkeys_enabled !== false
    const hk = state.hotkeys || {}
    const bindings = hk.bindings || {}
    const registered = hk.registered || {}
    const failed = hk.failed || {}

    const rowsHtml = HOTKEY_ROWS.map(row => {
      const isRec = recordingHotkey && recordingHotkey.action === row.action
      const combo = bindings[row.action] || s[row.settingKey] || row.fallback
      let badgeHtml = ''
      if (!enabled) badgeHtml = '<span class="badge">Paused</span>'
      else if (failed[row.action]) badgeHtml = `<span class="badge badge--error" title="${esc(failed[row.action])}">Conflict</span>`
      else if (registered[row.action]) badgeHtml = '<span class="badge badge--ok">Active</span>'
      else badgeHtml = '<span class="badge">Saved</span>'
      return (
        `<div class="setting-row">` +
        `  <div class="setting-row__info"><span class="setting-row__label">${esc(row.label)}</span><span class="setting-row__hint">${esc(row.hint)}</span></div>` +
        `  <div class="hotkey-row__controls">` +
        `    ${badgeHtml}` +
        `    <button type="button" class="hotkey-btn${isRec ? ' hotkey-btn--recording' : ''}" data-hotkey-action="${esc(row.action)}" data-hotkey-setting="${esc(row.settingKey)}" title="Click then press a key combo (Esc to cancel)">${isRec ? 'Press keys…' : esc(formatComboDisplay(combo))}</button>` +
        `  </div>` +
        `</div>`
      )
    }).join('')

    const ovUrl = overlayUrl()
    return (
      `<h2 class="settings-section-title">HUD, Tray &amp; Hotkeys</h2>` +
      `<div class="setting-card">` +
      `<div class="setting-row">` +
      `  <div class="setting-row__info"><span class="setting-row__label">Mini System HUD</span><span class="setting-row__hint">Floating top bar that shows live task progress, summary cards, and quick /commands.</span></div>` +
      `  <button type="button" class="btn btn--primary btn--sm" id="toggleMiniHudBtn">Open / Hide Mini HUD</button>` +
      `</div>` +
      `<div class="setting-row">` +
      `  <div class="setting-row__info"><span class="setting-row__label">Floating Desktop Orb</span><span class="setting-row__hint">Always-on-top orb on your desktop for tap-to-talk and drag-and-drop files.</span></div>` +
      `  <div class="inline-badges">${state.orbOverlayRunning ? '<span class="badge badge--ok">Running</span>' : ''}<button type="button" class="btn btn--sm" id="toggleFloatingOrbBtn">Toggle Orb</button></div>` +
      `</div>` +
      `<label class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Start with Windows (System Tray)</span><span class="setting-row__hint">Launch quietly into the Windows tray when you sign in.</span></div>` +
      `<input type="checkbox" class="switch" id="settingsAutostartSwitch"${autostartEnabled ? ' checked' : ''} /></label>` +
      `<div class="setting-row">` +
      `  <div class="setting-row__info"><span class="setting-row__label">OBS Broadcast Overlay</span><span class="setting-row__hint mono">${esc(ovUrl)}</span></div>` +
      `  <div class="inline-badges"><button type="button" class="btn btn--sm" id="copyOverlayUrlBtn">Copy URL</button><a class="btn btn--sm btn--ghost" href="/overlay" target="_blank" rel="noopener">Open</a></div>` +
      `</div>` +
      `</div>` +
      `<div class="setting-card">` +
      toggleRow('hotkeys_enabled', 'Enable Global Hotkeys', 'Use shortcuts from any window.', enabled) +
      rowsHtml +
      `</div>`
    )
  }

  function renderSafety(s) {
    const rows = APPROVAL_MODE_CHOICES.map(r =>
      `<div class="tier-row"><span class="badge mono ${r.id === 'yolo' ? 'badge--warn' : ''}">${esc(r.id === 'yolo' ? 'YOLO' : 'Confirm')}</span>` +
      `<div class="tier-row__body"><strong>${esc(r.label)}</strong><span>${esc(r.id === 'yolo' ? 'Runs changes immediately' : 'Asks for your OK before changing files or closing apps')}</span></div></div>`
    ).join('')
    return (
      `<h2 class="settings-section-title">Safety &amp; Folder</h2>` +
      `<div class="setting-card">` +
      selectRow('approval_mode', 'Approval Gate', 'Choose whether HarkOS asks before making changes or closing apps.', s.approval_mode || 'confirm', APPROVAL_MODE_CHOICES) +
      textRow('project_root', 'Project Folder', 'Main workspace folder for reading, searching, and guarded edits.', s.project_root, 'Absolute folder path on this device') +
      selectRow('fs_access_mode', 'File Access Scope', 'Limit how far file tools can browse (secrets are always blocked).', s.fs_access_mode || 'user_home', [
        { id: 'project', label: 'Project Folder Only' },
        { id: 'workspace', label: 'Workspace Directory' },
        { id: 'user_home', label: 'User Home (Default)' }
      ]) +
      selectRow('vision_crop', 'Default Screenshot Area', 'What to capture when asking HarkOS to look at your screen.', s.vision_crop || 'window', [
        { id: 'window', label: 'Active Window' },
        { id: 'cursor', label: 'Around Mouse Cursor' },
        { id: 'desktop', label: 'Full Screen' }
      ]) +
      toggleRow('voice_approval', 'Approve by Voice', 'Say "approve" instead of clicking Confirm on screen.', s.voice_approval !== false) +
      `<div class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Max Background Mission Steps</span><span class="setting-row__hint">Safety step limit per autonomous mission (5–40).</span></div>` +
      `<input type="number" class="field-input field-input--num mono" data-setting="mission_max_steps" min="5" max="40" value="${esc(Number(s.mission_max_steps) || 20)}" /></div>` +
      toggleRow('evolution_auto_capture', 'Record Error Log', 'Save local tool errors so you can inspect them in Activity.', s.evolution_auto_capture !== false) +
      `</div>` +
      `<div class="setting-card"><div class="tier-matrix">${rows}</div></div>`
    )
  }

  function renderAppearanceMemory(s) {
    const cur = state.orbSkin || s.orb_skin || 'obsidian-mist'
    const cards = ORB_SKINS.map(sk =>
      `<button type="button" class="skin-card${sk.id === cur ? ' skin-card--active' : ''}" data-skin-pick="${esc(sk.id)}">` +
      `  <span class="skin-card__swatch skin-card__swatch--${esc(sk.id)}"></span>` +
      `  <span class="skin-card__name">${esc(sk.name)}</span>` +
      `  <span class="skin-card__desc">${esc(sk.desc)}</span>` +
      `</button>`
    ).join('')
    const mem = (state.status && state.status.memory) || {}
    const opts = (mem.options || ['auto', 'memcore', 'builtin', 'none']).map(id => ({
      id, label: id === mem.effective ? `${id} · in use` : id
    }))
    return (
      `<h2 class="settings-section-title">Appearance &amp; Memory</h2>` +
      `<div class="skin-grid">${cards}</div>` +
      `<div class="setting-card">` +
      `<div class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Orb Brightness</span><span class="setting-row__hint">0 hides the orb · 80 default · 100 brightest.</span></div>` +
      `<input type="number" class="field-input field-input--num mono" data-setting="orb_intensity" min="0" max="100" value="${esc(Number(s.orb_intensity ?? 80))}" /></div>` +
      toggleRow('orb_floating', 'Start Floating Orb Automatically', 'Open the desktop orb when HarkOS starts.', Boolean(s.orb_floating)) +
      toggleRow('orb_gestures', 'Action Animations on Orb', 'Show subtle gestures while scanning, typing, or finishing work.', s.orb_gestures !== false) +
      `<label class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Warm Paper Light Theme</span><span class="setting-row__hint">Switch between Warm Obsidian (dark) and Warm Paper (light).</span></div>` +
      `<input type="checkbox" class="switch" id="settingsThemeSwitch"${state.theme === 'light' ? ' checked' : ''} /></label>` +
      `<label class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Focus Mode (Hide Transcript)</span><span class="setting-row__hint">Center the Living Orb on the Studio screen.</span></div>` +
      `<input type="checkbox" class="switch" id="settingsFocusSwitch"${state.focusMode ? ' checked' : ''} /></label>` +
      `</div>` +
      `<div class="setting-card">` +
      selectRow('memory_provider', 'Memory Store', 'Where HarkOS stores long-term facts and preferences.', mem.choice || s.memory_provider || 'auto', opts) +
      textRow('memory_project', 'Memory Folder Name', 'Project label used for long-term recall.', s.memory_project || 'default', 'default') +
      toggleRow('call_journal', 'Remember Recent Calls', 'Save a short summary of each call for continuity.', s.call_journal !== false) +
      `<div class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Continuity Window (Minutes)</span></div>` +
      `<input type="number" class="field-input field-input--num mono" data-setting="journal_window_minutes" min="1" max="120" value="${esc(Number(s.journal_window_minutes) || 10)}" /></div>` +
      `</div>` +
      `<div class="setting-card">` +
      `<div class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Memory Audit</span><span class="setting-row__hint">Inspect where local memory files live without loading secrets.</span></div><button type="button" class="btn btn--sm" id="refreshMemoryInventoryBtn">Inspect</button></div>` +
      `<div id="memoryInventoryBody">${renderMemoryInventoryPanel()}</div>` +
      `</div>` +
      `<div class="setting-card">` +
      `<div class="setting-row"><div class="setting-row__info"><span class="setting-row__label">Backup &amp; Local Logs</span><span class="setting-row__hint">Export or import settings (API keys are never included), or clear local logs.</span></div>` +
      `<div class="inline-badges">` +
      `  <button type="button" class="btn btn--sm" id="exportSettingsBtn">Export JSON</button>` +
      `  <button type="button" class="btn btn--sm btn--ghost" id="importSettingsBtn">Import JSON</button>` +
      `  <button type="button" class="btn btn--sm btn--ghost" id="exportActivityBtn">Export Logs</button>` +
      `  <button type="button" class="btn btn--sm btn--ghost" id="clearActivityBtn">Clear Logs</button>` +
      `  <input type="file" id="importSettingsFile" accept=".json,application/json" class="hidden" />` +
      `</div></div>` +
      `</div>`
    )
  }

  function renderMemoryInventoryPanel() {
    if (memoryInventoryLoading) return '<div class="setting-row"><span class="setting-row__hint">Scanning memory stores…</span></div>'
    if (memoryInventoryError) return '<div class="setting-row"><span class="setting-row__hint">' + esc(memoryInventoryError) + '</span></div>'
    if (!memoryInventory) return '<div class="setting-row"><span class="setting-row__hint">Inventory has not been loaded yet.</span></div>'
    const rows = (memoryInventory.stores || []).map(store => {
      const status = String(store.status || 'unknown').replace(/_/g, ' ')
      const caps = Object.entries(store.hark_capabilities || {})
        .filter(([, value]) => value === true || value === 'delegated')
        .map(([key, value]) => key + (value === 'delegated' ? ' (via provider)' : ''))
      const providerCaps = Array.isArray(store.provider_capabilities)
        ? store.provider_capabilities.join(', ')
        : String(store.provider_capabilities || 'not inspected')
      const engineCaps = Array.isArray(store.engine_capabilities) ? store.engine_capabilities.join(', ') : ''
      const artifacts = (store.artifacts || []).map(item =>
        esc(item.name) + ' · ' + (item.present ? Number(item.size_bytes || 0).toLocaleString() + ' bytes' : item.blocked_symlink ? 'blocked symlink' : item.unreadable ? 'unreadable' : 'not present')
      ).join(' · ')
      const retention = store.retention
        ? 'Retention: ' + (store.retention.max_items == null ? 'provider-defined' : 'max ' + store.retention.max_items + ' items') + (store.retention.expires_after_days == null ? ' · no age expiry' : ' · ' + store.retention.expires_after_days + ' day expiry')
        : ''
      const namespaces = store.namespaces
        ? 'Namespaces: memory=' + String(store.namespaces.memory_project || '') + ' · journal=' + String(store.namespaces.journal_project || '')
        : ''
      return '<div class="setting-row setting-row--stack"><div class="setting-row__info">' +
        '<span class="setting-row__label">' + esc(store.name) + ' <span class="badge mono">' + esc(status) + '</span></span>' +
        '<span class="setting-row__hint">Owner: ' + esc(store.owner || 'unknown') + ' · Storage: ' + esc(store.storage || 'provider-managed') + '</span>' +
        (store.notes ? '<span class="setting-row__hint">' + esc(store.notes) + '</span>' : '') +
        (artifacts ? '<span class="setting-row__hint mono">' + artifacts + '</span>' : '') +
        (namespaces ? '<span class="setting-row__hint">' + esc(namespaces) + '</span>' : '') +
        (retention ? '<span class="setting-row__hint">' + esc(retention) + '</span>' : '') +
        '<span class="setting-row__hint">HARK access: ' + esc(caps.join(', ') || 'none exposed') + ' · Provider operations: ' + esc(providerCaps) + '</span>' +
        (engineCaps ? '<span class="setting-row__hint">Engine lifecycle: ' + esc(engineCaps) + '</span>' : '') +
        '</div></div>'
    }).join('')
    return rows || '<div class="setting-row"><span class="setting-row__hint">No stores reported.</span></div>'
  }

  async function refreshMemoryInventory() {
    memoryInventoryLoading = true
    memoryInventoryError = ''
    const target = $('memoryInventoryBody')
    if (target) target.innerHTML = renderMemoryInventoryPanel()
    try {
      memoryInventory = await api.memoryInventory()
    } catch (err) {
      memoryInventoryError = err.message || 'Could not load memory inventory'
    } finally {
      memoryInventoryLoading = false
      const body = $('memoryInventoryBody')
      if (body) body.innerHTML = renderMemoryInventoryPanel()
    }
  }

  function render() {
    const s = (state.status && state.status.settings) || {}
    if (window.harkSettingsModel && state.status) {
      const m = window.harkSettingsModel(state.status)
      el.subline.textContent = m.line || t('settings_desc')
    }

    const presetMatches = key => {
      const patch = PRESETS[key]?.patch || {}
      return Object.entries(patch).every(([k, v]) => s[k] === v)
    }
    document.querySelectorAll('.preset-card[data-preset]').forEach(btn => {
      const active = presetMatches(btn.dataset.preset)
      btn.classList.toggle('preset-card--active', active)
      btn.setAttribute('aria-pressed', active ? 'true' : 'false')
      const badge = btn.querySelector('.preset-card__badge')
      if (badge) badge.hidden = !active
    })

    if (el.sysBadges && state.status) {
      const st = state.status
      const badge = (label, value) =>
        `<span class="sys-badge">${esc(label)} <b>${esc(value)}</b></span>`
      const memLabel = (st.memory && typeof st.memory === 'object')
        ? (st.memory.effective || st.memory.choice || 'local')
        : (st.memory_provider || st.memory || s.memory_provider || 'local')
      const poolTotal = Number((st.pool && st.pool.keys) || 0)
      const poolAvail = Number((st.pool && st.pool.available != null) ? st.pool.available : poolTotal)
      const keysLabel = poolTotal > 0 ? `${poolAvail}/${poolTotal}` : (st.configured ? '1/1' : '0')
      el.sysBadges.innerHTML = [
        badge('Persona', st.persona || s.persona || '—'),
        badge('Model', st.model || '—'),
        badge('Memory', memLabel),
        badge('Keys', keysLabel),
        badge('Translate', s.translate_target_lang || 'English'),
        badge('Hotkeys', `${Object.keys(state.hotkeys?.registered || {}).length}/${HOTKEY_ROWS.length}`)
      ].join('')
    }
    const mappedTab = LEGACY_TAB_MAP[state.activeSettingsTab] || state.activeSettingsTab
    const validTab = TABS.some(t => t.id === mappedTab) ? mappedTab : 'persona'
    state.activeSettingsTab = validTab
    if (TABS.some(t => t.id === validTab && t.group === 'advanced')) advancedOpen = true

    const quickTabs = TABS.filter(t => t.group === 'quick')
    const advTabs = TABS.filter(t => t.group === 'advanced')
    const renderTabBtn = tab =>
      `<button type="button" class="nav-item${tab.id === validTab ? ' nav-item--active' : ''}" data-stab="${esc(tab.id)}"${tab.id === validTab ? ' aria-current="page"' : ''}>${esc(tab.title)}</button>`

    el.nav.innerHTML =
      `<div class="rail__section-label">${esc(t('settings_quick'))}</div>` +
      quickTabs.map(renderTabBtn).join('') +
      `<button type="button" class="nav-item settings-adv-toggle" id="settingsAdvToggle" aria-expanded="${advancedOpen}">${advancedOpen ? '▾ ' : '▸ '}${esc(t('settings_advanced'))}</button>` +
      (advancedOpen ? advTabs.map(renderTabBtn).join('') : '')

    if (validTab === 'persona') el.body.innerHTML = renderPersonaVoice(s)
    else if (validTab === 'desktop') {
      el.body.innerHTML = renderDesktopHud(s)
      if (autostartEnabled === null) refreshAutostart()
    } else if (validTab === 'safety') el.body.innerHTML = renderSafety(s)
    else {
      el.body.innerHTML = renderAppearanceMemory(s)
      if (!memoryInventory && !memoryInventoryLoading && !memoryInventoryError) refreshMemoryInventory()
    }
  }

  // Events
  document.querySelectorAll('.preset-card[data-preset]').forEach(btn => {
    btn.addEventListener('click', () => {
      const p = PRESETS[btn.dataset.preset]
      if (p) ctx.saveSettings(p.patch, `Applied ${p.label}`)
    })
  })

  el.nav.addEventListener('click', e => {
    if (e.target.closest('#settingsAdvToggle')) {
      advancedOpen = !advancedOpen
      render()
      return
    }
    const b = e.target.closest('[data-stab]')
    if (!b) return
    cancelRecording()
    state.activeSettingsTab = b.dataset.stab
    state.editingPersona = null
    render()
    if (state.activeSettingsTab === 'desktop') {
      refreshHotkeys()
      refreshAutostart()
    }
  })

  el.body.addEventListener('change', async e => {
    if (e.target.id === 'settingsThemeSwitch') return ctx.applyTheme(e.target.checked ? 'light' : 'dark', true)
    if (e.target.id === 'settingsFocusSwitch') return ctx.applyFocusMode(e.target.checked)
    if (e.target.id === 'settingsAutostartSwitch') {
      try {
        const res = await api.setAutostart(e.target.checked)
        autostartEnabled = Boolean(res && res.enabled)
        toast(autostartEnabled ? 'Will start with Windows (Tray)' : 'Windows autostart disabled')
      } catch (err) {
        toast(err.message || 'Could not update Windows autostart')
        render()
      }
      return
    }
    if (e.target.id === 'importSettingsFile') {
      const file = e.target.files && e.target.files[0]
      e.target.value = ''
      if (!file) return
      try {
        const text = await file.text()
        const parsed = JSON.parse(text)
        const payload = (parsed && typeof parsed === 'object' && parsed.settings && typeof parsed.settings === 'object')
          ? parsed.settings
          : parsed
        if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
          return toast('Invalid config JSON file')
        }
        await api.importSettings(payload)
        await ctx.loadStatus()
        toast('Imported hark config JSON')
        render()
      } catch (err) {
        toast(err.message || 'Import failed')
      }
      return
    }
    const slider = e.target.closest('[data-axis-key]')
    if (slider) {
      const levels = slider.dataset.axisLevels.split(',')
      const val = levels[Number(slider.value)] || levels[0]
      ctx.saveSettings({ [slider.dataset.axisKey]: val }, `${slider.dataset.axisKey.replace('persona_', '')}: ${val}`)
      return
    }
    const inp = e.target.closest('[data-setting]')
    if (!inp) return
    const key = inp.dataset.setting
    let val = inp.type === 'checkbox' ? inp.checked : inp.type === 'number' ? Number(inp.value) : inp.value.trim()
    if (key === 'mission_max_steps') val = Math.max(5, Math.min(40, Math.round(val || 20)))
    if (key === 'orb_intensity') val = Math.max(0, Math.min(100, Math.round(Number.isFinite(val) ? val : 80)))
    if (key === 'hotkeys_enabled') {
      await ctx.saveSettings({ hotkeys_enabled: val }, val ? 'Global hotkeys enabled' : 'Global hotkeys paused')
      try {
        const res = await api.saveHotkeys({ enabled: val })
        if (res) {
          state.hotkeys = {
            enabled: res.enabled !== false,
            bindings: res.bindings || state.hotkeys.bindings || {},
            registered: res.registered || {},
            failed: res.failed || {}
          }
          render()
        }
      } catch {}
      return
    }
    if (key === 'orb_floating') {
      await ctx.saveSettings({ orb_floating: val }, val ? 'Floating Orb enabled' : 'Floating Orb disabled')
      if (ctx.toggleFloatingOrb) await ctx.toggleFloatingOrb(Boolean(val))
      return
    }
    if (key === 'deep_think_voice' && ctx.engine && typeof ctx.engine.switchModel === 'function') {
      const s = (state.status && state.status.settings) || {}
      ctx.engine.switchModel(val ? 'gemini-3.8-live-extended-thinking' : (s.model || 'gemini-4-live'))
    }
    if (key === 'voice' && ctx.engine && typeof ctx.engine.switchVoice === 'function') {
      ctx.engine.switchVoice(val)
    }
    if (key === 'persona' && ctx.engine && typeof ctx.engine.switchPersona === 'function') {
      ctx.engine.switchPersona(val)
    }
    if (key === 'ui_language' && typeof ctx.applyLang === 'function') {
      ctx.applyLang(val, true)
      toast(val === 'th' ? 'ภาษาไทย' : 'English')
      return
    }
    if (key === 'app_mode' && typeof ctx.setAppMode === 'function') {
      ctx.setAppMode(val, { persist: true, silent: false })
      return
    }
    ctx.saveSettings({ [key]: val }, 'Saved')
  })

  el.body.addEventListener('click', async e => {
    if (e.target.closest('#refreshMemoryInventoryBtn')) return refreshMemoryInventory()
    if (e.target.closest('#openKeysToolsBtn')) {
      if (ctx.switchView) ctx.switchView('tools')
      return
    }

    const skinBtn = e.target.closest('[data-skin-pick]')
    if (skinBtn) return ctx.setOrbSkin(skinBtn.dataset.skinPick)

    if (e.target.closest('#loadMikaBtn')) {
      if (ctx.activateMika) await ctx.activateMika()
      render()
      return
    }

    const hkBtn = e.target.closest('[data-hotkey-action]')
    if (hkBtn) {
      const action = hkBtn.dataset.hotkeyAction
      const settingKey = hkBtn.dataset.hotkeySetting
      if (recordingHotkey && recordingHotkey.action === action) {
        cancelRecording()
        render()
        return
      }
      cancelRecording()
      recordingHotkey = { action, settingKey }
      window.addEventListener('keydown', onRecordKeyDown, true)
      render()
      return
    }

    if (e.target.closest('#toggleMiniHudBtn')) {
      if (ctx.toggleMiniHud) {
        await ctx.toggleMiniHud()
      } else {
        try {
          const res = await api.toggleHud()
          toast(res && res.visible ? 'Mini System HUD opened' : 'Mini System HUD hidden')
        } catch (err) { toast(err.message || 'Mini HUD unavailable') }
      }
      return
    }

    if (e.target.closest('#toggleFloatingOrbBtn')) {
      if (ctx.toggleFloatingOrb) await ctx.toggleFloatingOrb()
      return
    }

    if (e.target.closest('#copyOverlayUrlBtn')) {
      const url = overlayUrl()
      try {
        await navigator.clipboard.writeText(url)
        toast(`Copied ${url}`)
      } catch {
        toast(url)
      }
      return
    }

    if (e.target.closest('#exportActivityBtn')) {
      try {
        const blob = await api.exportActivity()
        const url = URL.createObjectURL(blob)
        const a = document.createElement('a')
        a.href = url
        a.download = 'hark-activity-export.zip'
        document.body.appendChild(a)
        a.click()
        a.remove()
        URL.revokeObjectURL(url)
        toast('Exported HarkOS activity data')
      } catch (err) {
        toast(err.message || 'Activity export failed')
      }
      return
    }

    if (e.target.closest('#clearActivityBtn')) {
      const confirmed = window.confirm('Clear HarkOS local event logs and Call Continuity files? Your saved Native Memory entries will not be deleted.')
      if (!confirmed) return
      try {
        const result = await api.clearActivity()
        toast('Cleared ' + ((result.deleted || []).join(', ') || 'no local activity files'))
      } catch (err) {
        toast(err.message || 'Could not clear activity data')
      }
      return
    }
    if (e.target.closest('#exportSettingsBtn')) {
      try {
        const res = await api.exportSettings()
        const json = JSON.stringify((res && res.settings) || res || {}, null, 2)
        const blob = new Blob([json], { type: 'application/json' })
        const url = URL.createObjectURL(blob)
        const a = document.createElement('a')
        a.href = url
        a.download = 'hark-settings.json'
        document.body.appendChild(a)
        a.click()
        a.remove()
        URL.revokeObjectURL(url)
        toast('Exported hark-settings.json (keys stripped)')
      } catch (err) {
        toast(err.message || 'Export failed')
      }
      return
    }

    if (e.target.closest('#importSettingsBtn')) {
      const picker = $('importSettingsFile')
      if (picker) picker.click()
      return
    }

    const editBtn = e.target.closest('[data-persona-edit]')
    if (editBtn && state.status) {
      const id = editBtn.dataset.personaEdit
      const raw = ((state.status.settings && state.status.settings.custom_personas) || {})[id]
      const item = typeof raw === 'string' ? { label: id, style: raw, self_name: '' } : (raw || {})
      state.editingPersona = { id, label: item.label || id, self_name: item.self_name || '', style: item.style || '' }
      return render()
    }

    const delBtn = e.target.closest('[data-persona-del]')
    if (delBtn) {
      try { await api.deletePersona(delBtn.dataset.personaDel); state.editingPersona = null; await ctx.loadStatus(); toast('Persona deleted') }
      catch (err) { toast(err.message || 'Delete failed') }
      return
    }

    if (e.target.closest('#pCancel')) { state.editingPersona = null; return render() }

    if (e.target.closest('#pSave')) {
      const name = ($('pId').value || '').trim().toLowerCase()
      const label = ($('pLabel').value || '').trim() || name
      const self_name = ($('pSelfName').value || '').trim()
      const style = ($('pStyle').value || '').trim()
      if (!name || !style) return toast('Persona slug and style are required')
      try {
        await api.savePersona({ name, label, self_name, style })
        state.editingPersona = null
        await ctx.loadStatus()
        toast(`Saved persona ${label}`)
      } catch (err) {
        toast(err.message || 'Save failed')
      }
    }
  })

  return { render, refreshHotkeys }
}
