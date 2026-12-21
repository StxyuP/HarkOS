const canvas = document.getElementById('fxCanvas');
const ctx = canvas.getContext('2d', { alpha: true });
const pointer = document.getElementById('ghostPointer');
const arrow = document.getElementById('pointerArrow');
const shape = document.getElementById('pointerShape');
const glow = document.getElementById('pointerGlow');
const badge = document.getElementById('ghostBadge');
const badgeText = document.getElementById('badgeText');

// Hotspot offset of the SVG arrow tip inside the 26x26 box
const TIP_X = 4.3;
const TIP_Y = 3.2;

let dpr = Math.min(window.devicePixelRatio || 1, 2);
function resize() {
  dpr = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = window.innerWidth * dpr;
  canvas.height = window.innerHeight * dpr;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
}
resize();
window.addEventListener('resize', resize);

let curX = window.innerWidth - 110;
let curY = window.innerHeight - 110;
let activeRgb = '242, 159, 61';
let rafId = 0;
let fadeTimer = 0;
let hideTimer = 0;
let clickTimer = 0;

// Active flight state + continuously decaying trail, concentric ripples & Guide-mode callout
let flight = null;
let guideCallout = null;
const trail = [];
const ripples = [];

function easeOutQuint(t) { return 1 - Math.pow(1 - t, 5); }
function bezier(p0, p1, p2, t) {
  const u = 1 - t;
  return u * u * p0 + 2 * u * t * p1 + t * t * p2;
}

function updateBadgePlacement(tx, ty) {
  badge.classList.toggle('flip-left', tx > window.innerWidth - 210);
  badge.classList.toggle('flip-top', ty > window.innerHeight - 72);
}

function spawnRipples(x, y, rgb, isClick) {
  const now = performance.now();
  ripples.push({ x, y, rgb, born: now, dur: isClick ? 540 : 480, maxR: isClick ? 34 : 24, width: 1.8 });
  if (isClick) {
    ripples.push({ x, y, rgb, born: now + 95, dur: 620, maxR: 48, width: 1.2 });
  }
}

function renderLoop(now) {
  rafId = 0;
  ctx.clearRect(0, 0, window.innerWidth, window.innerHeight);

  // 1. Advance active flight along quadratic Bezier
  if (flight) {
    const raw = Math.min(1, (now - flight.start) / flight.duration);
    const t = easeOutQuint(raw);
    const prevX = curX, prevY = curY;
    curX = bezier(flight.sx, flight.cx, flight.tx, t);
    curY = bezier(flight.sy, flight.cy, flight.ty, t);

    // Subtle aerodynamic tilt proportional to horizontal velocity
    const vx = curX - prevX;
    const tilt = Math.max(-10, Math.min(10, vx * 0.45)) * (1 - raw);
    pointer.style.transform = `translate3d(${(curX - TIP_X).toFixed(1)}px, ${(curY - TIP_Y).toFixed(1)}px, 0)`;
    arrow.style.transform = `rotate(${tilt.toFixed(1)}deg)`;

    trail.push({ x: curX, y: curY, born: now });
    if (trail.length > 36) trail.shift();

    if (raw >= 1) {
      const done = flight;
      flight = null;
      arrow.style.transform = '';
      spawnRipples(done.tx, done.ty, done.rgb, done.click);

      if (done.click) {
        pointer.classList.add('clicking');
        clickTimer = setTimeout(() => pointer.classList.remove('clicking'), 150);
      }

      const holdMs = done.durationMs || (done.click ? 1050 : 1550);
      fadeTimer = setTimeout(() => {
        pointer.classList.remove('visible');
        hideTimer = setTimeout(() => {
          guideCallout = null;
          window.__TAURI_INTERNALS__?.invoke('ghost_cursor_hide').catch(() => {});
        }, 260);
      }, holdMs);
    }
  }

  // 2. Render & evaporate comet trail smoothly (never freezes!)
  const TRAIL_LIFE = 340;
  while (trail.length && (now - trail[0].born) > TRAIL_LIFE) {
    trail.shift();
  }
  if (trail.length >= 2) {
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    for (let i = 1; i < trail.length; i++) {
      const a = trail[i - 1], b = trail[i];
      const age = 1 - Math.min(1, (now - b.born) / TRAIL_LIFE);
      const posRatio = i / trail.length;
      const alpha = age * age * posRatio * 0.58;
      if (alpha <= 0.008) continue;
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.strokeStyle = `rgba(${activeRgb}, ${alpha.toFixed(3)})`;
      ctx.lineWidth = Math.max(0.75, posRatio * age * 2.8);
      ctx.stroke();
    }
  }

  // 3. Render expanding concentric target ripples + center spark dot
  for (let i = ripples.length - 1; i >= 0; i--) {
    const r = ripples[i];
    if (now < r.born) continue;
    const p = (now - r.born) / r.dur;
    if (p >= 1) {
      ripples.splice(i, 1);
      continue;
    }
    const e = 1 - Math.pow(1 - p, 3);
    const radius = 5 + e * r.maxR;
    const alpha = (1 - p) * (1 - p) * 0.85;

    // Soft outer ring
    ctx.beginPath();
    ctx.arc(r.x, r.y, radius, 0, 6.283);
    ctx.strokeStyle = `rgba(${r.rgb}, ${alpha.toFixed(3)})`;
    ctx.lineWidth = r.width * (1 - p * 0.45);
    ctx.stroke();

    // Crisp target core dot on first wave
    if (r.width > 1.5 && p < 0.55) {
      const dotA = (1 - p / 0.55) * 0.9;
      ctx.beginPath();
      ctx.arc(r.x, r.y, 3.2 * (1 - p * 0.5), 0, 6.283);
      ctx.fillStyle = `rgba(${r.rgb}, ${dotA.toFixed(3)})`;
      ctx.fill();
    }
  }

  // 4. Render Guide-mode annotation (highlight box / breathing circle / callout arrow)
  if (guideCallout) {
    const g = guideCallout;
    const elapsed = now - g.born;
    if (elapsed >= g.life) {
      guideCallout = null;
    } else {
      const fadeIn = Math.min(1, elapsed / 220);
      const fadeOut = elapsed > g.life - 320 ? Math.max(0, (g.life - elapsed) / 320) : 1;
      const alpha = fadeIn * fadeOut;
      const pulse = 0.5 + 0.5 * Math.sin(elapsed * 0.008);

      ctx.save();
      if (g.shape === 'highlight') {
        const pad = 6;
        const rx = g.rect ? g.rect.left - pad : g.tx - 38;
        const ry = g.rect ? g.rect.top - pad : g.ty - 24;
        const rw = g.rect ? g.rect.width + pad * 2 : 76;
        const rh = g.rect ? g.rect.height + pad * 2 : 48;
        const rad = Math.min(10, rw / 4, rh / 4);

        ctx.beginPath();
        ctx.roundRect(rx, ry, rw, rh, rad);
        ctx.fillStyle = `rgba(${g.rgb}, ${(alpha * (0.10 + pulse * 0.08)).toFixed(3)})`;
        ctx.fill();
        ctx.strokeStyle = `rgba(${g.rgb}, ${(alpha * (0.72 + pulse * 0.25)).toFixed(3)})`;
        ctx.lineWidth = 2.2;
        ctx.shadowColor = `rgba(${g.rgb}, 0.55)`;
        ctx.shadowBlur = 12;
        ctx.stroke();
      } else if (g.shape === 'circle') {
        const baseR = g.rect ? Math.max(g.rect.width, g.rect.height) / 2 + 10 : 34;
        const r = baseR + pulse * 4;
        ctx.beginPath();
        ctx.arc(g.tx, g.ty, r, 0, 6.283);
        ctx.fillStyle = `rgba(${g.rgb}, ${(alpha * 0.08).toFixed(3)})`;
        ctx.fill();
        ctx.strokeStyle = `rgba(${g.rgb}, ${(alpha * 0.90).toFixed(3)})`;
        ctx.lineWidth = 2.6;
        ctx.setLineDash([8, 5]);
        ctx.lineDashOffset = -elapsed * 0.03;
        ctx.shadowColor = `rgba(${g.rgb}, 0.55)`;
        ctx.shadowBlur = 10;
        ctx.stroke();
      } else if (g.shape === 'arrow') {
        const ax = g.tx - 72 - pulse * 6;
        const ay = g.ty - 52 - pulse * 6;
        const ex = g.tx - 10;
        const ey = g.ty - 8;
        ctx.beginPath();
        ctx.moveTo(ax, ay);
        ctx.quadraticCurveTo(ax + 34, ay - 6, ex, ey);
        ctx.strokeStyle = `rgba(${g.rgb}, ${(alpha * 0.95).toFixed(3)})`;
        ctx.lineWidth = 3.2;
        ctx.lineCap = 'round';
        ctx.shadowColor = `rgba(${g.rgb}, 0.65)`;
        ctx.shadowBlur = 12;
        ctx.stroke();
        const ang = Math.atan2(ey - (ay - 6), ex - (ax + 34));
        ctx.beginPath();
        ctx.moveTo(ex, ey);
        ctx.lineTo(ex - 12 * Math.cos(ang - 0.45), ey - 12 * Math.sin(ang - 0.45));
        ctx.moveTo(ex, ey);
        ctx.lineTo(ex - 12 * Math.cos(ang + 0.45), ey - 12 * Math.sin(ang + 0.45));
        ctx.stroke();
      }
      ctx.restore();
    }
  }

  if (flight || trail.length > 0 || ripples.length > 0 || guideCallout) {
    rafId = requestAnimationFrame(renderLoop);
  }
}

function ensureLoop() {
  if (!rafId) rafId = requestAnimationFrame(renderLoop);
}

function showGhost({ x, y, label = 'Hark', mood = 'amber', click = false, shape: guideShape = 'point', rect = null, duration_ms = null, fromX, fromY }) {
  clearTimeout(fadeTimer);
  clearTimeout(hideTimer);
  clearTimeout(clickTimer);
  pointer.classList.remove('clicking');

  const isSky = mood === 'sky' || mood === 'working';
  const stroke = isSky ? '#4DA6FF' : '#F29F3D';
  const rgb = isSky ? '77, 166, 255' : '242, 159, 61';
  activeRgb = rgb;

  shape.setAttribute('stroke', stroke);
  glow.setAttribute('stroke', `rgba(${rgb}, 0.35)`);
  badgeText.textContent = label ? `Hark · ${label}` : 'Hark';
  badge.classList.toggle('sky', isSky);

  const sx = typeof fromX === 'number' ? fromX : curX;
  const sy = typeof fromY === 'number' ? fromY : curY;
  const nx = Number(x);
  const ny = Number(y);
  const tx = Number.isFinite(nx) ? nx : window.innerWidth / 2;
  const ty = Number.isFinite(ny) ? ny : window.innerHeight / 2;
  const dist = Math.hypot(tx - sx, ty - sy);

  // Distance-adaptive flight duration (220ms–480ms) & gentle organic arc
  const duration = Math.max(220, Math.min(480, 175 + dist * 0.24));
  const curve = Math.min(90, dist * 0.14);
  const cx = (sx + tx) / 2 + (ty >= sy ? 1 : -1) * curve * 0.45;
  const cy = (sy + ty) / 2 - curve;

  const parsedDur = (duration_ms !== null && duration_ms !== undefined && duration_ms !== '') ? Number(duration_ms) : NaN;
  const holdMs = (Number.isFinite(parsedDur) && parsedDur > 0) ? parsedDur : (click ? 1050 : (guideShape !== 'point' ? 3200 : 1550));
  guideCallout = (!click && guideShape && guideShape !== 'point')
    ? { shape: guideShape, tx, ty, rect, rgb, born: performance.now(), life: duration + holdMs + 260 }
    : null;

  updateBadgePlacement(tx, ty);
  pointer.classList.add('visible');

  flight = { sx, sy, cx, cy, tx, ty, rgb, click, durationMs: holdMs, start: performance.now(), duration };
  ensureLoop();
}

window.addEventListener('hark:ghost-cursor', (e) => {
  if (e.detail) showGhost(e.detail);
});
window.addEventListener('hark:ghost-hide', () => {
  clearTimeout(fadeTimer);
  clearTimeout(hideTimer);
  clearTimeout(clickTimer);
  flight = null;
  guideCallout = null;
  trail.length = 0;
  ripples.length = 0;
  if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
  pointer.classList.remove('visible', 'clicking');
  ctx.clearRect(0, 0, window.innerWidth, window.innerHeight);
});
