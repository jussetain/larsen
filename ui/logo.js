'use strict';
/* Larsen — logo de l'interface (ruban noué), au choix de l'utilisateur.
   Le dessin vient de vendor/larsen-logo.js (copie de tools/logo/logo.js) : 7 couleurs × 3 traits ×
   clair ou sombre. Le choix vit dans les préférences (logoPalette, logoTrait, logoMode) ; « Système »
   suit le thème clair ou sombre du système.

   Dans l'interface, le ruban est posé sans fond (symbole) : variable CSS --logo, image de fond de
   .logo-mark, toujours en « sombre » puisque l'interface est sombre. L'icône complète, avec son fond
   (--logo-icon), sert à l'aperçu des réglages, à la fenêtre et à la zone de notification. Chaque variante
   est une image à part (adresse « blob: ») : les identifiants internes des SVG ne se mélangent pas.
   Sur ordinateur, l'icône de la fenêtre et de la zone de notification suit le même choix
   (commande desktop_set_icon).

   API : OndeLogo.palettes, .traits, .modes, .current(), .url(palette, trait, apparence), .mark(palette, trait) */
(() => {
  const L = window.LarsenLogo, PR = window.OndePrefs;
  if (!L || !PR) return;
  const palettes = Object.keys(L.PX).map((k) => [k, L.PX[k].n]);
  const traits = Object.keys(L.TR).map((k) => [k, L.TR[k]]);
  const modes = [['system', 'Système'], ['light', 'Clair'], ['dark', 'Sombre']];
  const light = window.matchMedia ? window.matchMedia('(prefers-color-scheme: light)') : null;

  const urls = new Map();
  const url = (p, t, a) => {
    const k = `${p}-${t}-${a}`;
    if (!urls.has(k)) urls.set(k, URL.createObjectURL(new Blob([L.svg(p, t, a)], { type: 'image/svg+xml' })));
    return urls.get(k);
  };
  // Le ruban seul, sans fond, pour l'interface.
  const mark = (p, t) => {
    const k = `${p}-${t}-nu`;
    if (!urls.has(k)) urls.set(k, URL.createObjectURL(new Blob([L.symbole(p, t, 'sombre')], { type: 'image/svg+xml' })));
    return urls.get(k);
  };
  function current() {
    const palette = L.PX[PR.get('logoPalette')] ? PR.get('logoPalette') : 'mire';
    const trait = L.TR[PR.get('logoTrait')] ? PR.get('logoTrait') : 'plein';
    const mode = PR.get('logoMode');
    const look = mode === 'light' || (mode !== 'dark' && light?.matches) ? 'clair' : 'sombre';
    return { palette, trait, mode, look };
  }

  /* Icône de la fenêtre et de la zone de notification : le même dessin, en carré arrondi. */
  const tauri = window.__TAURI__?.core;
  const desktop = !!tauri && !document.documentElement.classList.contains('ios');
  let shown = 'mire-plein-sombre';   // l'icône livrée avec le programme
  function png(img, size) {
    const c = document.createElement('canvas');
    c.width = c.height = size;
    const g = c.getContext('2d'), m = size * 0.03, s = size - 2 * m;
    g.beginPath(); g.roundRect(m, m, s, s, s * 0.225); g.clip();
    g.imageSmoothingQuality = 'high';
    g.drawImage(img, m, m, s, s);
    return new Promise((ok, ko) => c.toBlob((b) => (b ? b.arrayBuffer().then((a) => ok(Array.from(new Uint8Array(a))), ko) : ko(new Error('image vide'))), 'image/png'));
  }
  async function icon(cur) {
    const key = `${cur.palette}-${cur.trait}-${cur.look}`;
    if (!desktop || key === shown) return;
    shown = key;
    try {
      const img = new Image();
      img.src = url(cur.palette, cur.trait, cur.look);
      await img.decode();
      const [big, small] = await Promise.all([png(img, 256), png(img, 48)]);
      if (shown === key) await tauri.invoke('desktop_set_icon', { big, small });
    } catch (e) { console.warn('Icône de la fenêtre inchangée :', e); }
  }

  function apply() {
    const cur = current();
    document.documentElement.style.setProperty('--logo', `url("${mark(cur.palette, cur.trait)}")`);
    document.documentElement.style.setProperty('--logo-icon', `url("${url(cur.palette, cur.trait, cur.look)}")`);
    icon(cur);
  }
  PR.on((patch) => { if ('logoPalette' in patch || 'logoTrait' in patch || 'logoMode' in patch) apply(); });
  light?.addEventListener?.('change', apply);
  apply();

  window.OndeLogo = { palettes, traits, modes, current, url, mark };
})();
