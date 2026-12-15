'use strict';
/* ───────── Larsen · barre de progression en forme d'onde ─────────
   Les barres de lecture (.seek.wave) dessinent la vraie forme sonore du titre,
   à partir des niveaux que PMS calcule pendant son analyse sonore :
   GET /library/streams/{audioStreamId}/levels?subsample=N → MediaContainer.Level[].v (dB).
   Sans analyse (ou si l'appel échoue), on affiche des barres régulières, sans inventer de forme.
   Chargé après app.js (utilise api, P, fmt, duration). */
(() => {
  const BARS = 110;
  const cache = new Map();

  function shape(levels) {
    if (!levels?.length) return Array(BARS).fill(0.3);
    const out = [];
    for (let i = 0; i < BARS; i++) {
      const a = Math.floor((i / BARS) * levels.length);
      const b = Math.max(a + 1, Math.floor(((i + 1) / BARS) * levels.length));
      let m = -Infinity;
      for (let k = a; k < b; k++) m = Math.max(m, levels[k]);
      // dB (~ -60…0) → hauteur 0,1…1, avec une courbe douce
      out.push(Math.min(1, Math.max(0.1, Math.pow((m + 60) / 60, 1.6))));
    }
    return out;
  }

  function maskFor(h) {
    const W = BARS * 4, H = 40;
    const rects = h.map((v, i) => {
      const bh = Math.max(3, v * H);
      return `<rect x="${i * 4}" y="${((H - bh) / 2).toFixed(1)}" width="2.4" height="${bh.toFixed(1)}" rx="1.2"/>`;
    }).join('');
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${W} ${H}" preserveAspectRatio="none">${rects}</svg>`;
    return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
  }

  async function levelsFor(t) {
    const rk = String(t.ratingKey), srv = srvOf(t); // niveaux demandés au serveur du titre
    const key = trackKey(t);
    // Source Subsonic : pas de niveaux (propres à l'analyse sonore de Plex) → barres régulières.
    if (isSub(t)) return null;
    if (cache.has(key)) return cache.get(key);
    const job = (async () => {
      try {
        const meta = (await api(`/library/metadata/${rk}`, { ttl: 10 * 60_000, srv })).Metadata?.[0];
        const stream = meta?.Media?.[0]?.Part?.[0]?.Stream?.find((s) => +s.streamType === 2);
        if (!stream?.id) return null;
        const mc = await api(`/library/streams/${stream.id}/levels?subsample=${BARS * 2}`, { srv });
        const lv = (mc.Level || []).map((l) => +l.v).filter((v) => Number.isFinite(v));
        return lv.length > 8 ? lv : null;
      } catch { return null; }
    })();
    cache.set(key, job);
    return job;
  }

  let seq = 0;
  async function draw() {
    const t = P.cur;
    const bars = document.querySelectorAll('.seek.wave');
    if (!t) return;
    const my = ++seq;
    bars.forEach((b) => b.classList.add('loading'));
    const lv = await levelsFor(t);
    if (my !== seq) return;
    const m = maskFor(shape(lv));
    bars.forEach((b) => {
      b.classList.remove('loading');
      b.classList.toggle('flat', !lv);
      b.classList.add('ready');
      b.style.setProperty('--wave', m);
    });
  }
  document.addEventListener('onde:trackchange', draw);
  if (P.cur) draw();
  window.OndeWave = { draw, cache };

  // Infobulle de temps au survol de l'onde
  document.querySelectorAll('.seek.wave').forEach((el) => {
    const tip = el.querySelector('.wave-tip');
    el.addEventListener('pointermove', (e) => {
      const r = el.getBoundingClientRect();
      const f = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
      tip.textContent = fmt(f * duration() * 1000);
      el.style.setProperty('--hx', f);
    });
  });
})();
