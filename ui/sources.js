'use strict';
/* ───────────────────── Larsen — sources (Plex, Subsonic / OpenSubsonic) ─────────────────────
   • Premier lancement sans source : « Ajoute ta première source » (Plex par le navigateur,
     ou Subsonic : adresse, utilisateur, mot de passe — ou clé d'API OpenSubsonic ; ou gregoarr,
     par une autorisation dans le navigateur : « Se connecter avec gregoarr »).
   • Réglages › Sources : chaque source avec son état (en ligne, hors ligne, temps de réponse),
     activer / désactiver, modifier, retirer, source au démarrage, « Ajouter une source ».
   Les mots de passe et clés d'API partent directement vers Rust, qui teste la connexion
   (ping + getOpenSubsonicExtensions) puis les range dans le trousseau du système.
   Chargé après subsonic.js. API : window.OndeSources. */
(() => {
  I.subsonic = stroke('<circle cx="12" cy="12" r="8.5"/><path d="M8.5 14.5c1 1 2.2 1.5 3.5 1.5 1.9 0 3-1 3-2.3 0-3-6.2-1.4-6.2-4.4 0-1.3 1.2-2.3 3-2.3 1.2 0 2.3.4 3.2 1.2"/>');
  I.plexMark = stroke('<path d="M8 4.5h4.5l5 7.5-5 7.5H8l5-7.5z"/>');
  I.key = I.key || stroke('<circle cx="8" cy="15" r="3.5"/><path d="M10.5 12.5L19 4M16 7l2.5 2.5M14 9l2 2"/>');
  I.edit = I.edit || stroke('<path d="M4.5 19.5h4l10.3-10.3a2.1 2.1 0 0 0-3-3L5.5 16.5z"/><path d="M13.8 8.2l3 3"/>');
  I.trash = I.trash || stroke('<path d="M4.5 7h15M9.5 7V5.2c0-.7.5-1.2 1.2-1.2h2.6c.7 0 1.2.5 1.2 1.2V7M6.5 7l.9 11.6c.1.8.7 1.4 1.5 1.4h6.2c.8 0 1.4-.6 1.5-1.4L17.5 7"/>');
  I.refresh = I.refresh || stroke('<path d="M20 11a8 8 0 0 0-14.5-4.5L4 8M4 4v4h4M4 13a8 8 0 0 0 14.5 4.5L20 16M20 20v-4h-4"/>');
  I.check = I.check || stroke('<path d="M5 12.5l4.5 4.5L19 7.5"/>');

  /* ───────────────────────── Formulaire Subsonic ───────────────────────── */
  function formHtml(src = null) {
    const apikey = src?.auth === 'apikey';
    return `<form class="ss-form" novalidate data-apikey="${apikey ? 1 : 0}">
      <input class="field" name="url" placeholder="Adresse du serveur (https://serveur.exemple.fr)" value="${esc(src?.url || '')}" spellcheck="false" autocomplete="url" required>
      <input class="field ss-user" name="username" placeholder="Nom d’utilisateur" value="${esc(src?.username || '')}" spellcheck="false" autocomplete="username"${apikey ? ' hidden' : ''}>
      <input class="field" name="secret" type="password" placeholder="${src ? (apikey ? 'Clé d’API (vide : inchangée)' : 'Mot de passe (vide : inchangé)') : apikey ? 'Clé d’API' : 'Mot de passe'}" autocomplete="${apikey ? 'off' : 'current-password'}">
      ${src ? `<input class="field" name="name" placeholder="Nom affiché" value="${esc(src.name || '')}" maxlength="80" spellcheck="false">` : ''}
      <button type="button" class="link sm ss-mode" data-ss="mode">${apikey ? 'Utiliser un mot de passe' : 'Utiliser une clé d’API (OpenSubsonic)'}</button>
      <div class="ss-result" aria-live="polite"></div>
      <div class="ss-actions"><button type="button" class="btn-pill" data-ss="test">${I.clock}Tester</button>
        <button type="submit" class="btn-primary">${src ? 'Enregistrer' : 'Tester et ajouter'}</button></div>
      <p class="ss-note">Le mot de passe (ou la clé) est rangé dans le trousseau du système, jamais dans les fichiers de Larsen. Seul un jeton salé est envoyé au serveur.</p>
    </form>`;
  }
  const statusLine = (st) => {
    const bits = [st.server_type ? st.server_type.charAt(0).toUpperCase() + st.server_type.slice(1) : 'Serveur Subsonic', st.server_version, st.open_subsonic ? 'OpenSubsonic' : `API ${st.api_version || '?'}`].filter(Boolean);
    return `${bits.join(' · ')} · ${st.latency_ms} ms${st.folders?.length > 1 ? ` · ${plural(st.folders.length, 'dossier')}` : ''}`;
  };
  // Lie un formulaire : test (sans enregistrer) et ajout / modification.
  function bindForm(form, { id = null, onDone }) {
    const res = $('.ss-result', form);
    const data = () => {
      const f = new FormData(form);
      return { url: String(f.get('url') || ''), username: String(f.get('username') || ''), secret: String(f.get('secret') || ''), name: String(f.get('name') || ''), apikey: form.dataset.apikey === '1' };
    };
    const show = (cls, html) => { res.className = `ss-result ${cls}`; res.innerHTML = html; };
    const busy = (on) => $$('button', form).forEach((b) => { b.disabled = on; });
    form.addEventListener('click', async (e) => {
      const b = e.target.closest('[data-ss]');
      if (!b) return;
      e.preventDefault(); e.stopPropagation();
      if (b.dataset.ss === 'mode') {
        const k = form.dataset.apikey === '1' ? '0' : '1';
        form.dataset.apikey = k;
        $('.ss-user', form).hidden = k === '1';
        const sec = form.elements.secret;
        sec.placeholder = id ? (k === '1' ? 'Clé d’API' : 'Mot de passe') : k === '1' ? 'Clé d’API' : 'Mot de passe';
        sec.value = '';
        b.textContent = k === '1' ? 'Utiliser un mot de passe' : 'Utiliser une clé d’API (OpenSubsonic)';
        return;
      }
      if (b.dataset.ss === 'test') {
        busy(true); show('wait', '<div class="spinner sm"></div>Connexion…');
        try { const st = await invoke('sources_test', { input: data(), id }); show('ok', `${I.check}<span>${esc(statusLine(st))}</span>`); }
        catch (err) { show('err', esc(String(err))); }
        busy(false);
      }
    });
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      busy(true); show('wait', '<div class="spinner sm"></div>Test de la connexion…');
      try {
        const v = id ? await invoke('sources_edit', { id, input: data() }) : await invoke('sources_add', { input: data() });
        form.elements.secret.value = '';
        show('ok', `${I.check}<span>${esc(v.status ? statusLine(v.status) : 'Source enregistrée')}</span>`);
        await onDone?.(v);
      } catch (err) { show('err', esc(String(err))); }
      busy(false);
    });
    requestAnimationFrame(() => form.elements.url.focus());
  }

  /* ───────────────────────── Se connecter avec gregoarr ─────────────────────────
     Connexion par code : la page ne donne que l'adresse. Rust demande un code au serveur, ouvre
     le navigateur du système, attend l'autorisation, puis range la clé de l'appareil dans le
     trousseau. Ni cette clé ni le code secret de l'attente ne viennent dans la page. */
  I.gregoarr = stroke('<rect x="3.5" y="5" width="17" height="14" rx="3.5"/><path d="M10.2 9.4v5.2l4.4-2.6z"/>');
  const GL_NOTE = 'Larsen ouvre gregoarr dans votre navigateur : vous vous y connectez comme d’habitude, puis vous autorisez cet ordinateur. Aucun mot de passe n’est saisi dans Larsen, et l’accès se retire à tout moment dans gregoarr › Compte › Appareils connectés.';
  // box : conteneur vide. id : source à reconnecter (pas de champ d'adresse). onDone(source) ; onCancel() en reconnexion.
  // preset : adresse déjà connue (lien « Lire dans Larsen ») : la demande de code part sans formulaire.
  function bindLink(box, { id = null, preset = '', onDone, onCancel }) {
    let timer = 0, url = preset;
    const gone = () => !box.isConnected;
    const cancel = () => { clearTimeout(timer); invoke('gregoarr_link_cancel').catch(() => {}); };
    const wait = (text) => `<div class="ss-result wait"><div class="spinner sm"></div>${text}</div>`;
    function form(err = '') {
      box.innerHTML = `<form class="ss-form gl-form" novalidate>
        <input class="field" name="url" placeholder="Adresse de gregoarr (https://gregoarr.exemple.fr)" value="${esc(url)}" spellcheck="false" autocomplete="url" required>
        <div class="ss-result${err ? ' err' : ''}" aria-live="polite">${esc(err)}</div>
        <div class="ss-actions"><button type="submit" class="btn-primary">Se connecter</button></div>
        <p class="ss-note">${GL_NOTE}</p></form>`;
      requestAnimationFrame(() => $('.gl-form', box)?.elements.url.focus());
    }
    // Fin sans connexion (refus, code expiré, erreur) : le message, et de quoi recommencer.
    function failed(msg) {
      clearTimeout(timer);
      if (!id) return form(msg);
      box.innerHTML = `<div class="ss-result err" aria-live="polite">${esc(msg)}</div>
        <div class="ss-actions"><button type="button" class="btn-primary" data-gl="again">Recommencer</button></div>`;
    }
    async function start() {
      const f = $('.gl-form', box);
      if (f) { $$('button', f).forEach((b) => { b.disabled = true; }); const r = $('.ss-result', f); r.className = 'ss-result wait'; r.innerHTML = '<div class="spinner sm"></div>Connexion à gregoarr…'; }
      else box.innerHTML = wait('Connexion à gregoarr…');
      let s;
      try { s = await invoke('gregoarr_link_start', { url, id }); } catch (err) { if (!gone()) failed(String(err)); return; }
      if (gone()) return cancel();
      box.innerHTML = `<div class="gl-wait"><p class="gl-lead">Autorisez Larsen dans la page qui vient de s’ouvrir dans votre navigateur.</p>
        <div class="gl-code sel-text" aria-label="Code de connexion">${esc(s.user_code)}</div>
        <p class="gl-alt">Ou ouvrez <span class="sel-text">${esc(s.link_url)}</span> et saisissez ce code.</p>
        ${wait('En attente de votre autorisation…')}
        <div class="ss-actions"><button type="button" class="btn-pill" data-gl="open">Rouvrir la page</button><button type="button" class="btn-pill" data-gl="cancel">Annuler</button></div></div>`;
      const until = Date.now() + s.expires_in * 1000;
      let every = Math.max(1, s.interval || 2);
      const tick = async () => {
        if (gone()) return cancel();
        if (Date.now() > until) { cancel(); return failed('Le code a expiré. Recommencez pour en obtenir un nouveau.'); }
        let r;
        try { r = await invoke('gregoarr_link_poll'); } catch (err) { if (!gone()) failed(String(err)); return; }
        if (r.status === 'granted') return onDone?.(r.source);
        if (gone()) return cancel();
        if (r.status === 'denied') return failed('Accès refusé dans gregoarr.');
        if (r.status === 'expired') return failed('Le code a expiré. Recommencez pour en obtenir un nouveau.');
        every = Math.max(1, r.interval || every);
        timer = setTimeout(tick, every * 1000);
      };
      timer = setTimeout(tick, every * 1000);
    }
    box.addEventListener('submit', (e) => { e.preventDefault(); url = String(new FormData(e.target).get('url') || ''); start(); });
    box.addEventListener('click', (e) => {
      const b = e.target.closest('[data-gl]');
      if (!b) return;
      e.preventDefault(); e.stopPropagation();
      if (b.dataset.gl === 'open') invoke('gregoarr_link_open').catch((err) => toast(String(err)));
      else if (b.dataset.gl === 'again') start();
      else if (b.dataset.gl === 'cancel') { cancel(); if (id) onCancel?.(); else form(); }
    });
    if (id || preset) start(); else form();
  }

  /* ───────────────────────── Premier lancement ───────────────────────── */
  function welcome(box, msg = '') {
    box.innerHTML = `${msg}<h2 class="auth-h">Ajoutez votre première source</h2>
      <div class="src-choices">
        <button class="src-choice" data-auth="plex"><span class="src-ic">${I.plexMark}</span><span><b>Plex</b><small>Connexion avec votre compte, dans le navigateur</small></span>${I.fwd}</button>
        <button class="src-choice" data-auth="gregoarr"><span class="src-ic">${I.gregoarr}</span><span><b>gregoarr</b><small>Musique, films et séries : connexion avec votre compte, dans le navigateur</small></span>${I.fwd}</button>
        <button class="src-choice" data-auth="subsonic"><span class="src-ic">${I.subsonic}</span><span><b>Subsonic / OpenSubsonic</b><small>Navidrome, Gonic, Airsonic… adresse et identifiants</small></span>${I.fwd}</button>
      </div>
      <button class="link" data-auth="manual">Plex : connexion manuelle (adresse + token)</button>`;
  }
  function subsonicForm(box, msg = '') {
    box.innerHTML = `${msg}<h2 class="auth-h">Serveur Subsonic</h2>${formHtml()}<button class="link" data-auth="${S.noSource ? 'sources' : 'back'}">Retour</button>`;
    bindForm($('.ss-form', box), {
      onDone: async (v) => {
        await OndeSub.load(false);
        if (S.server) return location.reload(); // une session est déjà ouverte : on repart proprement
        return OndeSub.startOn([v.id, v.name]);
      },
    });
  }
  function gregoarrForm(box, msg = '') {
    box.innerHTML = `${msg}<h2 class="auth-h">Se connecter avec gregoarr</h2><div class="gl-box"></div><button class="link" data-auth="${S.noSource ? 'sources' : 'back'}">Retour</button>`;
    bindLink($('.gl-box', box), {
      onDone: async (v) => {
        await OndeSub.load(false);
        if (S.server) return location.reload();
        return OndeSub.startOn([v.id, v.name]);
      },
    });
  }
  // Source d'accueil Subsonic injoignable au démarrage.
  function offline(e) {
    $('#auth').classList.remove('hidden');
    const name = S.server?.name || 'Le serveur';
    $('#authBody').innerHTML = `<div class="auth-msg">${esc(name)} ne répond pas : ${esc(String(e?.message || e))}</div>
      <button class="btn-primary" data-src-retry="1">Réessayer</button>
      <button class="link" data-auth="sources">Ajouter une autre source</button>`;
  }
  document.addEventListener('click', (e) => { if (e.target.closest('[data-src-retry]')) location.reload(); });

  /* ───────────────────────── Réglages › Sources ───────────────────────── */
  const busy = new Set();
  let plexPing = '';
  const dot = (st) => (st === 'online' ? 'local' : st === 'relay' ? 'relay' : st === 'disabled' ? '' : st === 'unknown' ? 'remote' : 'off');
  const sw = (attrs, on, label) => `<button class="sw" role="switch" aria-checked="${on}" ${attrs} aria-label="${esc(label)}"><i></i></button>`;
  const btn = (attrs, label, icon, cls = 'sm') => `<button class="btn-pill set-btn ${cls}" ${attrs}>${I[icon] || ''}${label}</button>`;
  function plexCard(src) {
    const p = src.plex;
    if (!p.configured && !p.has_account) return '';
    const isHome = !isSubSrv(S.home) && S.server?.machine_id === p.machine_id;
    const kindTxt = { local: 'réseau local', remote: 'Internet', relay: 'relais Plex', manual: 'adresse manuelle' }[p.kind] || '';
    const state = !p.enabled ? ['', 'Désactivé'] : isHome ? ['local', `En ligne${kindTxt ? ` · ${kindTxt}` : ''}${plexPing ? ` · ${plexPing}` : ''}`] : ['remote', 'Activé au prochain démarrage'];
    return `<div class="mc-srv src-card${p.enabled ? '' : ' off'}">
      <div class="mc-head"><span class="set-dot ${state[0]}"></span><span class="src-ic sm">${I.plexMark}</span><b>Plex</b><span class="set-faint">${esc(p.name || 'compte Plex')}${p.has_account ? ' · compte plex.tv' : ''}</span>
        <span class="mc-sp"></span><span class="mc-st">${esc(state[1])}</span>${sw('data-src="toggle" data-id="plex"', p.enabled, 'Activer Plex')}</div>
      <dl class="srv-dl src-dl">${p.uri ? `<dt>Adresse</dt><dd><code class="sel-text">${esc(p.uri)}</code></dd>` : ''}
        <dt>Fonctions</dt><dd class="set-faint">Toutes les fonctions Plex : stations, mixes, analyse sonique, forme d’onde, nivellement Plex, bibliothèques partagées par vos amis.</dd></dl>
      <div class="set-actions">${isHome ? btn('data-src="plex-ping"', 'Tester', 'clock', 'sm ghost') : ''}${p.has_account ? btn('data-src="plex-server"', 'Changer de serveur', 'server') : ''}${btn('data-src="plex-logout"', 'Se déconnecter', 'logout')}</div></div>`;
  }
  /* gregoarr « une seule connexion » : ce que la clé de l'appareil ouvre (greg_features), une ligne
     par fonction. Une fonction que le serveur ne propose pas à ce compte n'est pas montrée. */
  let GREG = [];
  const loadGreg = async (now = false) => { try { GREG = await invoke('greg_features', { refreshNow: now }); } catch { GREG = []; } };
  const FN = {
    library: ['Musique', 'Ses albums, artistes et playlists dans votre bibliothèque.'],
    video: ['Films et séries', 'Sa bibliothèque vidéo, avec la reprise de lecture.'],
    plays: ['Envoyer mes écoutes', 'Chaque titre écouté dans Larsen, quelle que soit sa source, rejoint votre historique.'],
    daily: ['Découvertes du jour', 'La playlist préparée chaque matin, à l’accueil.'],
    weekly: ['Découvertes de la semaine', 'La playlist préparée chaque lundi, à l’accueil.'],
    acquire: ['Recherche et téléchargements', 'La recherche propose aussi ce qui manque à vos serveurs ; gregoarr peut le télécharger.'],
  };
  function fnRows(s) {
    const g = s.enabled && GREG.find((x) => x.id === s.id);
    const rows = g ? g.switches.filter((w) => w.available && FN[w.key]) : [];
    if (!rows.length) return '';
    return `<div class="src-fn"><p class="set-faint">Tout ce que ce serveur apporte arrive avec cette connexion. Chaque fonction se coupe séparément.</p>
      ${rows.map((w) => `<div class="src-fn-row"><div><b>${FN[w.key][0]}</b><small>${FN[w.key][1]}</small></div>${sw(`data-src="fn" data-id="${esc(s.id)}" data-key="${w.key}"`, w.on, FN[w.key][0])}</div>`).join('')}</div>`;
  }
  function subCard(s) {
    const x = S.servers[s.id] || {};
    const st = !s.enabled ? 'disabled' : s.no_music ? x.rawStatus : x.status;
    const txt = !s.enabled ? 'Désactivée' : st === 'offline' ? 'Hors ligne' : st === 'online' ? `En ligne · ${x.local ? 'réseau local' : 'Internet'}${x.latency_ms ? ` · ${x.latency_ms} ms` : ''}` : 'État inconnu';
    const kind = [x.server_type ? x.server_type.charAt(0).toUpperCase() + x.server_type.slice(1) : '', x.server_version].filter(Boolean).join(' ');
    const ext = x.extensions || [];
    const folders = x.folders || [];
    const greg = s.gregoarr || x.server_type === 'gregoarr';
    const relink = !!x.revoked && !!s.gregoarr && s.enabled;
    return `<div class="mc-srv src-card${s.enabled && st !== 'offline' ? '' : ' off'}">
      <div class="mc-head"><span class="set-dot ${dot(st)}"></span><span class="src-ic sm">${I.subsonic}</span><b>${esc(s.name)}</b><span class="set-faint">${esc(kind || 'Subsonic')}${x.open_subsonic ? ' · OpenSubsonic' : ''}</span>
        <span class="mc-sp"></span><span class="mc-st" title="${esc(x.error || '')}">${esc(txt)}</span>${sw(`data-src="toggle" data-id="${esc(s.id)}"`, s.enabled, `Activer ${s.name}`)}</div>
      <dl class="srv-dl src-dl"><dt>Adresse</dt><dd><code class="sel-text">${esc(s.url)}</code></dd>
        <dt>Connexion</dt><dd>${s.auth === 'apikey' ? `${I.key}${relink ? 'Autorisation retirée' : greg ? 'Appareil autorisé dans gregoarr' : 'Clé d’API'}` : `${esc(s.username)} · jeton salé`}${relink ? '' : '<span class="set-faint">secret dans le trousseau du système</span>'}</dd>
        ${folders.length > 1 ? `<dt>Dossiers</dt><dd>${folders.map((f) => esc(f.name)).join(' · ')}</dd>` : ''}
        ${window.OndeVideo?.sourceRow(s.id) || ''}
        ${relink ? '<dt>Erreur</dt><dd class="src-err">Cet appareil n’est plus autorisé dans gregoarr.</dd>' : x.error && st === 'offline' ? `<dt>Erreur</dt><dd class="src-err">${esc(x.error)}</dd>` : ''}
        ${ext.length ? `<dt>Extensions</dt><dd class="set-faint">${ext.map(esc).join(' · ')}</dd>` : ''}</dl>
      ${fnRows(s)}
      <div class="set-actions">${relink ? btn(`data-src="relink" data-id="${esc(s.id)}"`, 'Se reconnecter', 'key', 'sm primary') : ''}${btn(`data-src="test" data-id="${esc(s.id)}"${busy.has(s.id) ? ' disabled' : ''}`, busy.has(s.id) ? 'Test…' : 'Tester', 'clock', 'sm ghost')}
        ${btn(`data-src="edit" data-id="${esc(s.id)}"`, 'Modifier', 'edit')}${btn(`data-src="remove" data-id="${esc(s.id)}"`, 'Retirer', 'trash')}</div></div>`;
  }
  function body() {
    const src = OndeSub.sources();
    const subs = src.subsonic || [];
    const opts = [...(src.plex?.configured && src.plex.enabled ? [['', 'Plex']] : []), ...subs.filter((s) => s.enabled).map((s) => [s.id, s.name])];
    const def = opts.some(([k]) => k === src.default_source) ? src.default_source : opts[0]?.[0] ?? '';
    let h = `<div class="mc-bar"><span class="set-faint">${plural((src.plex?.configured ? 1 : 0) + subs.length, 'source')}</span>
      <span class="mc-sp"></span>${btn('data-src="refresh"', 'Actualiser', 'refresh')}${btn('data-src="add"', 'Ajouter une source', 'plus', 'sm primary')}</div>`;
    h += plexCard(src) + subs.map(subCard).join('');
    if (opts.length > 1) {
      h += `<div class="set-row"><div class="set-lbl"><div class="set-t">Source au démarrage</div><p>La bibliothèque ouverte au lancement de Larsen. Avec Plex, l’accueil d’une source Subsonic montre ses listes d’albums (ajouts, écoutes, favoris…).</p></div>
        <div class="set-ctl"><div class="seg set-seg">${opts.map(([k, l]) => `<button class="${k === def ? 'on' : ''}" data-src="default" data-id="${esc(k)}">${esc(l)}</button>`).join('')}</div></div></div>`;
    }
    h += '<p class="set-note set-faint">Sur les titres d’une source Subsonic, Larsen ne propose que ce que le serveur sait faire : recherche, listes d’albums, titres similaires, meilleurs titres, favoris, notes, playlists, paroles, ReplayGain. Les stations, mixes, l’analyse sonique et la forme d’onde restent propres à Plex.</p>';
    return h;
  }
  function settingsSection() {
    if (Date.now() - (OndeSub.loadedAt || 0) > 60_000) setTimeout(() => OndeSub.load(false), 0);
    loadGreg().then(paint);
    return `<div id="srcBody">${body()}</div>`;
  }
  function paint() { const el = document.getElementById('srcBody'); if (el) el.innerHTML = body(); }

  /* ── Boîte « Ajouter une source » / « Modifier » (style des boîtes de dialogue de playlists.js) ── */
  function modal(title, inner) {
    closeMenu();
    const w = document.createElement('div');
    w.className = 'dlg-scrim';
    w.innerHTML = `<div class="dlg src-dlg" role="dialog" aria-modal="true" aria-label="${esc(title)}"><h2>${esc(title)}</h2><div class="src-dlg-body">${inner}</div>
      <div class="dlg-actions"><button type="button" class="btn-pill" data-dlg="no">Fermer</button></div></div>`;
    document.body.append(w);
    const close = () => { w.classList.add('out'); setTimeout(() => w.remove(), 200); };
    $('[data-dlg="no"]', w).addEventListener('click', close);
    w.addEventListener('pointerdown', (e) => { if (e.target === w) close(); });
    w.addEventListener('keydown', (e) => { e.stopPropagation(); if (e.key === 'Escape') close(); });
    w.addEventListener('contextmenu', (e) => e.stopPropagation());
    return { w, close, body: $('.src-dlg-body', w) };
  }
  function addDialog() {
    const plex = OndeSub.sources().plex;
    const m = modal('Ajouter une source', `<div class="src-choices">
      ${plex?.configured ? '' : `<button class="src-choice" data-add="plex"><span class="src-ic">${I.plexMark}</span><span><b>Plex</b><small>Connexion avec votre compte, dans le navigateur</small></span>${I.fwd}</button>`}
      <button class="src-choice" data-add="gregoarr"><span class="src-ic">${I.gregoarr}</span><span><b>gregoarr</b><small>Musique, films et séries : connexion avec votre compte, dans le navigateur</small></span>${I.fwd}</button>
      <button class="src-choice" data-add="subsonic"><span class="src-ic">${I.subsonic}</span><span><b>Subsonic / OpenSubsonic</b><small>Navidrome, Gonic, Airsonic… adresse et identifiants</small></span>${I.fwd}</button></div>`);
    m.body.addEventListener('click', (e) => {
      const b = e.target.closest('[data-add]');
      if (!b) return;
      if (b.dataset.add === 'plex') { m.close(); pauseForAuth(); showAuth('start'); return; }
      if (b.dataset.add === 'gregoarr') {
        m.body.innerHTML = '<div class="gl-box"></div>';
        return bindLink($('.gl-box', m.body), { onDone: async (v) => { toast(`Source « ${v.name} » ajoutée`); m.close(); await afterChange(); } });
      }
      m.body.innerHTML = formHtml();
      bindForm($('.ss-form', m.body), { onDone: async (v) => { toast(`Source « ${v.name} » ajoutée`); m.close(); await afterChange(); } });
    });
  }
  /* Lien « Lire dans Larsen » vers un serveur que Larsen ne connaît pas (ui/open.js) : rien n'est
     lancé, aucune requête ne part avant que la personne ait lu l'adresse et choisi « Connecter ». */
  function connectDialog({ host, server, insecure, onDone }) {
    const m = modal('Connecter ce serveur ?', `<p class="gl-lead">Ce lien veut ouvrir un contenu d’un serveur auquel Larsen n’est pas connecté :</p>
      <div class="oc-host">${esc(host)}</div>
      ${insecure ? '<div class="ss-result err">Cette adresse est en http, hors de votre réseau local : la connexion ne serait pas chiffrée.</div>' : ''}
      <p class="ss-note">Ne connectez qu’un serveur que vous connaissez. Rien n’est lu tant que vous ne l’avez pas autorisé dans votre navigateur.</p>
      <div class="ss-actions"><button type="button" class="btn-primary" data-oc="yes">Connecter</button></div>`);
    $('[data-oc="yes"]', m.body).addEventListener('click', () => {
      m.body.innerHTML = '<div class="gl-box"></div>';
      bindLink($('.gl-box', m.body), { preset: server, onDone: async (v) => {
        toast(`Source « ${v.name} » ajoutée`); m.close(); await afterChange();
        // L'adresse a pu être corrigée après un échec : l'action ne reprend que sur le serveur du lien.
        let same = false; try { same = new URL(v.url).origin === server; } catch { /* adresse illisible */ }
        if (same) onDone?.(v);
      } });
    });
  }
  // Clé retirée dans gregoarr (ou refusée) : nouvelle autorisation, pour la même source.
  function relinkDialog(s) {
    const m = modal(`Se reconnecter à « ${s.name} »`, '<div class="gl-box"></div>');
    bindLink($('.gl-box', m.body), { id: s.id, onCancel: m.close, onDone: async () => { toast('Source reconnectée'); m.close(); OndeSub.drop(s.id); await afterChange(); } });
  }
  function editDialog(s) {
    const m = modal(`Modifier « ${s.name} »`, formHtml(s));
    bindForm($('.ss-form', m.body), { id: s.id, onDone: async () => { toast('Source modifiée'); m.close(); OndeSub.drop(s.id); await afterChange(); } });
  }
  async function afterChange() {
    await OndeSub.load(true);
    await loadGreg();
    if (window.OndeMulti?.enabled()) await OndeMulti.load(false);
    window.OndeVideo?.refresh(true); // une source gregoarr ajoutée ou retirée : films et séries suivent
    paint(); renderSections();
  }

  document.addEventListener('click', async (e) => {
    const b = e.target.closest('#srcBody [data-src]');
    if (!b || b.disabled) return;
    e.stopPropagation();
    const a = b.dataset.src, id = b.dataset.id;
    const s = OndeSub.list().find((x) => x.id === id);
    if (a === 'refresh') { b.disabled = true; await OndeSub.load(true); await loadGreg(true); return paint(); }
    if (a === 'fn' && s) {
      const key = b.dataset.key, on = b.getAttribute('aria-checked') !== 'true';
      if (key === 'library' && !on && id === S.home) return toast('C’est la source ouverte au démarrage : choisissez-en une autre d’abord.');
      try { await invoke('greg_switch', { id, key, on }); } catch (err) { return toast(String(err)); }
      if (key === 'library') { if (!on && S.browse === id) window.OndeMulti?.switchTo(S.home); await afterChange(); }
      else { await loadGreg(); if (key === 'video') window.OndeVideo?.refresh(true); paint(); }
      return toast(`${FN[key]?.[0] || 'Fonction'} : ${on ? 'activé' : 'coupé'}`);
    }
    if (a === 'add') return addDialog();
    if (a === 'edit' && s) return editDialog(s);
    if (a === 'relink' && s) return relinkDialog(s);
    if (a === 'test' && s) {
      busy.add(id); paint();
      await OndeSub.load(true);
      busy.delete(id); paint();
      const x = S.servers[id] || {};
      return toast(x.status === 'online' ? `« ${s.name} » répond en ${x.latency_ms} ms` : `« ${s.name} » ne répond pas`);
    }
    if (a === 'default') {
      try { await invoke('sources_set', { patch: { default_source: id } }); } catch (err) { return toast(String(err)); }
      OndeSub.sources().default_source = id; paint();
      if (isSubSrv(id) && S.browse !== id) window.OndeMulti?.switchTo(id, 'all');
      else if (!id && S.browse !== S.home) window.OndeMulti?.switchTo(S.home);
      return toast('Source au démarrage enregistrée');
    }
    if (a === 'toggle') {
      const on = b.getAttribute('aria-checked') !== 'true';
      try { await invoke('sources_set', { patch: { id, enabled: on } }); } catch (err) { return toast(String(err)); }
      // La source d'accueil (ou Plex) change : on relance l'app proprement.
      if (id === S.home || id === 'plex' || (on && !S.server)) { saveQueue(); return setTimeout(() => location.reload(), 150); }
      if (!on && S.browse === id) window.OndeMulti?.switchTo(S.home);
      await afterChange();
      return toast(on ? 'Source activée' : 'Source désactivée');
    }
    if (a === 'remove' && s) {
      const ok = await window.OndePlaylists?.dialog({ title: `Retirer « ${s.name} » ?`, ok: 'Retirer', danger: true,
        text: 'La source est retirée de Larsen et son mot de passe effacé du trousseau. Rien n’est supprimé sur le serveur.' });
      if (!ok) return;
      try { await invoke('sources_remove', { id }); } catch (err) { return toast(String(err)); }
      await window.OndeOffline?.askPurge((e) => e.server === `ss:${id}` || e.server === `greg:${id}`, `« ${s.name} »`);
      toast(`Source « ${s.name} » retirée`);
      if (id === S.home) { saveQueue(); return location.reload(); }
      if (S.browse === id) window.OndeMulti?.switchTo(S.home);
      P.queue = P.queue.filter((t) => t._srv !== id || t === P.cur); P.original = P.original.filter((t) => t._srv !== id || t === P.cur); P.i = Math.max(0, P.queue.indexOf(P.cur));
      renderQueue(); saveQueue();
      return afterChange();
    }
    if (a === 'plex-ping') {
      try { const t0 = performance.now(); await invoke('plex_get', { path: '/identity' }); plexPing = `${Math.round(performance.now() - t0)} ms`; } catch (err) { plexPing = 'injoignable'; }
      return paint();
    }
    if (a === 'plex-server') { pauseForAuth(); return chooseServer(); }
    if (a === 'plex-logout') {
      const ok = await window.OndePlaylists?.dialog({ title: 'Se déconnecter de Plex ?', ok: 'Se déconnecter', danger: true,
        text: OndeSub.list().length ? 'Larsen continuera avec vos sources Subsonic.' : 'Vous pourrez vous reconnecter ou ajouter une autre source.' });
      if (ok) logout();
    }
  }, true);

  window.OndeSources = { welcome, subsonicForm, gregoarrForm, offline, settingsSection, paint, addDialog, connectDialog, formHtml, bindForm };
})();
