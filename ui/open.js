'use strict';
/* ───────────────────── Larsen — liens « Lire dans Larsen » ─────────────────────
   larsen://play?server=…&type=…&id=…[&t=…]  lance la lecture ; larsen://open?…  affiche la fiche.
   Rust (src/open.rs) valide le lien et cherche la source de même origine ; la page ne reçoit
   qu'une demande déjà vérifiée : { request: { action, server, host, type, id, t, insecure }, source }.
   • Source connue et active : l'action part aussitôt.
   • Source inconnue : rien n'est lancé ni demandé à ce serveur. Une boîte montre son adresse et
     propose de le connecter (« Se connecter avec gregoarr ») ; l'action reprend ensuite.
   Chargé après sources.js, video.js et subsonic.js. */
(() => {
  const VIDEO = new Set(['movie', 'episode', 'show']);
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  async function until(test, secs) { for (let k = 0; k < secs * 4 && !test(); k++) await sleep(250); return !!test(); }

  // La vidéo passe par le serveur vidéo actif : c'est la source du lien qui doit l'être.
  async function videoOn(src) {
    let st = await invoke('video_status', { refresh: false });
    if (!st.servers?.some((s) => s.source === src.id)) st = await invoke('video_status', { refresh: true });
    const srv = st.servers?.find((s) => s.source === src.id);
    if (!srv?.available) throw new Error(srv?.forbidden ? `Votre compte n’a pas accès aux films et séries de « ${src.name} ».` : `« ${src.name} » ne sert pas de films ni de séries.`);
    if (st.off) throw new Error('Les films et séries sont désactivés (Réglages › Vidéo).');
    if (st.active !== src.id) await invoke('video_set', { patch: { source: src.id } });
    await OndeVideo.refresh(false);
  }

  // Un film occupe la fenêtre : il passe en incrustation pour laisser voir la page ou la boîte.
  const reveal = () => { if (document.documentElement.classList.contains('v-full')) ACTIONS['v-pip']?.(); };

  async function run(q, src) {
    const play = q.action === 'play';
    if (!play) reveal();
    if (VIDEO.has(q.type)) {
      const id = Number(q.id);
      await videoOn(src);
      if (q.type === 'show') return go('show', id);
      if (play) return OndeVideo.play({ type: q.type, id, startMs: q.t ?? null });
      if (q.type === 'movie') return go('movie', id);
      const ep = await invoke('video_get', { endpoint: `episodes/${id}`, params: [] });
      const show = Number(ep?.show?.id ?? ep?.showId);
      if (!(show > 0)) throw new Error('Épisode introuvable.');
      return go('show', show);
    }
    if (!await until(() => S.section, 60)) throw new Error('La bibliothèque n’est pas prête.');
    if (q.type === 'album') {
      if (!play) return go('album', ref(q.id, src.id));
      const tracks = await OndeSub.albumTracks(src.id, q.id);
      if (!tracks.length) throw new Error('Album introuvable.');
      return start(tracks, q.t);
    }
    const t = await OndeSub.song(src.id, q.id);
    if (!t?.ratingKey) throw new Error('Titre introuvable.');
    if (play) return start([t], q.t);
    if (!t.parentRatingKey) throw new Error('Album introuvable.');
    go('album', ref(t.parentRatingKey, src.id));
  }
  // Position de départ : seulement si elle tombe dans le premier titre.
  function start(tracks, t) {
    playTracks(tracks, 0);
    const d = Number(tracks[0].duration) || 0;
    if (t > 0 && d > 0 && t < d) P.restorePos = t / 1000;
  }

  async function act(q, src) {
    try { await run(q, src); } catch (e) { toast(String(e?.message || e)); }
  }

  async function handle(o) {
    if (!o) return;
    if (o.error || !o.request) return toast(o.error || 'Lien Larsen invalide');
    const q = o.request;
    await until(() => S.section || OndeSub.loadedAt, 60);
    if (o.source?.enabled) return act(q, o.source);
    if (o.source) return toast(`La source « ${o.source.name} » est désactivée (Réglages › Sources).`);
    reveal();
    OndeSources.connectDialog({
      host: q.host, server: q.server, insecure: q.insecure,
      onDone: (v) => act(q, { id: v.id, name: v.name }),
    });
  }

  const take = () => invoke('open_take').then(handle).catch(() => {});
  window.__TAURI__?.event?.listen?.('onde://open', take);
  take();
  window.OndeOpen = { handle };
})();
