'use strict';
/* ───────── Larsen · Historique d'écoute (envoi à un service compatible gregoarr) ─────────
   Une écoute par morceau, quelle que soit sa source (Plex, ami, Subsonic), envoyée quand le
   morceau se termine, est passé ou que la lecture s'arrête :
     { at, artist, title, album, duration, listened }   (player « Larsen » côté Rust)
   « listened » = secondes réellement écoutées (les sauts dans la barre ne comptent pas).
   Le service décide si c'est un morceau passé (règle Last.fm : moitié ou 4 min).
   L'écoute en cours est sauvegardée toutes les 5 s : si Larsen est fermé brutalement,
   elle est envoyée au lancement suivant. Option désactivée par défaut (Réglages › Intégrations).
   Chargé après settings.js (utilise P, audio, trackArtist, toast, esc, I). */
(() => {
  const T = window.__TAURI__;
  const call = (cmd, args) => T.core.invoke(cmd, args);
  const PENDING_KEY = 'onde.listen.current';
  let ST = null; // dernier état renvoyé par Rust

  const refreshStatus = async () => { try { ST = await call('listens_status'); } catch { ST = null; } paint(); return ST; };
  const active = () => !!(ST?.enabled && ST.url && ST.has_key);

  /* ── Mesure de l'écoute en cours ── */
  let cur = null; // { key, play: {...}, listened, last }
  const trackKeyOf = (t) => (typeof trackKey === 'function' ? trackKey(t) : String(t?.ratingKey));
  function startFor(t) {
    cur = {
      key: trackKeyOf(t),
      play: { at: new Date().toISOString(), artist: trackArtist(t) || t.grandparentTitle || '', title: t.title || '', album: t.parentTitle || undefined, duration: t.duration ? Math.round(t.duration / 1000) : undefined },
      listened: 0, last: null,
    };
  }
  function finish() {
    if (!cur) return;
    const c = cur;
    cur = null;
    localStorage.removeItem(PENDING_KEY);
    const listened = Math.round(c.listened);
    if (listened < 3 || !c.play.artist || !c.play.title) return; // simple clic de passage : rien à signaler
    send({ ...c.play, listened });
  }
  function send(play) {
    if (!active()) return;
    call('listens_add', { play }).then(refreshStatus).catch(() => {});
  }
  function persist() {
    if (cur && cur.listened >= 3) localStorage.setItem(PENDING_KEY, JSON.stringify({ ...cur.play, listened: Math.round(cur.listened) }));
  }

  // Temps réellement écouté : on additionne les petits pas de currentTime pendant la lecture.
  audio.addEventListener('timeupdate', () => {
    const t = P.cur;
    if (!t) return;
    if (!cur || cur.key !== trackKeyOf(t)) { finish(); startFor(t); }
    const now = audio.currentTime || 0;
    if (!audio.paused && cur.last != null) {
      const d = now - cur.last;
      if (d > 0 && d < 2) cur.listened += d; // un saut (barre de progression) n'est pas de l'écoute
    }
    cur.last = now;
  });
  audio.addEventListener('seeking', () => { if (cur) cur.last = null; });
  audio.addEventListener('pause', persist);
  document.addEventListener('onde:trackchange', () => {
    const t = P.cur;
    if (cur && t && cur.key === trackKeyOf(t)) return;
    finish();
    if (t) startFor(t);
  });
  setInterval(persist, 5000);
  // Fermeture de la fenêtre : on envoie l'écoute en cours avant de quitter.
  const origClose = ACTIONS['win-close'];
  ACTIONS['win-close'] = () => { finish(); setTimeout(origClose, 150); };
  addEventListener('beforeunload', persist);

  // Au lancement : écoute restée en suspens (fermeture brutale, arrêt depuis la zone de notification…)
  refreshStatus().then(() => {
    try {
      const p = JSON.parse(localStorage.getItem(PENDING_KEY) || 'null');
      localStorage.removeItem(PENDING_KEY);
      if (p && p.listened >= 3) send(p);
    } catch { /* rien */ }
  });

  /* ── Réglages › Intégrations › Historique d'écoute ── */
  const when = (s) => (s ? new Date(s * 1000).toLocaleString('fr-FR', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) : 'jamais');
  function statusHtml() {
    if (!ST) return '<p class="set-faint">Indisponible.</p>';
    if (!ST.enabled) return '<p class="set-faint">Désactivé.</p>';
    const dot = ST.last_error ? 'off' : ST.last_ok ? 'local' : 'relay';
    return `<div class="lst-state"><span class="set-dot ${dot}"></span>
      <span>${ST.last_error ? `Erreur : ${esc(ST.last_error)}` : ST.last_ok ? `Dernier envoi : ${esc(when(ST.last_ok))}` : 'En attente du premier envoi'}</span></div>
      <p class="set-faint">${ST.pending ? `${ST.pending} écoute${ST.pending > 1 ? 's' : ''} en attente d’envoi. ` : ''}${ST.sent_total ? `${ST.sent_total} écoute${ST.sent_total > 1 ? 's' : ''} ajoutée${ST.sent_total > 1 ? 's' : ''} depuis l’activation.` : ''}</p>
      ${ST.rejected?.length ? `<p class="set-faint">Refusées au dernier envoi : ${ST.rejected.map(esc).join(' · ')}</p>` : ''}`;
  }
  function paint() {
    const box = document.querySelector('[data-lst="status"]');
    if (box) box.innerHTML = statusHtml();
    const sw = document.querySelector('[data-lst="toggle"]');
    if (sw) sw.setAttribute('aria-checked', String(!!ST?.enabled));
  }
  function settingsSection() {
    const s = ST || {};
    return `<h3 class="set-group">Historique d’écoute</h3>
      <div class="set-row"><div class="set-lbl"><div class="set-t">Envoyer mes écoutes à gregoarr</div>
        <p>Chaque morceau écouté dans Larsen, quelle que soit sa source, est envoyé à ton instance (API <code>/api/music/plays</code>), y compris les morceaux passés, utiles aux recommandations. Si le service est injoignable, les écoutes attendent sur ce PC et partent plus tard. Quand c’est activé, Larsen ne scrobble plus lui-même sur Last.fm : le service s’en charge.</p></div>
        <div class="set-ctl"><button class="sw" role="switch" aria-checked="${!!s.enabled}" data-lst="toggle" aria-label="Envoyer mes écoutes à gregoarr"><i></i></button></div></div>
      <div class="lf-form lst-form">
        <input class="field set-field" id="lstUrl" placeholder="Adresse (ex. http://serveur:9797)" spellcheck="false" autocomplete="off" value="${esc(s.url || '')}">
        <input class="field set-field" id="lstKey" type="password" placeholder="${s.has_key ? 'Clé enregistrée (laisser vide pour la garder)' : 'Clé d’API (gregoarr › Réglages › Système)'}" spellcheck="false" autocomplete="off">
        <div class="lf-actions"><button class="btn-pill set-btn primary" data-lst="save">${I.check || ''}Enregistrer</button><button class="btn-pill set-btn" data-lst="test">Tester</button></div>
      </div>
      <p class="set-faint">La clé est gardée dans le trousseau du système, jamais dans un fichier.</p>
      <div data-lst="status">${statusHtml()}</div>`;
  }
  document.addEventListener('click', async (e) => {
    const b = e.target.closest('[data-lst]');
    if (!b || !['toggle', 'save', 'test'].includes(b.dataset.lst)) return;
    e.stopPropagation();
    const url = document.getElementById('lstUrl')?.value.trim() || '';
    const keyIn = document.getElementById('lstKey')?.value.trim() || '';
    try {
      if (b.dataset.lst === 'test') {
        await call('listens_test', { url, key: keyIn || null });
        toast('Connexion réussie : adresse et clé acceptées');
      } else {
        // « Enregistrer » active l'envoi ; l'interrupteur l'active ou le coupe.
        const enabled = b.dataset.lst === 'toggle' ? !ST?.enabled : true;
        if (enabled && !url) return toast('Saisis l’adresse du service');
        if (enabled && !keyIn && !ST?.has_key) return toast('Saisis la clé d’API');
        await call('listens_configure', { enabled, url, key: keyIn || null });
        const k = document.getElementById('lstKey'); if (k) { k.value = ''; k.placeholder = 'Clé enregistrée (laisser vide pour la garder)'; }
        toast(enabled ? 'Historique d’écoute activé' : 'Historique d’écoute désactivé');
      }
    } catch (err) { toast(String(err)); }
    refreshStatus();
  }, true);

  window.OndeListens = { active, settingsSection, refresh: refreshStatus };
})();
