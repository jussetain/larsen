# Brancher un système de recommandations sur Larsen

Larsen affiche à l'accueil, dans « Pour toi », les playlists que te proposent tes services de
recommandations. Trois types de sources sont prévus (Réglages › Recommandations ; gregoarr se
branche dans Réglages › Intégrations › Service musical, interrupteur « Découvertes du jour ») :

| Type | Ce que Larsen lit | Authentification |
| --- | --- | --- |
| **gregoarr** | `GET {adresse}/api/music/daily` (format natif, voir plus bas) | en-tête `X-Api-Key` (clé du Service musical) |
| **ListenBrainz** | les playlists « created for » de l'utilisateur (Weekly Jams, Weekly Exploration…) | jeton facultatif |
| **URL JSPF** | n'importe quelle adresse qui renvoie du **JSPF** | en-tête facultatif, nom au choix |

Le type **URL JSPF** permet à n'importe quel système (le tien, un script, un fichier statique sur un
serveur web…) de proposer des playlists à Larsen. Ce document décrit ce format.

Une playlist peut aussi être importée une fois, sans source : « Importer une playlist… » (Réglages ›
Recommandations, ou page Playlists) accepte JSPF, XSPF, M3U/M3U8 et CSV.

## Le format : JSPF

[JSPF](https://www.xspf.org/jspf) est la version JSON de XSPF, le format ouvert de playlists
qu'utilisent aussi MusicBrainz et ListenBrainz. Larsen accepte, à la racine du document :

- une playlist : `{"playlist": {…}}` ;
- une liste de playlists : `{"playlists": [{"playlist": {…}}, …]}` (forme des réponses de ListenBrainz) ;
- un tableau de l'une ou l'autre forme : `[{"playlist": {…}}, …]` ;
- un objet playlist nu (`{"title": …, "track": […]}`).

Une réponse `204 No Content` (ou un corps vide) signifie « rien à proposer pour l'instant ».

### Champs lus

Playlist :

| Champ | Utilisation |
| --- | --- |
| `title` | titre affiché |
| `identifier` | identifiant stable de la playlist (texte ou tableau) ; pour une URL `…/playlist/<id>`, le dernier segment. Sert au cache : garde-le identique tant que la playlist ne change pas |
| `annotation` | description (le HTML est réduit à du texte) |
| `image` | pochette de repli si aucun titre n'est retrouvé |
| `track` | les titres, dans l'ordre |

Titre (`track[]`) :

| Champ | Utilisation |
| --- | --- |
| `title` | **obligatoire** (un titre sans `title` est ignoré) |
| `creator` | artiste |
| `album` | album (aide à départager) |
| `duration` | durée en **millisecondes** (aide à départager) |
| `identifier` | texte ou tableau ; un MBID d'enregistrement MusicBrainz (`https://musicbrainz.org/recording/<mbid>`) est utilisé pour retrouver le titre |
| `image` | pochette de repli si le titre n'est pas retrouvé |

Tout autre champ est ignoré. Les valeurs `null`, les nombres écrits en texte et les extensions en
objet ou en tableau d'objets sont acceptés.

### Extension Larsen (facultative)

Dans `extension`, sous la clé `https://github.com/jussetain/larsen/jspf`, en objet (ou en tableau
d'objets, comme le prévoit XSPF : ils sont fusionnés).

Au niveau de la playlist :

| Champ | Type | Effet |
| --- | --- | --- |
| `availableAt` | date ISO 8601 | la playlist n'est affichée qu'à partir de cette date (elle apparaît d'elle-même à l'heure dite) |
| `seeds` | tableau de textes | « D'après … » sous le titre |

Au niveau d'un titre :

| Champ | Type | Effet |
| --- | --- | --- |
| `because` | texte | « d'après … » sous le titre (par exemple le morceau qui a inspiré la recommandation) |
| `plex` | `{ "server": "<machineIdentifier>", "ratingKey": "<clé>", "serverName": "<nom>" }` | emplacement exact du titre sur un serveur Plex (celui de l'utilisateur ou d'un ami) : Larsen le lit directement, sans recherche |
| `kept` | booléen | état initial de « Garder » |
| `keepUrl` | URL absolue ou relative à l'adresse de la source | active « Garder » pour ce titre (voir plus bas) |
| `position` | entier | position à afficher (sinon l'ordre du tableau) |

## Exemple complet

```json
{
  "playlists": [
    {
      "playlist": {
        "title": "Pour toi ce soir",
        "identifier": "https://reco.example/playlist/2026-12-17",
        "annotation": "Choisie d'après tes écoutes de la semaine.",
        "extension": {
          "https://github.com/jussetain/larsen/jspf": {
            "availableAt": "2026-12-17T18:00:00+01:00",
            "seeds": ["Air – La femme d'argent", "Phoenix – 1901"]
          }
        },
        "track": [
          {
            "title": "Digital Love",
            "creator": "Daft Punk",
            "album": "Discovery",
            "duration": 301000,
            "identifier": ["https://musicbrainz.org/recording/00000000-0000-4000-8000-000000000001"],
            "extension": {
              "https://github.com/jussetain/larsen/jspf": {
                "because": "Air – La femme d'argent",
                "plex": { "server": "0123456789abcdef0123456789abcdef01234567", "ratingKey": "48213", "serverName": "Maison" },
                "keepUrl": "/api/playlists/2026-12-17/tracks/1/keep",
                "kept": false
              }
            }
          },
          {
            "title": "Lisztomania",
            "creator": "Phoenix",
            "duration": 241000
          }
        ]
      }
    }
  ]
}
```

Le strict minimum :

```json
{ "playlist": { "title": "Ma sélection", "track": [ { "title": "Teardrop", "creator": "Massive Attack" } ] } }
```

## Authentification

Pour une source « URL JSPF », Larsen envoie, si tu le configures, **un** en-tête dont tu choisis le
nom et la valeur : `Authorization` avec `Bearer <jeton>`, `X-Api-Key` avec une clé, etc. La valeur est
gardée dans le trousseau du système (Gestionnaire d'identification Windows, Trousseau macOS, Secret
Service sous Linux), jamais dans un fichier ni dans l'interface. Larsen ne suit pas d'authentification
interactive (OAuth, cookies).

Réponses comprises : `2xx` (contenu ou vide), `204`, `401`/`403` (« accès refusé »), `404`, `429`
(« trop de requêtes »), autres codes affichés tels quels. Une source en erreur est signalée dans
Réglages › Recommandations, sans empêcher les autres de s'afficher.

## « Garder »

Si un titre porte `keepUrl`, Larsen affiche une épingle « Garder ». Un clic envoie :

```
PUT <keepUrl>
Content-Type: application/json
<en-tête d'authentification de la source>

{"kept": true}
```

(`{"kept": false}` pour ne plus garder). `2xx` = accepté ; `404` = « ce titre n'est plus dans la
playlist » ; toute autre réponse annule le changement à l'écran. Par sécurité, `keepUrl` doit être
sur la **même origine** (schéma, hôte, port) que l'adresse de la source, puisque Larsen y envoie
l'en-tête d'authentification : sinon il est ignoré.

## Ce que fait Larsen

1. **Lecture** : au lancement, puis au retour de la fenêtre au premier plan (au plus toutes les
   5 minutes). Toutes les sources actives sont lues en parallèle ; chacune a 60 secondes.
2. **Ordre** : la playlist du jour de gregoarr en premier, puis les sources dans l'ordre des Réglages,
   puis l'ordre des playlists dans la réponse. Une seule playlist disponible : grande carte à
   l'accueil ; plusieurs : rangée « Pour toi ».
3. **Résolution des titres**, dans cet ordre :
   - `plex` fourni et serveur connu (le tien, ou celui d'un ami qui le partage avec ton compte) :
     lecture directe du titre (6 requêtes à la fois au plus, résultats gardés en mémoire par playlist) ;
   - sinon, recherche dans toutes tes sources (Plex, bibliothèques d'amis cochées, Subsonic) : MBID,
     puis artiste + titre (+ durée), puis une comparaison plus souple (sans « feat. », parenthèses ni
     ponctuation) ;
   - introuvable : le titre est grisé et sauté à la lecture.
4. Les titres retrouvés sont des titres ordinaires : lecture, notes, « J'aime », historique d'écoute,
   ajout à une playlist. « Enregistrer comme playlist » crée une playlist sur ta source principale
   avec les titres qui s'y trouvent (une playlist ne mélange pas les serveurs : les titres venus
   d'amis ou d'une autre source sont laissés de côté, Larsen le dit avant de créer).

## ListenBrainz

Larsen utilise l'API publique de ListenBrainz (`https://api.listenbrainz.org`) :

- `GET /1/user/{utilisateur}/playlists/createdfor?count=25` : la liste des playlists créées pour
  l'utilisateur (sans leurs titres). Larsen garde la plus récente de chaque famille
  (`extension["https://musicbrainz.org/doc/jspf#playlist"].additional_metadata.algorithm_metadata.source_patch` :
  `weekly-jams`, `weekly-exploration`…), quatre au plus ;
- `GET /1/playlist/{mbid}` : le contenu JSPF de chacune, lu une fois puis gardé en mémoire (le
  contenu d'une playlist ne change pas : un rafraîchissement ne coûte qu'une requête).

Ces playlists sont publiques : le jeton (Réglages de ListenBrainz) est facultatif ; s'il est fourni,
il est envoyé en `Authorization: Token <jeton>`. Larsen respecte la consigne d'au plus une requête
par seconde, s'identifie par son `User-Agent`, et s'arrête au premier `429`.

## gregoarr (format natif)

`GET /api/music/daily` (en-tête `X-Api-Key`) renvoie `204` (pas encore de playlist) ou :

```json
{
  "id": 123, "title": "Découvertes du jour", "availableAt": "2026-12-17T09:00:00+01:00",
  "seeds": ["Artiste – Titre"],
  "tracks": [
    { "position": 1, "title": "…", "artist": "…", "album": "…", "duration": 214, "cover": "https://…",
      "because": "Artiste – Titre", "kept": false,
      "source": { "server": "<machineIdentifier>", "serverName": "Maison", "ratingKey": "48213", "owned": true } }
  ]
}
```

(`duration` en secondes ; `source` peut être `null` ; les positions peuvent avoir des trous.)
« Garder » : `PUT /api/music/playlists/{id}/tracks/{position}` avec `{"kept": bool}`. Ce format est
aussi accepté par une source « URL JSPF » (sans « Garder »).

## Fichiers importés

| Format | Ce qui est lu |
| --- | --- |
| JSPF (`.jspf`, `.json`) | comme ci-dessus (première playlist du document) |
| XSPF (`.xspf`) | `title` de la playlist ; pour chaque `track` : `title`, `creator`, `album`, `duration` (ms), `identifier` (MBID) |
| M3U / M3U8 | `#PLAYLIST:` (titre), `#EXTINF:<durée>,Artiste - Titre` ; sans `#EXTINF`, le nom du fichier (`01 - Artiste - Titre.flac`) |
| CSV | séparateur `,` `;` ou tabulation ; en-tête reconnu (`artist`/`artiste`, `title`/`titre`/`track name`, `album`, `duration`/`durée` en secondes, `mm:ss` ou `… (ms)`) ; sans en-tête : `artiste, titre, album` |

5 Mo au plus. Un fichier importé reste disponible jusqu'à la fermeture de Larsen ; « Enregistrer
comme playlist » le conserve sur ta source principale.
