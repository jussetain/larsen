'use strict';
/* ───────── Larsen · Service musical (gregoarr) : réglages et envoi des écoutes ─────────
   Réglages › Intégrations › Service musical : logiciel, adresse, clé (au trousseau, jamais ici),
   et trois interrupteurs indépendants (listens_configure) : « Envoyer mes écoutes » (enabled),
   « Découvertes du jour » (daily, lu par src/reco) et « Recherche et téléchargements » (acquire,
   lu par src/acquire). Le service est branché dès qu'il a une adresse et une clé (ST.plugged).

   Envoi des écoutes :
   Une écoute par morceau, quelle que soit sa source (Plex, ami, Subsonic), envoyée quand le
   morceau se termine, est passé ou que la lecture s'arrête :
     { at, artist, title, album, duration, listened }   (player « Larsen » côté Rust)
   « listened » = secondes réellement écoutées (les sauts dans la barre ne comptent pas).
   Le service décide si c'est un morceau passé (règle Last.fm : moitié ou 4 min).
   L'écoute en cours est sauvegardée toutes les 5 s : si Larsen est fermé brutalement,
   elle est envoyée au lancement suivant. Envoi désactivé par défaut.
   Chargé après settings.js (utilise P, audio, trackArtist, toast, esc, I). */
(() => {
  const T = window.__TAURI__;
  const call = (cmd, args) => T.core.invoke(cmd, args);
  const PENDING_KEY = 'onde.listen.current';
  let ST = null; // dernier état renvoyé par Rust

  const refreshStatus = async () => { try { ST = await call('listens_status'); } catch { ST = null; } paint(); return ST; };
  // Ce que la section de réglages montre et modifie : l’ancien réglage. Quand une source gregoarr est
  // liée il n’existe plus, sauf s’il vise un autre serveur (ST.legacy) : il reste alors actif et visible.
  const V = () => (ST?.linked ? ST.legacy : ST);
  const active = () => !!((ST?.enabled && ST.plugged) || ST?.legacy?.enabled);

  /* ── Mesure de l'écoute en cours ── */
  let cur = null; // { key, play: {...}, listened, last }
  const trackKeyOf = (t) => (typeof trackKey === 'function' ? trackKey(t) : String(t?.ratingKey));
  function startFor(t) {
    cur = {
      key: trackKeyOf(t),
      srv: t._srv || '',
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
    send({ ...c.play, listened }, c.srv);
  }
  function send(play, srv = '') {
    if (!active()) return;
    // La source du titre part avec l’écoute : lu depuis la source gregoarr liée, son serveur l’a déjà compté
    // (scrobble Subsonic) et Rust ne le lui renvoie pas ; un autre serveur branché le reçoit quand même.
    call('listens_add', { play, fromSource: srv || null }).then(refreshStatus).catch(() => {});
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

  /* ── Réglages › Intégrations › Service musical ── */
  // Logiciels proposés (src/listens.rs, KINDS) : un seul pour l'instant.
  const KINDS = [['gregoarr', 'gregoarr', 'Clé d’API (gregoarr › Réglages › Système)']];
  const kindOf = (id) => KINDS.find(([v]) => v === id) || KINDS[0];
  const SWITCHES = [
    ['enabled', 'Envoyer mes écoutes',
      'Chaque morceau écouté dans Larsen, quelle que soit sa source, est envoyé au service, y compris les morceaux passés, utiles aux recommandations. S’il est injoignable, les écoutes attendent sur ce PC et partent plus tard. Quand c’est activé, Larsen ne scrobble plus lui-même sur Last.fm : le service s’en charge.'],
    ['daily', 'Découvertes du jour',
      'La playlist que le service prépare chaque jour, à l’accueil dans « Pour vous », avec « Garder ».'],
    ['acquire', 'Recherche et téléchargements',
      'La recherche propose aussi des albums et des titres absents de vos serveurs, que le service peut télécharger ; une fois importés dans Plex, ils s’écoutent comme les autres. Vos recherches sont alors envoyées au service, qui interroge YouTube Music ; les pochettes viennent des serveurs d’images de Google.'],
  ];
  const when = (s) => (s ? new Date(s * 1000).toLocaleString('fr-FR', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) : 'jamais');
  function plugHtml() {
    if (!V()) return '<p class="set-faint">Indisponible.</p>';
    if (!V().plugged) return `<div class="lst-state"><span class="set-dot"></span><span>Non branché : renseignez l’adresse et la clé${V().url && !V().has_key ? ' (clé manquante)' : ''}. Les réglages ci-dessous s’appliqueront dès qu’il le sera.</span></div>`;
    return `<div class="lst-state"><span class="set-dot local"></span><span>Branché à ${esc(kindOf(V().kind)[1])} · ${esc(V().url)}</span></div>`;
  }
  function sendHtml() {
    if (!V()?.plugged || !V().enabled) return '';
    const dot = V().last_error ? 'off' : V().last_ok ? 'local' : 'relay';
    return `<div class="lst-state"><span class="set-dot ${dot}"></span>
      <span>${V().last_error ? `Erreur : ${esc(V().last_error)}` : V().last_ok ? `Dernier envoi : ${esc(when(V().last_ok))}` : 'En attente du premier envoi'}</span></div>
      ${V().pending || V().sent_total ? `<p class="set-faint">${V().pending ? `${V().pending} écoute${V().pending > 1 ? 's' : ''} en attente d’envoi. ` : ''}${V().sent_total ? `${V().sent_total} écoute${V().sent_total > 1 ? 's' : ''} ajoutée${V().sent_total > 1 ? 's' : ''} depuis l’activation.` : ''}</p>` : ''}
      ${V().rejected?.length ? `<p class="set-faint">Refusées au dernier envoi : ${V().rejected.map(esc).join(' · ')}</p>` : ''}`;
  }
  function paint() {
    const plug = document.querySelector('[data-lst="plug"]');
    if (plug) plug.innerHTML = plugHtml();
    const box = document.querySelector('[data-lst="status"]');
    if (box) box.innerHTML = sendHtml();
    for (const [k] of SWITCHES) document.querySelector(`[data-lst="sw"][data-opt="${k}"]`)?.setAttribute('aria-checked', String(!!V()?.[k]));
  }
  function settingsSection() {
    // gregoarr est une source : écoutes, découvertes et demandes se règlent sur elle (Réglages › Sources).
    if (ST?.linked && !ST.legacy) return '';
    const s = V() || {};
    const kind = kindOf(s.kind);
    const swRow = ([k, title, hint]) => `<div class="set-row"><div class="set-lbl"><div class="set-t">${title}</div><p>${hint}</p>${k === 'enabled' ? `<div data-lst="status">${sendHtml()}</div>` : ''}</div>
        <div class="set-ctl"><button class="sw" role="switch" aria-checked="${!!s[k]}" data-lst="sw" data-opt="${k}" aria-label="${esc(title)}"><i></i></button></div></div>`;
    return `<h3 class="set-group">Service musical</h3>
      <p class="set-note set-faint">Branchez Larsen à votre service musical auto-hébergé : il peut recevoir vos écoutes, vous préparer des découvertes et télécharger ce qui manque à votre bibliothèque. ${ST?.linked ? 'Ce service vise un autre serveur que votre source gregoarr : il continue de recevoir vos écoutes et de proposer ses découvertes, en plus d’elle. ' : ''}Chaque usage se coupe séparément. Réglage avancé : si votre gregoarr est déjà dans vos sources, tout ceci est automatique et ce réglage disparaît.</p>
      <div class="set-row"><div class="set-lbl"><div class="set-t">Logiciel</div></div>
        <div class="set-ctl"><select class="sel" id="lstKind" aria-label="Logiciel du service musical">${KINDS.map(([v, l]) => `<option value="${esc(v)}"${v === kind[0] ? ' selected' : ''}>${esc(l)}</option>`).join('')}</select></div></div>
      <div class="lf-form lst-form">
        <input class="field set-field" id="lstUrl" placeholder="Adresse (ex. http://serveur:9797)" spellcheck="false" autocomplete="off" value="${esc(s.url || '')}">
        <input class="field set-field" id="lstKey" type="password" placeholder="${s.has_key ? 'Clé enregistrée (laisser vide pour la garder)' : esc(kind[2])}" spellcheck="false" autocomplete="off">
        <div class="lf-actions"><button class="btn-pill set-btn primary" data-lst="save">${I.check || ''}Enregistrer</button><button class="btn-pill set-btn" data-lst="test">Tester</button></div>
      </div>
      <p class="set-faint">La clé est gardée dans le trousseau du système, jamais dans un fichier. Adresse vide puis « Enregistrer » : le service est débranché.</p>
      <div data-lst="plug">${plugHtml()}</div>
      ${SWITCHES.map(swRow).join('')}`;
  }
  // Les autres écrans qui dépendent du service (recommandations, recherche hors bibliothèque).
  const notifyOthers = () => { window.OndeAcquire?.refresh?.(); window.OndeReco?.reloadSources?.(); window.OndeReco?.refresh?.(true); };
  let BUSY = false;
  document.addEventListener('click', async (e) => {
    const b = e.target.closest('[data-lst]');
    if (!b || !['sw', 'save', 'test'].includes(b.dataset.lst)) return;
    e.stopPropagation();
    if (BUSY) return;
    const url = document.getElementById('lstUrl')?.value.trim() || '';
    const keyIn = document.getElementById('lstKey')?.value.trim() || '';
    const kind = document.getElementById('lstKind')?.value || KINDS[0][0];
    BUSY = true;
    try {
      if (b.dataset.lst === 'test') {
        if (!url) return toast('Saisissez l’adresse du service');
        await call('listens_test', { url, key: keyIn || null });
        toast('Connexion réussie : adresse et clé acceptées');
      } else if (b.dataset.lst === 'sw') {
        const k = b.dataset.opt, v = !V()?.[k];
        ST = await call('listens_configure', { [k]: v });
        const label = SWITCHES.find(([x]) => x === k)?.[1] || '';
        toast(`${label} : ${v ? 'activé' : 'coupé'}${v && !V()?.plugged ? ' (dès que le service sera branché)' : ''}`);
        notifyOthers();
      } else {
        if (url && !keyIn && !V()?.has_key) return toast('Saisissez la clé d’API');
        ST = await call('listens_configure', { kind, url, key: keyIn || null });
        const k = document.getElementById('lstKey'); if (k) { k.value = ''; k.placeholder = V()?.has_key ? 'Clé enregistrée (laisser vide pour la garder)' : kindOf(kind)[2]; }
        toast(!url ? 'Service musical débranché' : V()?.plugged ? 'Service musical branché' : 'Service musical enregistré');
        notifyOthers();
      }
    } catch (err) { toast(String(err)); } finally { BUSY = false; }
    refreshStatus();
  }, true);

  // Les fonctions d'une source gregoarr ont changé (greg.rs) : le service et ce qui en dépend suivent.
  T.event?.listen?.('onde://greg', () => refreshStatus().then(notifyOthers));

  window.OndeListens = { active, settingsSection, refresh: refreshStatus, state: () => ST };
})();
