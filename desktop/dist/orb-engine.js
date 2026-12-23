// Zero-GC 3D Fibonacci Particle Solar Eclipse Orb renderer (smooth RGB & motion lerping)
window.createOrbEngine = function createOrbEngine(canvas, stage, shell) {
  const ctx = canvas.getContext('2d', { alpha: true });
  const SIZE = 132;
  const DPR = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = SIZE * DPR;
  canvas.height = SIZE * DPR;
  ctx.scale(DPR, DPR);
  const CX = SIZE / 2, CY = SIZE / 2;
  const N = 160;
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
    idle:      { main: [242, 159, 61],  hi: [255, 222, 160], rim: [255, 118, 52]  },
    listening: { main: [255, 184, 77],  hi: [255, 238, 190], rim: [242, 130, 50]  },
    speaking:  { main: [245, 165, 68],  hi: [255, 242, 206], rim: [255, 148, 70]  },
    working:   { main: [77, 166, 255],  hi: [195, 230, 255], rim: [58, 130, 246]  },
    done:      { main: [61, 214, 140],  hi: [185, 255, 220], rim: [32, 185, 115]  },
    error:     { main: [241, 106, 106], hi: [255, 195, 195], rim: [215, 65, 65]   },
  };

  // Smoothly interpolated color & motion state
  const curMain = Float32Array.from(PALETTES.idle.main);
  const curHi   = Float32Array.from(PALETTES.idle.hi);
  const curRim  = Float32Array.from(PALETTES.idle.rim);

  let mood = 'idle', hovered = false;
  let ptrX = 0, ptrY = 0, curX = 0, curY = 0;
  let curSpeed = 0.55, curBreatheAmp = 0.024, curAuraAlpha = 0.22, curHoverBoost = 0;
  let shock = 0, lastFrame = 0, t = 0, rafId = 0, idleTimer = 0, paused = false;
  const reducedMotionQuery = typeof window.matchMedia === 'function'
    ? window.matchMedia('(prefers-reduced-motion: reduce)')
    : null;
  let reducedMotion = Boolean(reducedMotionQuery && reducedMotionQuery.matches);
  if (reducedMotionQuery && typeof reducedMotionQuery.addEventListener === 'function') {
    reducedMotionQuery.addEventListener('change', (e) => {
      reducedMotion = Boolean(e.matches);
    });
  }

  function lerpArr(cur, target, k) {
    let diff = 0;
    for (let i = 0; i < 3; i++) {
      const d = target[i] - cur[i];
      cur[i] += d * k;
      diff += Math.abs(d);
    }
    return diff;
  }

  function targetMotion() {
    if (mood === 'working')   return { speed: 2.05, amp: 0.042, aura: 0.30 };
    if (mood === 'listening') return { speed: 1.50, amp: 0.058, aura: 0.36 };
    if (mood === 'speaking')  return { speed: 1.65, amp: 0.062, aura: 0.34 };
    if (mood === 'done')      return { speed: 1.15, amp: 0.036, aura: 0.30 };
    if (mood === 'error')     return { speed: 1.35, amp: 0.045, aura: 0.32 };
    return { speed: hovered ? 0.92 : 0.55, amp: hovered ? 0.034 : 0.024, aura: hovered ? 0.29 : 0.22 };
  }

  function isActiveAnim(colorDiff) {
    return mood !== 'idle' || hovered || shock > 0.005 || colorDiff > 0.5 ||
      curHoverBoost > 0.01 ||
      Math.abs(ptrX - curX) > 0.008 || Math.abs(ptrY - curY) > 0.008;
  }

  function scheduleNextFrame(colorDiff) {
    if (document.hidden || paused) return;
    if (isActiveAnim(colorDiff) && !reducedMotion) {
      rafId = requestAnimationFrame(drawFrame);
    } else {
      // Keep the Orb alive at calm 20fps when idle (or 12fps in reduced-motion) to cut idle GPU wakeups ~34%.
      const intervalMs = reducedMotion ? 83 : 50;
      idleTimer = setTimeout(() => {
        idleTimer = 0;
        if (!document.hidden && !paused) rafId = requestAnimationFrame(drawFrame);
      }, intervalMs);
    }
  }

  function drawFrame(now) {
    rafId = 0;
    if (document.hidden || paused) return;
    const dt = lastFrame ? Math.min(0.08, (now - lastFrame) / 1000) : 0.016;
    lastFrame = now;

    // Frame-rate independent exponential smoothing
    const kColor = 1 - Math.exp(-dt * 7.5);
    const kMotion = 1 - Math.exp(-dt * 8.5);
    const kPtr = 1 - Math.exp(-dt * 11.0);

    const pal = PALETTES[mood];
    const colorDiff =
      lerpArr(curMain, pal.main, kColor) +
      lerpArr(curHi, pal.hi, kColor) +
      lerpArr(curRim, pal.rim, kColor);

    const tm = targetMotion();
    curSpeed += (tm.speed - curSpeed) * kMotion;
    curBreatheAmp += (tm.amp - curBreatheAmp) * kMotion;
    curAuraAlpha += (tm.aura - curAuraAlpha) * kMotion;
    curHoverBoost += ((hovered ? 1 : 0) - curHoverBoost) * kMotion;

    t += dt * curSpeed;
    curX += (ptrX - curX) * kPtr;
    curY += (ptrY - curY) * kPtr;
    if (shock > 0) shock = Math.max(0, shock - dt * 1.85);

    const mR = Math.round(curMain[0]), mG = Math.round(curMain[1]), mB = Math.round(curMain[2]);
    const hR = Math.round(curHi[0]),   hG = Math.round(curHi[1]),   hB = Math.round(curHi[2]);
    const rR = Math.round(curRim[0]),  rG = Math.round(curRim[1]),  rB = Math.round(curRim[2]);

    ctx.clearRect(0, 0, SIZE, SIZE);

    const breathe = 1 + Math.sin(t * 1.9) * curBreatheAmp;
    const R = (35.5 + curHoverBoost * 1.4) * breathe;
    const ox = CX + curX * 4.5, oy = CY + curY * 4.5;

    // Soft outer solar corona
    const aura = ctx.createRadialGradient(ox, oy, R * 0.62, ox, oy, R * 1.76);
    aura.addColorStop(0, `rgba(${mR}, ${mG}, ${mB}, ${curAuraAlpha.toFixed(3)})`);
    aura.addColorStop(0.52, `rgba(${rR}, ${rG}, ${rB}, ${(curAuraAlpha * 0.38).toFixed(3)})`);
    aura.addColorStop(1, 'rgba(6, 8, 16, 0)');
    ctx.fillStyle = aura;
    ctx.beginPath(); ctx.arc(ox, oy, R * 1.76, 0, 6.283); ctx.fill();

    // Obsidian eclipse core with subtle directional rim
    const coreGrad = ctx.createRadialGradient(ox - 8, oy - 10, 3, ox, oy, R);
    coreGrad.addColorStop(0, '#141A2E');
    coreGrad.addColorStop(0.82, '#060810');
    coreGrad.addColorStop(1, `rgba(${mR}, ${mG}, ${mB}, ${(0.58 + curHoverBoost * 0.16).toFixed(2)})`);
    ctx.fillStyle = coreGrad;
    ctx.beginPath(); ctx.arc(ox, oy, R, 0, 6.283); ctx.fill();

    // 3D Fibonacci particle shell — batched into 5 depth/alpha buckets (5 draw calls vs 160, zero per-particle string alloc)
    const ry = t * 0.55, rx = Math.sin(t * 0.32) * 0.34 + curY * 0.22;
    const cry = Math.cos(ry), sry = Math.sin(ry);
    const crx = Math.cos(rx), srx = Math.sin(rx);
    const pulseAmp = 0.065 + (curSpeed - 0.55) * 0.045;
    const mainColor = `rgb(${mR}, ${mG}, ${mB})`;
    const hiColor = `rgb(${hR}, ${hG}, ${hB})`;
    const BUCKETS = 5;
    const BUCKET_ALPHA = [0.22, 0.38, 0.55, 0.72, 0.88];

    // Pre-project once into scratch typed arrays (allocated lazily on first call)
    if (!drawFrame.bx) {
      drawFrame.bx = new Float32Array(N);
      drawFrame.by = new Float32Array(N);
      drawFrame.bs = new Float32Array(N);
      drawFrame.bb = new Uint8Array(N);
    }
    const bx = drawFrame.bx, by = drawFrame.by, bs = drawFrame.bs, bb = drawFrame.bb;

    for (let i = 0; i < N; i++) {
      const x0 = px[i], y0 = py[i], z0 = pz[i];
      const x1 = x0 * cry + z0 * sry;
      const z1 = -x0 * sry + z0 * cry;
      const y2 = y0 * crx - z1 * srx;
      const z2 = y0 * srx + z1 * crx;
      const pulse = 1 + Math.sin(t * 2.35 + pph[i]) * pulseAmp;
      const rad = R * 1.18 * pulse;
      const depth = (z2 + 1) * 0.5;
      bx[i] = ox + x1 * rad;
      by[i] = oy + y2 * rad;
      bs[i] = 0.72 + depth * 1.38;
      bb[i] = Math.min(BUCKETS - 1, (depth * BUCKETS) | 0);
    }

    for (let b = 0; b < BUCKETS; b++) {
      ctx.globalAlpha = BUCKET_ALPHA[b];
      ctx.fillStyle = b >= 4 ? hiColor : mainColor;
      ctx.beginPath();
      for (let i = 0; i < N; i++) {
        if (bb[i] !== b) continue;
        const x = bx[i], y = by[i], s = bs[i];
        ctx.moveTo(x + s, y);
        ctx.arc(x, y, s, 0, 6.283);
      }
      ctx.fill();
    }
    ctx.globalAlpha = 1;

    // Dual-wave tactile shockwave on click / trigger
    if (shock > 0.005) {
      const p1 = 1 - shock;
      const e1 = 1 - Math.pow(1 - p1, 3);
      const sr1 = R + e1 * 28;
      ctx.strokeStyle = `rgba(${hR}, ${hG}, ${hB}, ${(shock * 0.68).toFixed(3)})`;
      ctx.lineWidth = 1.6 * shock + 0.5;
      ctx.beginPath(); ctx.arc(ox, oy, sr1, 0, 6.283); ctx.stroke();

      if (p1 > 0.12) {
        const s2 = Math.max(0, 1 - (p1 - 0.12) / 0.88);
        const sr2 = R + (1 - s2 * s2) * 20;
        ctx.strokeStyle = `rgba(${mR}, ${mG}, ${mB}, ${(s2 * 0.42).toFixed(3)})`;
        ctx.lineWidth = 1.1;
        ctx.beginPath(); ctx.arc(ox, oy, sr2, 0, 6.283); ctx.stroke();
      }
    }
    scheduleNextFrame(colorDiff);
  }

  function stopLoop() {
    if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
    if (idleTimer) { clearTimeout(idleTimer); idleTimer = 0; }
    lastFrame = 0;
  }

  function ensureLoop() {
    if (paused) return;
    if (idleTimer) { clearTimeout(idleTimer); idleTimer = 0; }
    if (!rafId && !document.hidden) rafId = requestAnimationFrame(drawFrame);
  }

  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      stopLoop();
    } else {
      ensureLoop();
    }
  });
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
    pause() {
      paused = true;
      stopLoop();
    },
    resume() {
      paused = false;
      ensureLoop();
    },
    start: ensureLoop,
  };
};
