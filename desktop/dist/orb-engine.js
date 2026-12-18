// Zero-GC 3D Fibonacci Particle Solar Eclipse Orb renderer
window.createOrbEngine = function createOrbEngine(canvas, stage, shell) {
  const ctx = canvas.getContext('2d', { alpha: true });
  const SIZE = 132;
  const DPR = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = SIZE * DPR;
  canvas.height = SIZE * DPR;
  ctx.scale(DPR, DPR);
  const CX = SIZE / 2, CY = SIZE / 2;
  const N = 156;
  const px = new Float32Array(N), py = new Float32Array(N), pz = new Float32Array(N), pph = new Float32Array(N);
  const GOLDEN = Math.PI * (3 - Math.sqrt(5));
  for (let i = 0; i < N; i++) {
    const y = 1 - (i / (N - 1)) * 2;
    const r = Math.sqrt(Math.max(0, 1 - y * y));
    const a = GOLDEN * i;
    px[i] = Math.cos(a) * r;
    py[i] = y;
    pz[i] = Math.sin(a) * r;
    pph[i] = (i * 0.37) % 6.283;
  }

  const PALETTES = {
    idle:      { main: [242, 159, 61],  hi: [255, 218, 150], rim: [255, 118, 52]  },
    listening: { main: [255, 184, 77],  hi: [255, 236, 185], rim: [242, 130, 50]  },
    speaking:  { main: [242, 159, 61],  hi: [255, 240, 200], rim: [255, 145, 65]  },
    working:   { main: [77, 166, 255],  hi: [255, 214, 140], rim: [58, 130, 246]  },
    done:      { main: [61, 214, 140],  hi: [185, 255, 220], rim: [32, 185, 115]  },
    error:     { main: [241, 106, 106], hi: [255, 190, 190], rim: [215, 65, 65]   },
  };

  let mood = 'idle', hovered = false;
  let ptrX = 0, ptrY = 0, curX = 0, curY = 0;
  let shock = 0, lastFrame = 0, t = 0, rafId = 0, idleTimer = 0;

  function isActiveAnim() {
    return mood !== 'idle' || hovered || shock > 0.01 ||
      Math.abs(ptrX - curX) > 0.01 || Math.abs(ptrY - curY) > 0.01;
  }

  function scheduleNextFrame() {
    if (document.hidden) return;
    if (isActiveAnim()) {
      rafId = requestAnimationFrame(drawFrame);
    } else {
      idleTimer = setTimeout(() => {
        idleTimer = 0;
        if (!document.hidden) rafId = requestAnimationFrame(drawFrame);
      }, 72);
    }
  }

  function drawFrame(now) {
    rafId = 0;
    if (document.hidden) return;
    const dt = lastFrame ? Math.min(0.15, (now - lastFrame) / 1000) : 0.016;
    lastFrame = now;
    const speed = mood === 'working' ? 2.1 : (mood === 'listening' || mood === 'speaking' ? 1.55 : 0.55);
    t += dt * speed;
    curX += (ptrX - curX) * 0.14;
    curY += (ptrY - curY) * 0.14;
    if (shock > 0) shock = Math.max(0, shock - dt * 2.0);

    const pal = PALETTES[mood];
    ctx.clearRect(0, 0, SIZE, SIZE);

    const breathe = 1 + Math.sin(t * 1.9) * (mood === 'listening' || mood === 'speaking' ? 0.055 : 0.025);
    const R = 36 * breathe;
    const ox = CX + curX * 4, oy = CY + curY * 4;

    const aura = ctx.createRadialGradient(ox, oy, R * 0.65, ox, oy, R * 1.72);
    aura.addColorStop(0, `rgba(${pal.main[0]}, ${pal.main[1]}, ${pal.main[2]}, ${mood === 'listening' ? 0.34 : 0.22})`);
    aura.addColorStop(0.55, `rgba(${pal.rim[0]}, ${pal.rim[1]}, ${pal.rim[2]}, 0.09)`);
    aura.addColorStop(1, 'rgba(6, 8, 16, 0)');
    ctx.fillStyle = aura;
    ctx.beginPath(); ctx.arc(ox, oy, R * 1.72, 0, 6.283); ctx.fill();

    const coreGrad = ctx.createRadialGradient(ox - 8, oy - 10, 4, ox, oy, R);
    coreGrad.addColorStop(0, '#121728');
    coreGrad.addColorStop(0.84, '#060810');
    coreGrad.addColorStop(1, `rgba(${pal.main[0]}, ${pal.main[1]}, ${pal.main[2]}, 0.62)`);
    ctx.fillStyle = coreGrad;
    ctx.beginPath(); ctx.arc(ox, oy, R, 0, 6.283); ctx.fill();

    const ry = t * 0.55, rx = Math.sin(t * 0.32) * 0.35;
    const cry = Math.cos(ry), sry = Math.sin(ry);
    const crx = Math.cos(rx), srx = Math.sin(rx);
    for (let i = 0; i < N; i++) {
      const x0 = px[i], y0 = py[i], z0 = pz[i];
      const x1 = x0 * cry + z0 * sry;
      const z1 = -x0 * sry + z0 * cry;
      const y2 = y0 * crx - z1 * srx;
      const z2 = y0 * srx + z1 * crx;
      const pulse = 1 + Math.sin(t * 2.4 + pph[i]) * (mood === 'working' ? 0.14 : 0.07);
      const rad = R * 1.18 * pulse;
      const depth = (z2 + 1) * 0.5;
      const sz = 0.75 + depth * 1.35;
      const alpha = 0.16 + depth * 0.72;
      const c = depth > 0.7 ? pal.hi : pal.main;
      ctx.fillStyle = `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${alpha.toFixed(2)})`;
      ctx.beginPath();
      ctx.arc(ox + x1 * rad, oy + y2 * rad, sz, 0, 6.283);
      ctx.fill();
    }

    if (shock > 0.01) {
      const sr = R + (1 - shock) * 28;
      ctx.strokeStyle = `rgba(${pal.hi[0]}, ${pal.hi[1]}, ${pal.hi[2]}, ${(shock * 0.65).toFixed(2)})`;
      ctx.lineWidth = 1.6;
      ctx.beginPath(); ctx.arc(ox, oy, sr, 0, 6.283); ctx.stroke();
    }
    scheduleNextFrame();
  }

  function ensureLoop() {
    if (idleTimer) { clearTimeout(idleTimer); idleTimer = 0; }
    if (!rafId && !document.hidden) rafId = requestAnimationFrame(drawFrame);
  }

  document.addEventListener('visibilitychange', () => { if (!document.hidden) ensureLoop(); });
  shell.addEventListener('pointerenter', () => { hovered = true; ensureLoop(); });
  shell.addEventListener('pointerleave', () => { hovered = false; ptrX = 0; ptrY = 0; });
  shell.addEventListener('pointermove', (e) => {
    const rect = shell.getBoundingClientRect();
    ptrX = ((e.clientX - rect.left) / rect.width - 0.5) * 2;
    ptrY = ((e.clientY - rect.top) / rect.height - 0.5) * 2;
  });

  return {
    setMood(next) {
      mood = PALETTES[next] ? next : 'idle';
      stage.dataset.mood = mood;
      ensureLoop();
    },
    triggerShock() {
      shock = 1.0;
      ensureLoop();
    },
    start: ensureLoop,
  };
};
