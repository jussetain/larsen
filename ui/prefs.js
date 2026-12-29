'use strict';
/* Larsen — préférences d'interface (localStorage « onde.prefs »).
   Chargé dans <head>, avant tout le reste : applique tout de suite les classes
   d'apparence sur <html> (ambiance, animations, densité, accueil) pour éviter un
   flash au démarrage. Les réglages audio restent dans OndeEngine (« onde.audio »),
   les réglages système côté Rust (system.json).

   API : OndePrefs.get(k), OndePrefs.all(), OndePrefs.set(patch), OndePrefs.on(fn) */
(() => {
  const KEY = 'onde.prefs';
  const DEFAULTS = {
    theme: 'system',          // system | light | dark
    ambient: 'normal',        // off | subtle | normal | intense
    motion: 'normal',         // normal | reduced
    accentMode: 'cover',      // cover | fixed
    accentColor: '#f0b23c',
    compact: false,
    hero: true,               // message d'accueil sur la page d'accueil
    defaultSection: '',       // '' = la dernière bibliothèque ouverte
    defaultAlbumSort: '',     // '' = le dernier tri choisi
    hiddenShelves: [],        // titres des rayons masqués sur l'accueil
    resume: true,             // restaurer la file et la position au démarrage
    autoplay: false,          // … et relancer la lecture
    logoPalette: 'mire',      // couleurs du logo : mire | actuelle (« Braise ») | salle | lagon | framboise | vumetre | cobalt
    logoTrait: 'plein',       // plein | fils | trois
    logoMode: 'system',       // system | light | dark
    recoHint: true,           // accueil : la carte qui explique l'absence de découvertes
    lrclib: false,            // compléter les paroles avec LRCLIB (service tiers) quand Plex n'en a pas
  };
  const ENUMS = { theme: ['system', 'light', 'dark'], ambient: ['off', 'subtle', 'normal', 'intense'], motion: ['normal', 'reduced'], accentMode: ['cover', 'fixed'],
    logoPalette: ['mire', 'actuelle', 'salle', 'lagon', 'framboise', 'vumetre', 'cobalt'], logoTrait: ['plein', 'fils', 'trois'], logoMode: ['system', 'light', 'dark'] };
  const state = (() => {
    let s = {};
    try { s = JSON.parse(localStorage.getItem(KEY) || '{}') || {}; } catch { s = {}; }
    const out = { ...DEFAULTS, ...s };
    if (/^#f2b134$/i.test(out.accentColor)) out.accentColor = DEFAULTS.accentColor;   // ancien jaune par défaut
    for (const [k, vals] of Object.entries(ENUMS)) if (!vals.includes(out[k])) out[k] = DEFAULTS[k];
    if (!/^#[0-9a-f]{6}$/i.test(out.accentColor)) out.accentColor = DEFAULTS.accentColor;
    if (!Array.isArray(out.hiddenShelves)) out.hiddenShelves = [];
    return out;
  })();
  const subs = new Set();
  // Thème affiché : le choix, ou celui du système.
  const sysLight = window.matchMedia ? matchMedia('(prefers-color-scheme: light)') : null;
  const theme = () => (state.theme === 'system' ? (sysLight?.matches ? 'light' : 'dark') : state.theme);

  function apply() {
    const h = document.documentElement;
    h.dataset.theme = theme();
    h.dataset.ambient = state.ambient;
    h.classList.toggle('reduce-motion', state.motion === 'reduced');
    h.classList.toggle('compact', !!state.compact);
    h.classList.toggle('no-hero', !state.hero);
  }
  function set(patch) {
    Object.assign(state, patch);
    try { localStorage.setItem(KEY, JSON.stringify(state)); } catch { /* quota */ }
    apply();
    subs.forEach((fn) => { try { fn(patch, state); } catch (e) { console.error(e); } });
  }
  apply();
  // Le système change de thème : on suit, et on prévient comme pour un réglage.
  sysLight?.addEventListener?.('change', () => { if (state.theme !== 'system') return; apply(); subs.forEach((fn) => { try { fn({ theme: 'system' }, state); } catch (e) { console.error(e); } }); });
  window.OndePrefs = {
    theme,
    DEFAULTS,
    get: (k) => (Array.isArray(state[k]) ? state[k].slice() : state[k]),
    all: () => ({ ...state, hiddenShelves: state.hiddenShelves.slice() }),
    set,
    on: (fn) => { subs.add(fn); return () => subs.delete(fn); },
  };
})();
