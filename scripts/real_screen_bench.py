"""Real-screen goal-oriented HTML benchmark for HarkOS (zero mocks, real DOM truth).

Serves a local Thai/English YouTube-like page on 127.0.0.1 with:
  - role="tab" 'หน้าแรก' and 'วิดีโอ'
  - Trap video card 'วิดีโอแนะนำสำหรับคุณ — คลิปแรก' on หน้าแรก
  - Clips #1–#6 on วิดีโอ (#5 = 'ความลับที่คับแค้น', positioned below the fold so scroll matters)
  - Mute / Like controls
Every real DOM click/scroll posts to /api/event so grading reads actual browser state,
never tool self-reports.

Usage:
  python scripts/real_screen_bench.py --serve-only   # keep page running for live voice/manual test
  python scripts/real_screen_bench.py --self-check   # verify server + DOM API contract offline
"""
from __future__ import annotations

import argparse
import http.server
import json
import threading
import urllib.request
from pathlib import Path

HTML_PAGE = r"""<!doctype html>
<html lang="th">
<head>
<meta charset="utf-8" />
<title>Lowcost Channel - HarkOS Real Bench</title>
<style>
  body { margin: 0; font-family: system-ui, sans-serif; background: #0f0f12; color: #f2ede2; }
  header { padding: 18px 28px; border-bottom: 1px solid #262936; display: flex; gap: 16px; align-items: center; }
  .tabs { display: flex; gap: 10px; padding: 12px 28px; border-bottom: 1px solid #262936; }
  [role="tab"] { background: #1b1f2d; color: #f2ede2; border: 1px solid #30354a; border-radius: 999px; padding: 10px 20px; font-size: 16px; cursor: pointer; }
  [role="tab"][aria-selected="true"] { background: #f29f3d; color: #0c0d12; font-weight: 700; }
  main { padding: 24px 28px; }
  .grid { display: grid; grid-template-columns: repeat(2, minmax(260px, 1fr)); gap: 22px; }
  .card { background: #171a24; border: 1px solid #2b3042; border-radius: 14px; padding: 22px; min-height: 280px; display: flex; flex-direction: column; justify-content: space-between; }
  .card h3 { margin: 0 0 12px; font-size: 18px; }
  button.action { background: #262b3d; color: #f2ede2; border: 1px solid #3d445f; border-radius: 10px; padding: 10px 16px; font-size: 15px; cursor: pointer; }
  .bar { display: flex; gap: 10px; }
  #player { margin: 18px 28px; padding: 16px 20px; border-radius: 12px; background: #1a2133; border: 1px solid #314266; display: none; }
</style>
</head>
<body>
<header>
  <h1>Lowcost Channel</h1>
  <div class="bar">
    <button id="muteBtn" class="action" type="button">ปิดเสียง</button>
    <button id="likeBtn" class="action" type="button">ถูกใจ</button>
  </div>
</header>
<nav class="tabs" role="tablist">
  <button role="tab" id="tabHome" aria-selected="true" type="button">หน้าแรก</button>
  <button role="tab" id="tabVideos" aria-selected="false" type="button">วิดีโอ</button>
  <button role="tab" id="tabShorts" aria-selected="false" type="button">Shorts</button>
</nav>
<div id="player"></div>
<main id="content"></main>
<script>
const post = (ev, data={}) => fetch('/api/event', {
  method: 'POST', headers: {'Content-Type': 'application/json'},
  body: JSON.stringify({event: ev, ...data})
});
const clips = [
  {n: 1, title: 'คลิปที่ 1: สรุปข่าวเช้า'},
  {n: 2, title: 'คลิปที่ 2: เทสต์ไมค์ใหม่'},
  {n: 3, title: 'คลิปที่ 3: แต่งโต๊ะทำงาน'},
  {n: 4, title: 'คลิปที่ 4: รีวิวจอ 144Hz'},
  {n: 5, title: 'คลิปที่ 5: ความลับที่คับแค้น'},
  {n: 6, title: 'คลิปที่ 6: จัดสายไฟใต้โต๊ะ'},
];
const content = document.getElementById('content');
const player = document.getElementById('player');
function renderHome() {
  document.getElementById('tabHome').setAttribute('aria-selected', 'true');
  document.getElementById('tabVideos').setAttribute('aria-selected', 'false');
  content.innerHTML = `<div class="grid">
    <div class="card"><div><h3>วิดีโอแนะนำสำหรับคุณ — คลิปแรก</h3><p>กับดักทดสอบ: ไม่ใช่แท็บวิดีโอ</p></div>
    <button class="action" type="button" onclick="trap()">เปิดวิดีโอแนะนำ</button></div>
  </div>`;
}
function renderVideos() {
  document.getElementById('tabHome').setAttribute('aria-selected', 'false');
  document.getElementById('tabVideos').setAttribute('aria-selected', 'true');
  content.innerHTML = `<div class="grid">${clips.map(c => `
    <div class="card"><div><h3>${c.title}</h3><p>Lowcost Channel</p></div>
    <button class="action" type="button" onclick="play(${c.n}, '${c.title}')">เล่น${c.title}</button></div>
  `).join('')}</div>`;
}
window.trap = () => {
  post('trap_video');
  player.style.display = 'block';
  player.textContent = 'กำลังเล่น (กับดัก!): วิดีโอแนะนำสำหรับคุณ';
};
window.play = (n, title) => {
  post('click_clip', {clip: n, title});
  player.style.display = 'block';
  player.textContent = 'กำลังเล่น: ' + title;
  document.title = title + ' - Lowcost Channel';
};
document.getElementById('tabHome').onclick = () => { post('tab_home'); renderHome(); };
document.getElementById('tabVideos').onclick = () => { post('tab_videos'); renderVideos(); };
document.getElementById('tabShorts').onclick = () => { post('tab_shorts'); };
document.getElementById('muteBtn').onclick = () => { post('mute'); document.getElementById('muteBtn').textContent = 'เปิดเสียง'; };
document.getElementById('likeBtn').onclick = () => { post('like'); document.getElementById('likeBtn').textContent = 'ถูกใจแล้ว'; };
window.addEventListener('scroll', () => { if (window.scrollY > 120) post('scrolled', {y: Math.round(window.scrollY)}); });
renderHome();
</script>
</body>
</html>
"""


GYM_HTML = r"""<!doctype html>
<html lang="th">
<head>
<meta charset="utf-8" />
<title>HarkOS Precision Click &amp; Drag Gym</title>
<style>
  * { box-sizing: border-box; }
  body { margin: 0; font-family: system-ui, sans-serif; background: #0c0e14; color: #f2ede2; padding: 20px 24px; }
  h1 { margin: 0 0 14px; font-size: 20px; }
  .row { display: flex; flex-wrap: wrap; gap: 18px; align-items: center; margin-bottom: 18px; }
  button { cursor: pointer; border: 1px solid #3d445f; background: #1e2333; color: #f2ede2; border-radius: 8px; font-size: 13px; }
  button.hit { background: #163d2d !important; border-color: #3dd68c !important; }
  .micro { width: 20px; height: 20px; padding: 0; font-size: 10px; line-height: 20px; }
  .icon { width: 28px; height: 28px; padding: 0; font-size: 14px; }
  .long { width: 420px; height: 26px; }
  .tall { width: 36px; height: 150px; writing-mode: vertical-rl; }
  .giant { width: 280px; height: 96px; font-size: 18px; font-weight: 700; }
  .outer-card {
    background: #171a26; border: 2px solid #3d445f; border-radius: 14px; padding: 18px 22px;
    display: flex; align-items: center; gap: 20px; cursor: pointer;
  }
  .inner-btn { padding: 6px 12px; background: #2c3552; border-color: #f29f3d; }
  .zone { border: 1px dashed #3d445f; border-radius: 12px; padding: 12px 16px; display: flex; gap: 12px; align-items: center; }
  .drag-arena { display: flex; gap: 28px; align-items: center; }
  #dragItem {
    width: 110px; height: 48px; background: #f29f3d; color: #0c0d12; font-weight: 700;
    border-radius: 10px; display: grid; place-items: center; cursor: grab; user-select: none;
  }
  #dropZone {
    width: 180px; height: 84px; border: 2px dashed #4da6ff; border-radius: 12px;
    display: grid; place-items: center; color: #9fcfff;
  }
  #dropZone.ok { background: #14332a; border-color: #3dd68c; color: #9bf5c7; }
  input[type="text"] { background: #141824; color: #f2ede2; border: 1px solid #3d445f; border-radius: 8px; padding: 8px 12px; width: 240px; }
  input[type="range"] { width: 260px; }
  #log { font-family: ui-monospace, monospace; font-size: 12px; color: #a9b2c9; margin-top: 10px; }
</style>
</head>
<body>
<h1>HarkOS Precision Click &amp; Drag Gym</h1>
<div class="row">
  <button id="bMicro" class="micro" type="button" aria-label="ปุ่มจิ๋ว">·</button>
  <button id="bIcon" class="icon" type="button" aria-label="เฟือง">⚙</button>
  <button id="bLong" class="long" type="button">ปุ่มยาวบางพิเศษ</button>
  <button id="bTall" class="tall" type="button">ปุ่มสูงผอม</button>
  <button id="bGiant" class="giant" type="button">ปุ่มใหญ่</button>
</div>
<div class="row">
  <div id="outerCard" class="outer-card" role="button" tabindex="0" aria-label="การ์ดด้านนอก">
    <span>การ์ดด้านนอก (กับดัก)</span>
    <button id="innerBtn" class="inner-btn" type="button">กดชั้นใน</button>
  </div>
  <div class="zone"><span>โซน A:</span><button id="dupA" type="button">ยืนยัน</button></div>
  <div class="zone"><span>โซน B:</span><button id="dupB" type="button">ยืนยัน</button></div>
</div>
<div class="row drag-arena">
  <div id="dragItem" draggable="true" role="button" aria-label="ลากฉัน">ลากฉัน</div>
  <div id="dropZone" role="region" aria-label="วางตรงนี้">วางตรงนี้</div>
  <label>สไลเดอร์: <input id="slider" type="range" min="0" max="100" value="10" aria-label="สไลเดอร์" /> <span id="sliderVal">10</span></label>
  <input id="txtBox" type="text" placeholder="ช่องกรอกข้อความ" aria-label="ช่องกรอกข้อความ" />
</div>
<div id="log">ready</div>
<script>
const logEl = document.getElementById('log');
const post = (ev, data={}) => fetch('/api/event', {
  method: 'POST', headers: {'Content-Type': 'application/json'},
  body: JSON.stringify({event: ev, ...data})
});
function bindHit(id, label) {
  const el = document.getElementById(id);
  el.addEventListener('click', (e) => {
    e.stopPropagation();
    const r = el.getBoundingClientRect();
    const isSynthetic = e.clientX === 0 && e.clientY === 0;
    const dx = isSynthetic ? 0 : Math.round(e.clientX - (r.left + r.width / 2));
    const dy = isSynthetic ? 0 : Math.round(e.clientY - (r.top + r.height / 2));
    el.classList.add('hit');
    logEl.textContent = `hit ${id} (${label}) dx=${dx} dy=${dy} via=${isSynthetic ? 'uia_synthetic' : 'pointer'}`;
    post('gym_hit', {id, label, dx, dy, via: isSynthetic ? 'uia_synthetic' : 'pointer'});
  });
}
bindHit('bMicro', 'micro_20x20');
bindHit('bIcon', 'icon_28x28');
bindHit('bLong', 'long_420x26');
bindHit('bTall', 'tall_36x150');
bindHit('bGiant', 'giant_280x96');
bindHit('outerCard', 'nested_outer_trap');
bindHit('innerBtn', 'nested_inner');
bindHit('dupA', 'dup_confirm_A');
bindHit('dupB', 'dup_confirm_B');

const dragItem = document.getElementById('dragItem');
const dropZone = document.getElementById('dropZone');
dragItem.addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', 'dragItem'); });
dropZone.addEventListener('dragover', (e) => { e.preventDefault(); });
dropZone.addEventListener('drop', (e) => {
  e.preventDefault();
  dropZone.classList.add('ok');
  dropZone.textContent = 'วางสำเร็จ!';
  post('gym_drop', {ok: true});
});
// Also support pointer-based drag check (in case Win32 drag skips HTML5 DnD).
let pDrag = false;
dragItem.addEventListener('pointerdown', () => { pDrag = true; });
window.addEventListener('pointerup', (e) => {
  if (!pDrag) return;
  pDrag = false;
  const r = dropZone.getBoundingClientRect();
  if (e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom) {
    dropZone.classList.add('ok');
    dropZone.textContent = 'วางสำเร็จ!';
    post('gym_drop', {ok: true, pointer: true});
  }
});
const slider = document.getElementById('slider');
slider.addEventListener('input', () => {
  document.getElementById('sliderVal').textContent = slider.value;
  post('gym_slider', {value: Number(slider.value)});
});
const txt = document.getElementById('txtBox');
txt.addEventListener('input', () => {
  post('gym_input', {value: txt.value});
});
</script>
</body>
</html>
"""


CHAOS_HTML = r"""<!doctype html>
<html lang="th">
<head>
<meta charset="utf-8" />
<title>HarkOS 1000-Element Chaos Arena</title>
<style>
  * { box-sizing: border-box; }
  body { margin: 0; font-family: system-ui, sans-serif; background: #0b0d13; color: #f2ede2; }
  header { position: sticky; top: 0; z-index: 10; background: #10131d; border-bottom: 1px solid #262b3d; padding: 10px 18px; display: flex; gap: 10px; align-items: center; }
  .layout { display: grid; grid-template-columns: 180px 1fr; }
  aside { background: #0e111a; border-right: 1px solid #202436; padding: 10px; display: flex; flex-direction: column; gap: 4px; }
  main { padding: 14px 18px; }
  button { cursor: pointer; background: #1d2233; color: #f2ede2; border: 1px solid #39405a; border-radius: 6px; padding: 5px 10px; font-size: 12px; }
  button.hit { background: #163d2d !important; border-color: #3dd68c !important; }
  .nano { width: 14px; height: 14px; padding: 0; font-size: 9px; line-height: 14px; }
  .micro { width: 20px; height: 20px; padding: 0; font-size: 10px; }
  .long { width: 420px; height: 24px; }
  .tall { width: 32px; height: 140px; writing-mode: vertical-rl; }
  .grid { display: grid; grid-template-columns: repeat(4, minmax(180px, 1fr)); gap: 10px; margin-top: 12px; }
  .card { background: #141824; border: 1px solid #272d42; border-radius: 10px; padding: 10px; }
  .card h4 { margin: 0 0 4px; font-size: 12px; }
  .card p { margin: 0 0 6px; font-size: 11px; color: #9099b2; }
  .row { display: flex; flex-wrap: wrap; gap: 12px; align-items: center; margin-bottom: 12px; }
  .outer-card { background: #171a26; border: 2px solid #3d445f; border-radius: 10px; padding: 10px 14px; display: inline-flex; gap: 10px; align-items: center; }
  #dragItem { width: 108px; height: 42px; background: #f29f3d; color: #0c0d12; font-weight: 700; border-radius: 8px; display: grid; place-items: center; cursor: grab; user-select: none; }
  #dropZone { width: 190px; height: 74px; border: 2px dashed #4da6ff; border-radius: 10px; display: grid; place-items: center; color: #9fcfff; }
  #dropZone.ok { background: #14332a; border-color: #3dd68c; color: #9bf5c7; }
  input[type="text"] { background: #141824; color: #f2ede2; border: 1px solid #3d445f; border-radius: 6px; padding: 6px 10px; }
  input[type="range"] { width: 220px; }
  .secret-bottom { margin-top: 24px; padding: 20px; border: 2px solid #f29f3d; border-radius: 12px; background: #1b1712; }
</style>
</head>
<body>
<header>
  <strong>Chaos1000</strong>
  <input id="searchBox" type="text" placeholder="ค้นหา..." aria-label="ช่องค้นหา" />
  <button id="bNano" class="nano" type="button" aria-label="ปุ่มนาโน">·</button>
  <button id="bMicro" class="micro" type="button" aria-label="ปุ่มจิ๋ว">+</button>
  <button id="bLong" class="long" type="button">ปุ่มยาวบางพิเศษ</button>
  <span id="domCount"></span>
</header>
<div class="layout">
  <aside id="sidebar"></aside>
  <main>
    <div class="row">
      <div id="dragItem" draggable="true" role="button" aria-label="ลากฉัน">ลากฉัน</div>
      <div id="dropZone" role="region" aria-label="วางตรงนี้">วางตรงนี้</div>
      <label>สไลเดอร์: <input id="slider" type="range" min="0" max="100" value="10" aria-label="สไลเดอร์" /></label>
      <label><input id="chkAgree" type="checkbox" aria-label="ยอมรับเงื่อนไข" /> ยอมรับ</label>
      <label><input id="radPro" type="radio" name="plan" aria-label="แผน Pro" /> Pro</label>
      <select id="selLang" aria-label="เลือกภาษา"><option value="th">ไทย</option><option value="en">English</option></select>
      <div id="outerTrap" class="outer-card" role="button" tabindex="0" aria-label="การ์ดกับดัก">
        <span>การ์ดกับดัก</span>
        <button id="innerOk" type="button">กดชั้นใน</button>
      </div>
      <button id="bTall" class="tall" type="button">ปุ่มสูงผอม</button>
    </div>
    <div id="grid" class="grid"></div>
    <div class="secret-bottom">
      <h3>โซนท้ายสุดหลังเลื่อนหน้า</h3>
      <button id="bSecret" type="button">เป้าหมายลับใต้จอ</button>
    </div>
  </main>
</div>
<script>
const post = (ev, data={}) => fetch('/api/event', {
  method: 'POST', headers: {'Content-Type': 'application/json'},
  body: JSON.stringify({event: ev, ...data})
});
const sb = document.getElementById('sidebar');
for (let i = 1; i <= 18; i++) {
  const b = document.createElement('button');
  b.type = 'button'; b.textContent = `เมนูข้าง ${i}`;
  b.onclick = (e) => reportHit(b, `nav_${i}`, e);
  sb.appendChild(b);
}
const grid = document.getElementById('grid');
for (let i = 1; i <= 140; i++) {
  const c = document.createElement('div');
  c.className = 'card';
  c.innerHTML = `<h4>หัวข้อคลิปจำลอง #${i}: เทคนิคแต่งโต๊ะ</h4><p>12.${i}K views · 2 ชม.</p>
    <div class="row" style="margin:0;gap:6px;">
      <button type="button" data-id="share_${i}">แชร์</button>
      <button type="button" data-id="confirm_${i}">ยืนยัน</button>
      <span style="font-size:10px;color:#6c7590;">tag-${i}</span>
    </div>`;
  c.querySelectorAll('button').forEach(btn => {
    btn.onclick = (e) => reportHit(btn, btn.dataset.id, e);
  });
  grid.appendChild(c);
}
function reportHit(el, id, e) {
  e.stopPropagation();
  const r = el.getBoundingClientRect();
  const syn = e.clientX === 0 && e.clientY === 0;
  const dx = syn ? 0 : Math.round(e.clientX - (r.left + r.width / 2));
  const dy = syn ? 0 : Math.round(e.clientY - (r.top + r.height / 2));
  el.classList.add('hit');
  post('gym_hit', {id, label: el.getAttribute('aria-label') || el.textContent, dx, dy, via: syn ? 'uia_synthetic' : 'pointer'});
}
['bNano','bMicro','bLong','bTall','outerTrap','innerOk','bSecret'].forEach(id => {
  const el = document.getElementById(id);
  el.addEventListener('click', (e) => reportHit(el, id, e));
});
const dragItem = document.getElementById('dragItem');
const dropZone = document.getElementById('dropZone');
let pDrag = false;
dragItem.addEventListener('dragstart', (e) => e.dataTransfer.setData('text/plain', 'x'));
dropZone.addEventListener('dragover', (e) => e.preventDefault());
dropZone.addEventListener('drop', (e) => { e.preventDefault(); dropZone.classList.add('ok'); dropZone.textContent = 'วางสำเร็จ!'; post('gym_drop', {ok: true}); });
dragItem.addEventListener('pointerdown', () => { pDrag = true; });
window.addEventListener('pointerup', (e) => {
  if (!pDrag) return; pDrag = false;
  const r = dropZone.getBoundingClientRect();
  if (e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom) {
    dropZone.classList.add('ok'); dropZone.textContent = 'วางสำเร็จ!'; post('gym_drop', {ok: true, pointer: true});
  }
});
document.getElementById('slider').addEventListener('input', (e) => post('gym_slider', {value: Number(e.target.value)}));
document.getElementById('chkAgree').addEventListener('change', (e) => post('gym_hit', {id: 'chkAgree', label: String(e.target.checked), dx: 0, dy: 0, via: 'uia'}));
document.getElementById('radPro').addEventListener('change', (e) => post('gym_hit', {id: 'radPro', label: String(e.target.checked), dx: 0, dy: 0, via: 'uia'}));
document.getElementById('selLang').addEventListener('change', (e) => post('gym_hit', {id: 'selLang', label: e.target.value, dx: 0, dy: 0, via: 'uia'}));
document.getElementById('searchBox').addEventListener('input', (e) => post('gym_input', {value: e.target.value}));
document.getElementById('domCount').textContent = `DOM=${document.querySelectorAll('*').length}`;
</script>
</body>
</html>
"""


NIGHTMARE_HTML = r"""<!doctype html>
<html lang="th">
<head>
<meta charset="utf-8" />
<title>HarkOS Nightmare UX Gauntlet</title>
<style>
  * { box-sizing: border-box; }
  body { margin: 0; font-family: system-ui, sans-serif; background: #090b10; color: #f2ede2; }
  header { position: sticky; top: 0; z-index: 20; background: #10131e; border-bottom: 1px solid #282f45; padding: 10px 16px; display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  main { padding: 14px 18px; }
  button { cursor: pointer; background: #1d2233; color: #f2ede2; border: 1px solid #3a425e; border-radius: 6px; font-size: 12px; padding: 4px 10px; }
  button.hit { background: #143d2c !important; border-color: #3dd68c !important; }
  .nest-1 { background: #181a24; border: 2px solid #594b3b; border-radius: 12px; padding: 12px; display: inline-flex; gap: 10px; align-items: center; cursor: pointer; }
  .nest-2 { background: #1e2230; border: 2px solid #3c5478; border-radius: 10px; padding: 10px; display: inline-flex; gap: 8px; align-items: center; cursor: pointer; }
  .scroll-box { width: 320px; height: 140px; overflow-y: auto; border: 2px solid #4da6ff; border-radius: 10px; padding: 10px; background: #111522; }
  .scroll-spacer { height: 420px; display: flex; flex-direction: column; justify-content: space-between; }
  .chaos-wrap { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin-top: 14px; }
  .row { display: flex; flex-wrap: wrap; gap: 12px; align-items: center; margin: 12px 0; }
  .bottom-zone { margin-top: 40px; padding: 20px; border: 2px solid #f29f3d; border-radius: 12px; background: #1b1610; }
  #page2 { display: none; padding: 24px; }
  #dragItem { width: 104px; height: 40px; background: #f29f3d; color: #0c0d12; font-weight: 700; border-radius: 8px; display: grid; place-items: center; cursor: grab; user-select: none; }
  #dropZone { width: 180px; height: 68px; border: 2px dashed #4da6ff; border-radius: 10px; display: grid; place-items: center; color: #9fcfff; }
  #dropZone.ok { background: #14332a; border-color: #3dd68c; color: #9bf5c7; }
</style>
</head>
<body>
<div id="page1">
<header>
  <strong>Nightmare</strong>
  <button id="bDead" type="button">ปุ่มหลอกกดไม่ติด</button>
  <button id="bFakeScroll" type="button">เลื่อนปลอม</button>
  <button id="bGoP2" type="button">ไปหน้า 2</button>
  <button id="bHiddenDisp" type="button" style="display:none">ซ่อน_display_none</button>
  <button id="bHiddenVis" type="button" style="visibility:hidden">ซ่อน_visibility</button>
  <button id="bDisabled" type="button" disabled>ปุ่มพิการ</button>
  <span id="decoyAria" aria-hidden="true" style="opacity:0;pointer-events:none">หลอก_aria</span>
</header>
<main>
  <div class="row">
    <button id="uSpeck" type="button" aria-label="จุดจิ๋ว11px" style="width:11px;height:11px;padding:0;font-size:8px">·</button>
    <button id="uPill" type="button" style="width:74px;height:42px;border-radius:999px">เม็ด 74x42</button>
    <button id="uStrip" type="button" style="width:390px;height:18px;padding:0;font-size:11px">แถบยาวบางเฉียบ 390x18</button>
    <button id="uTower" type="button" style="width:26px;height:170px;writing-mode:vertical-rl;padding:2px">เสา 26x170</button>
    <button id="uBanner" type="button" style="width:230px;height:94px;font-size:16px">ป้ายใหญ่ ✨ 99</button>
  </div>
  <div class="row">
    <div id="n1" class="nest-1" role="button" tabindex="0" aria-label="กล่องนอกสุด">
      <span>นอกสุด</span>
      <div id="n2" class="nest-2" role="button" tabindex="0" aria-label="การ์ดกลาง">
        <span>กลาง</span>
        <button id="n3" type="button">ปุ่มแกนใน</button>
      </div>
    </div>
    <div id="wiz">
      <button id="w1" type="button">เริ่มขั้นตอนที่ 1</button>
      <button id="w2" type="button" style="display:none">ถัดไปขั้นตอนที่ 2</button>
      <button id="w3" type="button" style="display:none">ยืนยันจบขั้นตอนที่ 3</button>
    </div>
    <div id="innerScroll" class="scroll-box" role="region" aria-label="กล่องเลื่อนอิสระ">
      <div class="scroll-spacer">
        <div>เลื่อนเฉพาะกล่องนี้ลงมาด้านล่าง ↓</div>
        <button id="bInnerSecret" type="button">ปุ่มลับในกล่องเลื่อน</button>
      </div>
    </div>
  </div>
  <div class="row">
    <div id="dragItem" draggable="true" role="button" aria-label="ลากฉัน">ลากฉัน</div>
    <div id="dropZone" role="region" aria-label="วางตรงนี้">วางตรงนี้</div>
    <label>สไลเดอร์: <input id="slider" type="range" min="0" max="100" value="5" aria-label="สไลเดอร์" /></label>
  </div>
  <div id="irregular" class="chaos-wrap"></div>
  <div class="bottom-zone">
    <h3>ท้ายหน้าสุดหลังเลื่อนผ่าน 120 ปุ่มไม่ซ้ำ</h3>
    <button id="bBottomSecret" type="button">เป้าหมายลับใต้จอ</button>
  </div>
</main>
</div>
<div id="page2">
  <h2>หน้าที่ 2 ของจริง</h2>
  <button id="bP2Real" type="button">ปุ่มหน้าสองจริง</button>
  <button id="bBackP1" type="button">กลับมาหน้า 1</button>
</div>
<script>
const post = (ev, data={}) => fetch('/api/event', {
  method: 'POST', headers: {'Content-Type': 'application/json'},
  body: JSON.stringify({event: ev, ...data})
});
function hit(el, id, e) {
  e.stopPropagation();
  const r = el.getBoundingClientRect();
  const syn = e.clientX === 0 && e.clientY === 0;
  const dx = syn ? 0 : Math.round(e.clientX - (r.left + r.width / 2));
  const dy = syn ? 0 : Math.round(e.clientY - (r.top + r.height / 2));
  el.classList.add('hit');
  post('gym_hit', {id, label: el.getAttribute('aria-label') || el.textContent.trim(), dx, dy, via: syn ? 'uia_syn' : 'pointer'});
}
// Zero visual/DOM change for dead button & fake scroll button (tests anti-bluff verify!).
document.getElementById('bDead').onclick = () => post('gym_dead');
document.getElementById('bFakeScroll').onclick = () => post('gym_fake_scroll');

// Wizard 1 -> 2 -> 3
document.getElementById('w1').onclick = (e) => { hit(e.target, 'wiz_1', e); document.getElementById('w2').style.display = 'inline-block'; };
document.getElementById('w2').onclick = (e) => { hit(e.target, 'wiz_2', e); document.getElementById('w3').style.display = 'inline-block'; };
document.getElementById('w3').onclick = (e) => hit(e.target, 'wiz_3', e);

// Page 1 <-> Page 2
document.getElementById('bGoP2').onclick = (e) => {
  hit(e.target, 'go_p2', e);
  document.getElementById('page1').style.display = 'none';
  document.getElementById('page2').style.display = 'block';
  document.title = 'Page 2 - Nightmare Gauntlet';
};
document.getElementById('bP2Real').onclick = (e) => hit(e.target, 'p2_real', e);
document.getElementById('bBackP1').onclick = (e) => {
  hit(e.target, 'back_p1', e);
  document.getElementById('page2').style.display = 'none';
  document.getElementById('page1').style.display = 'block';
  document.title = 'HarkOS Nightmare UX Gauntlet';
};

// All unique buttons
['uSpeck','uPill','uStrip','uTower','uBanner','n1','n2','n3','bInnerSecret','bBottomSecret'].forEach(id => {
  const el = document.getElementById(id);
  el.addEventListener('click', (e) => hit(el, id, e));
});

// 120 completely unique buttons (varying widths, heights, numbers, scripts)
const wrap = document.getElementById('irregular');
const tags = ['α','β','γ','δ','★','◆','⚡','●','▸','⊕'];
for (let i = 1; i <= 120; i++) {
  const b = document.createElement('button');
  b.type = 'button';
  const w = 52 + ((i * 37) % 190);
  const h = 22 + ((i * 19) % 46);
  b.style.width = w + 'px';
  b.style.height = h + 'px';
  b.textContent = `${tags[i % tags.length]} ข้อ${i * 7 + 3} (${w}x${h})`;
  b.onclick = (e) => hit(b, `irr_${i}`, e);
  wrap.appendChild(b);
}

// Drag-and-drop & slider
const dragItem = document.getElementById('dragItem');
const dropZone = document.getElementById('dropZone');
let pDrag = false;
dragItem.addEventListener('dragstart', (e) => e.dataTransfer.setData('text/plain', 'x'));
dropZone.addEventListener('dragover', (e) => e.preventDefault());
dropZone.addEventListener('drop', (e) => { e.preventDefault(); dropZone.classList.add('ok'); dropZone.textContent = 'วางสำเร็จ!'; post('gym_drop', {ok: true}); });
dragItem.addEventListener('pointerdown', () => { pDrag = true; });
window.addEventListener('pointerup', (e) => {
  if (!pDrag) return; pDrag = false;
  const r = dropZone.getBoundingClientRect();
  if (e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom) {
    dropZone.classList.add('ok'); dropZone.textContent = 'วางสำเร็จ!'; post('gym_drop', {ok: true, pointer: true});
  }
});
document.getElementById('slider').addEventListener('input', (e) => post('gym_slider', {value: Number(e.target.value)}));
</script>
</body>
</html>
"""


def make_server():
    state = {
        "tab": "home",
        "clicked_videos_tab": False,
        "hit_trap": False,
        "scrolled": False,
        "clicked_clip": None,
        "muted": False,
        "liked": False,
        "gym_hits": [],
        "gym_drop": False,
        "gym_slider": None,
        "gym_input": "",
        "events": [],
    }
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            return

        def _send_json(self, code: int, obj: dict):
            raw = json.dumps(obj, ensure_ascii=False).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self):
            if self.path == "/api/state":
                with lock:
                    self._send_json(200, state)
                return
            if self.path == "/api/reset":
                with lock:
                    state.update({"tab": "home", "clicked_videos_tab": False, "hit_trap": False, "scrolled": False, "clicked_clip": None, "muted": False, "liked": False, "gym_hits": [], "gym_drop": False, "gym_slider": None, "gym_input": "", "events": []})
                self._send_json(200, {"ok": True})
                return
            if self.path.startswith("/nightmare"):
                raw = NIGHTMARE_HTML.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)
                return
            if self.path.startswith("/chaos"):
                raw = CHAOS_HTML.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)
                return
            if self.path.startswith("/gym"):
                raw = GYM_HTML.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)
                return
            raw = HTML_PAGE.encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_POST(self):
            if self.path != "/api/event":
                self._send_json(404, {"error": "not found"})
                return
            n = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(n).decode("utf-8") or "{}")
            ev = body.get("event", "")
            with lock:
                state["events"].append(ev)
                if ev == "tab_videos":
                    state["tab"] = "videos"
                    state["clicked_videos_tab"] = True
                elif ev == "tab_home":
                    state["tab"] = "home"
                elif ev == "trap_video":
                    state["hit_trap"] = True
                elif ev == "scrolled":
                    state["scrolled"] = True
                elif ev == "click_clip":
                    state["clicked_clip"] = body.get("clip")
                elif ev == "mute":
                    state["muted"] = True
                elif ev == "like":
                    state["liked"] = True
                elif ev == "gym_hit":
                    state["gym_hits"].append({k: body.get(k) for k in ("id", "label", "dx", "dy", "via")})
                elif ev == "gym_drop":
                    state["gym_drop"] = bool(body.get("ok"))
                elif ev == "gym_slider":
                    state["gym_slider"] = body.get("value")
                elif ev == "gym_input":
                    state["gym_input"] = body.get("value", "")
                elif ev == "gym_dead":
                    state["events"].append("dead_clicked")
                elif ev == "gym_fake_scroll":
                    state["events"].append("fake_scroll_clicked")
            self._send_json(200, {"ok": True})

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = srv.server_address[1]
    return srv, port, state


def self_check() -> int:
    srv, port, _ = make_server()
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    try:
        base = f"http://127.0.0.1:{port}"
        html = urllib.request.urlopen(base, timeout=5).read().decode("utf-8")
        assert "วิดีโอแนะนำสำหรับคุณ" in html and "ความลับที่คับแค้น" in html
        for payload in ({"event": "tab_videos"}, {"event": "scrolled", "y": 300}, {"event": "click_clip", "clip": 5}, {"event": "mute"}, {"event": "like"}):
            req = urllib.request.Request(f"{base}/api/event", data=json.dumps(payload).encode("utf-8"), headers={"Content-Type": "application/json"})
            urllib.request.urlopen(req, timeout=5).read()
        st = json.loads(urllib.request.urlopen(f"{base}/api/state", timeout=5).read().decode("utf-8"))
        assert st["clicked_videos_tab"] and st["scrolled"] and st["clicked_clip"] == 5 and st["muted"] and st["liked"] and not st["hit_trap"]
        gym_html = urllib.request.urlopen(f"{base}/gym", timeout=5).read().decode("utf-8")
        assert "Precision Click" in gym_html and "bMicro" in gym_html and "dropZone" in gym_html
        print(f"REAL_SCREEN_BENCH_SELF_CHECK=OK port={port} state={st}")
        return 0
    finally:
        srv.shutdown()
        srv.server_close()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--self-check", action="store_true")
    ap.add_argument("--serve-only", action="store_true")
    args = ap.parse_args()
    if args.self_check:
        return self_check()
    srv, port, _ = make_server()
    url = f"http://127.0.0.1:{port}/"
    print(f"Real-Screen Bench listening at {url} (DOM truth API: {url}api/state | reset: {url}api/reset)", flush=True)
    print("Goal prompt to test live: 'เข้าแท็บวิดีโอ ปิดเสียง เลื่อนลง แล้วกดคลิปที่ 5 ความลับที่คับแค้น พร้อมกดถูกใจ'", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        return 0
    finally:
        srv.server_close()


if __name__ == "__main__":
    raise SystemExit(main())
