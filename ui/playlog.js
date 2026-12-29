/* Larsen — journal de lecture (Réglages › Journal de lecture) : derniers événements du lecteur,
   pour comprendre un blocage. Gardé en mémoire seulement, 300 lignes au plus. Jamais d'adresse
   complète (le jeton Plex y figure) : les appelants ne donnent que des mots.
   API : window.OndePlayLog = { log, lines, text } */
(() => {
  const MAX = 300, lines = [];
  const two = (n) => String(n).padStart(2, '0');
  const stamp = (d = new Date()) => `${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}`;
  // Par prudence : tout ce qui ressemble à une adresse est retiré.
  const clean = (s) => String(s).replace(/\S*:\/\/\S*/g, '[adresse]').slice(0, 300);
  function log(text) {
    lines.push(`${stamp()}  ${clean(text)}`);
    if (lines.length > MAX) lines.splice(0, lines.length - MAX);
    if (typeof document !== 'undefined') document.dispatchEvent(new CustomEvent('onde:playlog'));
  }
  const api = { log, lines: () => lines.slice(), text: (version) => [`Larsen ${version || ''}`.trim(), ...lines].join('\n'), clean, stamp };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else window.OndePlayLog = api;
})();
