/* hark Wave 1 — Lightweight Zero-Bundler i18n (TH / EN) */

export const LANG_KEY = 'hark.standalone.uiLang'

const DICT = {
  th: {
    brand_sub: 'ผู้ช่วยเสียง',
    cmd_trigger: 'คำสั่งด่วน…',
    nav_workspace: 'เมนู',
    nav_studio: 'หน้าหลัก',
    nav_dictate: 'พิมพ์เสียง',
    nav_activity: 'ประวัติ',
    nav_memory: 'ความจำ',
    nav_plugins: 'คีย์ & เครื่องมือ',
    nav_settings: 'ตั้งค่า',
    rail_keys: 'คีย์',
    mode_assistant: 'ผู้ช่วย',
    mode_dictate: 'พิมพ์เสียง',
    btn_start_call: 'เริ่มคุย',
    btn_end_call: 'วางสาย',
    btn_transcript: 'บทสนทนา',
    btn_hide_transcript: 'ซ่อนบทสนทนา',
    theme_light: 'สว่าง',
    theme_dark: 'มืด',
    lang_badge: 'TH',
    studio_ready: 'พร้อมคุย',
    studio_subtitle: 'กดเริ่มคุย หรือ Alt+Shift+H เพื่อสั่งงานด้วยเสียง',
    prompt_screen: 'ดูหน้าจอแล้วสรุป',
    prompt_news: 'เช็กข่าว AI วันนี้',
    prompt_music: 'เปิดเพลง Lo-fi',
    prompt_clip: 'อ่านคลิปบอร์ด',
    dictate_desc: 'พูดแล้วพิมพ์ลงช่องเคอร์เซอร์ทันที พร้อมแปลเป็นภาษาไหนก็ได้และพจนานุกรมคำส่วนตัว',
    dictate_target_lang: 'แปลเป็นภาษา',
    activity_desc: 'ดูงานที่กำลังรัน กดอนุมัติคำสั่ง และสรุปการคุยล่าสุด',
    tools_title: 'คีย์ & เครื่องมือ',
    tools_desc: 'ถอดเปลี่ยน Gemini key หรือ 9router ได้ตลอด จัดการ MCP และเปิด-ปิดเครื่องมือในที่เดียว',
    settings_desc: 'ปรับบุคลิก เสียงพูด คีย์ลัด Mini HUD โหมดยืนยัน และหน้าตาแอป',
    mic_test: 'ทดสอบไมค์',
    mic_retry: 'ลองใหม่',
    mic_ok: 'ไมค์ใช้ได้ ✓ พูดสั่งงานได้เลย',
    mic_denied: 'ไมค์ถูกปฏิเสธ — อนุญาตไมโครโฟนในเบราว์เซอร์/ระบบ แล้วลองใหม่',
    mic_none: 'ไม่พบไมโครโฟน — เสียบไมค์หรือเปิดไมค์ในระบบ แล้วลองใหม่',
    mic_busy: 'ไมค์ถูกแอปอื่นใช้อยู่ — ปิดแอปที่อัดเสียงอยู่ แล้วลองใหม่',
    mic_timeout: 'ไมค์ไม่ตอบสนอง — ลองใหม่ หรือพิมพ์สั่งงานในช่องด้านล่าง',
    mic_checking: 'กำลังทดสอบไมค์… พูดอะไรสักอย่าง',
    mic_heard: 'ได้ยินเสียงคุณแล้ว ✓ พูดสั่งงานได้เลย',
    say_placeholder: 'พิมพ์สั่งงาน หรือถามอะไรก็ได้… (Enter)',
    approve_confirm: 'ยืนยัน',
    approve_scope: 'อนุญาตแบบนี้ทั้งสาย',
    approve_deny: 'ยกเลิก',
    mutating_click_only: 'การกระทำนี้ต้องกดยืนยันในหน้าจอเท่านั้น',
    approve_details: 'ดูรายละเอียด',
    approve_hide_details: 'ซ่อนรายละเอียด',
    approve_voice_hint: 'พูด "ยืนยัน" หรือกดปุ่ม',
    mutating_approval: 'งานนี้จะเปลี่ยนสถานะ — รอยืนยันในโหมด Confirm',
    approval_mode_confirm: 'ยืนยันก่อน',
    approval_mode_yolo: 'YOLO (รันเลย)',
    approval_more: '+{n} รายการรออนุมัติ',
    settings_quick: 'ตั้งค่าหลัก',
    settings_advanced: 'หน้าตา & ความจำ',
    memory_title: 'ความจำของ HarkOS',
    memory_desc: 'ความจำในเครื่อง 100% (SQLite FTS5) — สอนข้อเท็จจริง ความชอบ หรือบทเรียนให้จำข้ามสาย',
    memory_add_placeholder: 'สอนให้ HarkOS จำเรื่องใหม่ (เช่น ชอบให้สรุปสั้นๆ 3 ข้อ)…',
    memory_search_placeholder: 'ค้นหาความจำ (ไทย / อังกฤษ)…',
    memory_remember: 'บันทึกความจำ',
    memory_update: 'อัปเดตความจำ',
    memory_empty: 'ยังไม่มีความจำในหมวดนี้ — พิมพ์ด้านบนเพื่อสอน HarkOS ได้เลย',
    btn_refresh: 'รีเฟรช'
  },
  en: {
    brand_sub: 'Voice Secretary',
    cmd_trigger: 'Command…',
    nav_workspace: 'Menu',
    nav_studio: 'Home',
    nav_dictate: 'Dictate',
    nav_activity: 'History',
    nav_memory: 'Memory',
    nav_plugins: 'Keys & Tools',
    nav_settings: 'Settings',
    mode_assistant: 'Assistant',
    mode_dictate: 'Dictate',
    btn_start_call: 'Start call',
    btn_end_call: 'End call',
    btn_transcript: 'Transcript',
    btn_hide_transcript: 'Hide Transcript',
    theme_light: 'Light',
    rail_keys: 'Keys',
    theme_dark: 'Dark',
    lang_badge: 'EN',
    studio_ready: 'Ready',
    studio_subtitle: 'Press Start call or Alt+Shift+H to speak hands-free.',
    prompt_screen: 'Summarize screen',
    prompt_news: 'Today AI news',
    prompt_music: 'Play Lo-fi music',
    prompt_clip: 'Read clipboard',
    dictate_desc: 'Speak into any cursor field, translate to any Gemini language, and keep personal terms accurate.',
    dictate_target_lang: 'Translate to',
    activity_desc: 'Track running tasks, approve sensitive actions, and review recent logs.',
    tools_title: 'Keys & Tools',
    tools_desc: 'Swap Gemini keys or 9router anytime, manage MCP servers, and toggle tools in one place.',
    settings_desc: 'Customize voice style, hotkeys, Mini HUD, safety confirm mode, and appearance.',
    mic_test: 'Test Mic',
    mic_retry: 'Retry',
    mic_ok: 'Mic ready ✓ Speak anytime',
    mic_denied: 'Mic denied — allow microphone access in your browser/OS and retry',
    mic_none: 'No mic found — plug in or enable a microphone and retry',
    mic_busy: 'Mic is busy in another app — close it and retry',
    mic_timeout: 'No mic input heard — retry or type your message below',
    mic_checking: 'Testing mic… say a few words',
    mic_heard: 'Heard you clearly ✓ Ready to talk',
    say_placeholder: 'Ask or type… (Enter)',
    approve_confirm: 'Confirm',
    approve_scope: 'Allow all like this',
    approve_deny: 'Cancel',
    mutating_click_only: 'This action requires an on-screen click to confirm',
    approve_details: 'Details',
    approve_hide_details: 'Hide details',
    approve_voice_hint: 'Say "approve" or click',
    mutating_approval: 'This action changes state — parked for approval in Confirm mode',
    approval_mode_confirm: 'Confirm first',
    approval_mode_yolo: 'YOLO (run everything)',
    approval_more: '+{n} more pending',
    settings_quick: 'Core Settings',
    settings_advanced: 'Look & Memory',
    memory_title: 'HarkOS Native Memory',
    memory_desc: '100% local SQLite FTS5 memory — teach facts, preferences, decisions, and lessons across calls.',
    memory_add_placeholder: 'Teach HarkOS something new (e.g. Always summarize in 3 short bullets)…',
    memory_search_placeholder: 'Search memory (Thai / English)…',
    memory_remember: 'Remember',
    memory_update: 'Update Memory',
    memory_empty: 'No memories in this category yet — type above to teach HarkOS.',
    btn_refresh: 'Refresh'
  }
}

let currentLang = 'th'
try {
  const saved = localStorage.getItem(LANG_KEY)
  if (saved === 'en' || saved === 'th') currentLang = saved
} catch {}

export function getLang() {
  return currentLang
}

export function setLang(lang) {
  const next = lang === 'en' ? 'en' : 'th'
  currentLang = next
  try {
    document.documentElement.lang = next
    localStorage.setItem(LANG_KEY, next)
  } catch {}
  return next
}

export function t(key, vars = null) {
  const table = DICT[currentLang] || DICT.en
  let str = table[key] != null ? table[key] : (DICT.en[key] != null ? DICT.en[key] : key)
  if (vars && typeof vars === 'object') {
    for (const [k, v] of Object.entries(vars)) {
      str = str.replaceAll(`{${k}}`, String(v))
    }
  }
  return str
}

export function applyI18n(root = document) {
  if (!root || !root.querySelectorAll) return
  root.querySelectorAll('[data-i18n]').forEach(el => {
    const key = el.getAttribute('data-i18n')
    if (key) el.textContent = t(key)
  })
  root.querySelectorAll('[data-i18n-placeholder]').forEach(el => {
    const key = el.getAttribute('data-i18n-placeholder')
    if (key) el.setAttribute('placeholder', t(key))
  })
}
