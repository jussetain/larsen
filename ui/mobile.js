'use strict';
/* ───────────────────── Larsen · mode téléphone (iPhone) ─────────────────────
   Ne fait rien hors de <html class="ios"> (posée par le script de tête d'index.html ou par le socle iOS).
   Uniquement de l'interface, sans toucher à la lecture :
   - barre d'onglets en bas (Accueil, Explorer, Bibliothèque, Playlists, Plus) ;
   - sous-navigation de la bibliothèque (Albums · Artistes · Titres · Récents · Aimés) ;
   - mini-lecteur : un toucher ou un glissement vers le haut ouvre « En lecture » ;
   - « En lecture » : fermeture par glissement vers le bas ;
   - appui long = le menu du clic droit (on lui envoie un événement « contextmenu ») ;
   - bouton « … » des lignes de titres (zone de 44 px à droite, dessinée par mobile.css) ;
   - un toucher sur le voile d'un menu le ferme sans « traverser » vers la page.
   Aperçu : « ?ios=1 » active le mode, « &safe=1 » simule l'encoche et la barre d'accueil. */
(() => {
  const root = document.documentElement;
  if (!root.classList.contains('ios')) return;
  if (/[?&]safe=1\b/.test(location.search)) root.classList.add('m-fake-safe');
  const body = document.body;

  /* ── Barre d'onglets ── */
  const TABS = [['home', 'Accueil', 'home'], ['explore', 'Explorer', 'sparkle'], ['albums', 'Bibliothèque', 'disc'], ['playlists', 'Playlists', 'playlist']];
  // Onglet allumé selon la page ; les pages de détail (album, artiste, recherche…) gardent l'onglet d'origine.
  const TAB_OF = { home: 'home', explore: 'explore', albums: 'albums', artists: 'albums', tracks: 'albums', recent: 'albums', liked: 'albums', playlists: 'playlists', settings: 'more' };
  const LIB = [['albums', 'Albums'], ['artists', 'Artistes'], ['tracks', 'Titres'], ['recent', 'Récents'], ['liked', 'Aimés']];
  const tabs = document.createElement('nav');
  tabs.className = 'm-tabs';
  tabs.setAttribute('aria-label', 'Navigation');
  tabs.innerHTML = TABS.map(([g, l, ic]) => `<a class="m-tab" data-go="${g}" data-tab="${g}">${I[ic] || ''}<span>${l}</span></a>`).join('')
    + `<button class="m-tab" data-act="m-more" data-tab="more">${I.more || ''}<span>Plus</span></button>`;
  body.append(tabs);

  function sync() {
    const e = H.stack[H.i];
    if (!e) return;
    const t = TAB_OF[e.name];
    if (t) $$('.m-tab', tabs).forEach((b) => b.classList.toggle('on', b.dataset.tab === t));
    // sous-navigation de la bibliothèque, en tête de page
    if (LIB.some(([n]) => n === e.name)) {
      const v = $('.view', main);
      if (v && !$('.m-sub', v)) v.insertAdjacentHTML('afterbegin', `<div class="m-sub">${LIB.map(([n, l]) => `<button class="m-chip${n === e.name ? ' on' : ''}" data-go="${n}">${l}</button>`).join('')}</div>`);
    }
  }
  new MutationObserver(sync).observe(main, { childList: true });
  sync();

  const openQueue = () => { if (!body.classList.contains('queue-open')) ACTIONS.queue(); };
  ACTIONS['m-more'] = (el) => {
    const r = el.getBoundingClientRect();
    openMenu(r.left, r.top, [
      { label: 'Titres aimés', icon: 'heart', run: () => go('liked') },
      { label: 'Récemment ajoutés', icon: 'added', run: () => go('recent') },
      { label: 'File d’attente', icon: 'queue', run: openQueue },
      ...(ACTIONS.jam ? [{ label: 'Jam : écouter à plusieurs', icon: 'jam', run: () => ACTIONS.jam(el) }] : []),
      ...(ACTIONS.sleep ? [{ label: 'Minuteur de sommeil', icon: 'clock', run: () => ACTIONS.sleep(el) }] : []),
      '-',
      { label: 'Réglages', icon: 'gear', run: () => go('settings') },
      { label: 'Serveur et sources', icon: 'server', run: () => ACTIONS['server-menu'](el) },
    ]);
  };

  // « En lecture » › À suivre n'affiche que les prochains titres : accès à toute la file
  ACTIONS['m-queue'] = () => { npClose(); openQueue(); };
  $('#npNext')?.insertAdjacentHTML('afterend', `<button class="btn-pill m-allq" data-act="m-queue">${I.queue || ''}Toute la file d’attente</button>`);

  /* ── Barre du haut ── */
  const search = $('#search');
  search.placeholder = 'Artistes, albums, titres';
  search.setAttribute('enterkeyhint', 'search');
  search.addEventListener('keydown', (e) => { if (e.key === 'Enter') search.blur(); });   // referme le clavier

  // Clavier à l'écran : sa hauteur (--m-kb) remonte les feuilles du bas (boîtes de dialogue) au-dessus de lui.
  const vv = window.visualViewport;
  vv?.addEventListener('resize', () => root.style.setProperty('--m-kb', `${Math.max(0, Math.round(innerHeight - vv.height - vv.offsetTop))}px`));

  /* ── File d'attente : bouton de fermeture dans l'en-tête de la feuille ── */
  const qHead = $('.q-head');
  qHead?.insertAdjacentHTML('afterbegin', `<button class="icon-btn m-qclose" data-act="queue" aria-label="Fermer la file d’attente">${I.chevronDown || ''}</button>`);

  /* ── Gestes ── */
  let swallow = 0;                                   // annule le « click » qui suit un geste
  const eat = () => { swallow = Date.now(); };
  addEventListener('click', (e) => {
    if (swallow && Date.now() - swallow < 600) { swallow = 0; e.stopPropagation(); e.preventDefault(); }
  }, true);
  // … et le focus qu'il donnerait (champ de recherche sous le voile, par exemple)
  addEventListener('mousedown', (e) => { if (swallow && Date.now() - swallow < 600) e.preventDefault(); }, true);

  // Toucher le voile d'un menu ouvert : le menu se ferme (app.js, au pointerdown) et rien d'autre.
  // Un nouvel appui remet le compteur à zéro : seul le « click » du geste en cours peut être annulé.
  addEventListener('pointerdown', (e) => { swallow = $('.ctx') && !e.target.closest('.ctx') ? Date.now() : 0; }, true);

  // Appui long = menu contextuel (le même que le clic droit du bureau)
  const LONG = 480;
  let lp = null;
  const PRESS = '.trow, [data-kind], .q-item, .quick-item, .lib-lrow, .card';
  const cancelLp = () => { if (!lp) return; clearTimeout(lp.timer); lp.host?.classList.remove('m-press'); lp = null; };
  addEventListener('pointerdown', (e) => {
    cancelLp();
    if (e.button !== 0 || !e.isPrimary) return;
    const t = e.target;
    if (t.closest('input, textarea, select, .field, .slider, .rng, .ctx, .dlg, .np-top, .m-tabs, .player, .sw')) return;
    const host = t.closest(PRESS);
    host?.classList.add('m-press');
    lp = {
      x: e.clientX, y: e.clientY, host,
      timer: setTimeout(() => {
        const { x, y } = lp;
        cancelLp();
        t.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 2 }));
        navigator.vibrate?.(8);
        eat();
      }, LONG),
    };
  }, true);
  addEventListener('pointermove', (e) => { if (lp && Math.hypot(e.clientX - lp.x, e.clientY - lp.y) > 10) cancelLp(); }, true);
  ['pointerup', 'pointercancel', 'scroll', 'blur'].forEach((ev) => addEventListener(ev, cancelLp, true));
  // menu natif d'un appui long (Android, émulation tactile) : on laisse passer, sans doublon
  addEventListener('contextmenu', (e) => { if (e.isTrusted) cancelLp(); }, true);

  // « … » d'une ligne de titre : les 44 px de droite ouvrent le menu au lieu de lancer la lecture
  addEventListener('click', (e) => {
    const row = e.target.closest('.trow');
    if (!row || row.classList.contains('lib-skel') || e.target.closest('a, button')) return;
    const r = row.getBoundingClientRect();
    if (e.clientX < r.right - 44) return;
    e.stopPropagation(); e.preventDefault();
    row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: e.clientX, clientY: e.clientY, button: 2 }));
  }, true);

  // Glissement vertical sur un élément : tactile (touch*) et souris (aperçu).
  function vdrag(el, { start, move, end }) {
    let d = null;
    const down = (x, y, t) => { d = start(t) ? { x, y, on: false, dy: 0 } : null; };
    const mv = (x, y, ev) => {
      if (!d) return;
      const dx = x - d.x, dy = y - d.y;
      if (!d.on) {
        if (Math.abs(dx) > 12 && Math.abs(dx) > Math.abs(dy)) { d = null; return; }
        if (Math.abs(dy) < 10) return;
        if (!move(dy, true)) { d = null; return; }
        d.on = true; cancelLp();
      }
      if (ev.cancelable) ev.preventDefault();
      d.dy = dy;
      move(dy, false);
    };
    const up = () => { if (!d) return; const { on, dy } = d; d = null; if (on) { eat(); end(dy); } };
    el.addEventListener('touchstart', (e) => down(e.touches[0].clientX, e.touches[0].clientY, e.target), { passive: true });
    el.addEventListener('touchmove', (e) => mv(e.touches[0].clientX, e.touches[0].clientY, e), { passive: false });
    el.addEventListener('touchend', up);
    el.addEventListener('touchcancel', up);
    el.addEventListener('pointerdown', (e) => { if (e.pointerType === 'mouse' && e.button === 0) down(e.clientX, e.clientY, e.target); });
    addEventListener('pointermove', (e) => { if (e.pointerType === 'mouse') mv(e.clientX, e.clientY, e); });
    addEventListener('pointerup', (e) => { if (e.pointerType === 'mouse') up(); });
  }

  /* ── « En lecture » : glisser vers le bas pour fermer ── */
  const npEl = $('#np'), npBody = $('.np-body', npEl);
  vdrag(npEl, {
    // depuis l'en-tête, ou depuis le haut du contenu (pas depuis la barre de progression, les paroles…)
    start: (t) => npEl.classList.contains('open') && !t.closest('.slider, .rng, .np-lyrics, .np-next, .rt, input, .ctx')
      && (t.closest('.np-top') || npBody.scrollTop <= 0),
    move: (dy, first) => {
      if (first) { if (dy < 0) return false; npEl.classList.add('m-drag'); return true; }
      npEl.style.transform = `translateY(${Math.max(0, dy)}px)`;
      return true;
    },
    end: (dy) => {
      npEl.classList.remove('m-drag');
      npEl.style.transform = '';
      if (dy > Math.min(140, innerHeight * 0.18)) npClose();
    },
  });

  /* ── Mini-lecteur : toucher ou glisser vers le haut → « En lecture » ── */
  const player = $('.player');
  player.addEventListener('click', (e) => { if (!e.target.closest('button, a, .slider, [data-act]')) npOpen(); });
  vdrag(player, {
    start: (t) => !t.closest('.slider'),
    move: (dy, first) => (first ? dy < 0 : true),
    end: (dy) => { if (dy < -30) npOpen(); },
  });

  /* ── File d'attente : glisser l'en-tête vers le bas pour la fermer ── */
  const queue = $('.queue');
  vdrag(queue, {
    start: (t) => body.classList.contains('queue-open') && !!t.closest('.q-head') && !t.closest('button, a'),
    move: (dy, first) => {
      if (first) { if (dy < 0) return false; queue.style.transition = 'none'; return true; }
      queue.style.transform = `translateY(${Math.max(0, dy)}px)`;
      return true;
    },
    end: (dy) => {
      queue.style.transition = ''; queue.style.transform = '';
      if (dy > 100) ACTIONS.queue();
    },
  });
})();
