'use strict';
/* ───────── Larsen · mises à jour intégrées ─────────
   Vérifie la dernière release GitHub (src/update.rs, paquets signés) au lancement puis
   toutes les 6 h, sauf si l'option est coupée (Réglages › À propos). Si une version plus
   récente existe : bandeau « Larsen X est disponible » → Nouveautés / Installer et redémarrer.
   Sous Linux avec le .deb, l'installation automatique n'est pas possible : bouton Télécharger. */
(() => {
  const T = window.__TAURI__;
  const call = (cmd, args) => T.core.invoke(cmd, args);
  const REPO = 'https://github.com/jussetain/larsen';
  const PREF = 'onde.autoUpdate';
  const auto = () => localStorage.getItem(PREF) !== '0';
  let info = null, busy = false, lastCheck = 0, lastMsg = '';

  const openUrl = (url) => call('sys_open_url', { url }).catch(() => window.open(url));
  const relUrl = (v) => `${REPO}/releases/tag/v${String(v).replace(/^v/, '')}`;

  function banner() {
    let el = document.getElementById('updBanner');
    if (!info) { el?.remove(); return; }
    if (!el) {
      el = document.createElement('div');
      el.id = 'updBanner';
      el.className = 'upd-banner';
      document.body.append(el);
    }
    el.innerHTML = `<span class="upd-dot"></span><span class="upd-t">Larsen <b>${esc(info.version)}</b> est disponible</span>
      <button class="upd-link" data-upd="notes">Nouveautés</button>
      ${info.can_install
        ? `<button class="btn-pill upd-go" data-upd="install">${busy ? '<span class="upd-prog">Téléchargement…</span>' : 'Installer et redémarrer'}</button>`
        : `<button class="btn-pill upd-go" data-upd="download">Télécharger</button>`}
      <button class="upd-x" data-upd="later" title="Plus tard">${I.x || '×'}</button>`;
  }

  async function check(manual = false) {
    if (busy) return;
    lastCheck = Date.now();
    try {
      info = await call('update_check');
      lastMsg = info ? `Version ${info.version} disponible` : 'Larsen est à jour';
      if (manual && !info) toast('Larsen est à jour');
    } catch (e) {
      lastMsg = String(e);
      if (manual) toast(String(e));
    }
    banner();
    paintRow();
  }

  document.addEventListener('click', async (e) => {
    const b = e.target.closest('[data-upd]');
    if (!b) return;
    e.stopPropagation();
    const a = b.dataset.upd;
    if (a === 'notes') return openUrl(relUrl(info?.version || ''));
    if (a === 'download') return openUrl(relUrl(info?.version || ''));
    if (a === 'later') { info = null; return banner(); }
    if (a === 'check') return check(true);
    if (a === 'auto') { localStorage.setItem(PREF, auto() ? '0' : '1'); return paintRow(); }
    if (a === 'install' && !busy) {
      busy = true; banner();
      try { saveQueue?.(); await call('update_install'); } // l'appli redémarre d'elle-même
      catch (err) { busy = false; toast(String(err)); banner(); }
    }
  }, true);

  T.event?.listen('onde://update', (ev) => {
    const { done, total } = ev.payload || {};
    const p = document.querySelector('#updBanner .upd-prog');
    if (p && total) p.textContent = `Téléchargement… ${Math.round((done / total) * 100)} %`;
  });

  /* Réglages › À propos */
  function settingsRow() {
    return `<h3 class="set-group">Mises à jour</h3>
      <div class="set-row"><div class="set-lbl"><div class="set-t">Vérifier automatiquement</div><p>Au lancement puis toutes les 6 heures, sur les releases GitHub. Les mises à jour sont signées et vérifiées avant installation.</p></div>
        <div class="set-ctl"><button class="sw" role="switch" aria-checked="${auto()}" data-upd="auto" aria-label="Vérifier automatiquement"><i></i></button></div></div>
      <div class="set-row"><div class="set-lbl"><div class="set-t">Rechercher une mise à jour</div><p data-upd-msg>${esc(lastMsg || 'Jamais vérifié depuis le lancement')}</p></div>
        <div class="set-ctl"><button class="btn-pill set-btn sm" data-upd="check">Rechercher</button></div></div>`;
  }
  function paintRow() {
    const sw = document.querySelector('[data-upd="auto"]');
    if (sw) sw.setAttribute('aria-checked', String(auto()));
    const m = document.querySelector('[data-upd-msg]');
    if (m) m.textContent = lastMsg || 'Jamais vérifié depuis le lancement';
  }

  setTimeout(() => { if (auto()) check(); }, 8000);
  setInterval(() => { if (auto() && Date.now() - lastCheck > 6 * 3600e3) check(); }, 10 * 60e3);

  window.OndeUpdater = { check, settingsRow };
})();
