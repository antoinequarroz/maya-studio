# Protocole Suite Media — v1

> Révision 1.1 (novembre 2026) : ajouts compatibles pour Nino, voir
> [besoins-nino.md](besoins-nino.md). Un client v1 continue de fonctionner sans changement.

Ce protocole est le **contrat commun à toutes les apps de la Suite Media** : le Studio,
Nino (régie automatique), les futures apps mobiles de capture et le studio web.
Chaque app expose un serveur WebSocket qui parle exactement ce protocole ; une app
qui veut en piloter une autre s'y connecte comme client.

Ce qui est commun à toutes les apps :

- l'enveloppe des messages (`op`) ;
- la poignée de main (`hello` → `identify` → `identified`) ;
- l'authentification par jeton ;
- le format des réponses et des codes d'erreur ;
- le format des événements ;
- le domaine de requêtes `core` ;
- la découverte (ports par défaut, mDNS).

Ce qui est propre à chaque app : ses domaines de requêtes (`studio.*`, `nino.*`…) et ses événements.

Le code de référence est le crate Rust `crates/suite-protocol`. Toute app de la suite
(Rust, TypeScript, Swift, Kotlin) doit produire et accepter les mêmes JSON.

## Transport

- WebSocket, messages **texte** contenant un objet JSON.
- Encodage UTF-8, noms de champs en `snake_case`, noms de requêtes et d'événements en `PascalCase`.
- Identifiants (scènes, sources…) : UUID v4 en texte. Partout où une requête attend
  une scène ou une source, on peut aussi passer son **nom**.

## Poignée de main

```
serveur → {"op":"hello","app":{"id":"studio","name":"Maya Studio","version":"0.1.0"},
           "protocol":1,"auth_required":true,
           "capabilities":["core","studio.scenes","studio.sources","studio.outputs","studio.encoders","studio.preview",
                           "studio.inputs","studio.audio","studio.mixer"]}

client  → {"op":"identify","token":"…","name":"Nino plateau 1",
           "app":{"id":"nino","name":"Nino","version":"0.3.0"},"events":true}

serveur → {"op":"identified","client_id":"1"}
```

- `protocol` : version majeure. Un client refuse un serveur dont la version majeure diffère.
- `capabilities` : domaines proposés. Un client teste un domaine avant de l'utiliser,
  ce qui permet à deux apps de versions différentes de rester compatibles. Une requête
  ajoutée à un domaine existant (par exemple `PauseRecording`) se teste avec
  `GetRequestList`.
- `events: false` : le client ne reçoit pas les événements (utile pour un script ponctuel).
- Toute requête envoyée avant `identified` reçoit l'erreur `not_identified`.

## Authentification

Un **jeton partagé** par installation de la suite. Le même jeton ouvre toutes les apps
d'un même poste ou d'un même plateau. Si le jeton est faux, le serveur répond
`auth_failed` puis ferme la connexion.

Évolution prévue (v1.x, rétrocompatible) : jetons par app avec droits par domaine
(par exemple Nino peut couper les scènes mais pas lancer la diffusion).

## Requêtes et réponses

```
client  → {"op":"request","id":"42","type":"SetProgramScene","data":{"scene":"Plateau"}}
serveur → {"op":"response","id":"42","ok":true,"data":{"scene_id":"…"}}
serveur → {"op":"response","id":"43","ok":false,
           "error":{"code":"scene_not_found","message":"scène introuvable : Plateu"}}
```

- `id` est choisi par le client et renvoyé tel quel. Les réponses peuvent arriver dans le désordre.
- `error.code` est **stable** et sert aux programmes ; `error.message` est pour les humains et peut changer.

Codes communs : `invalid_message`, `not_identified`, `auth_failed`, `unknown_request`, `invalid_data`.

## Événements

```
serveur → {"op":"event","app":"studio","type":"ProgramSceneChanged","data":{"scene_id":"…"}}
```

Chaque changement d'état est diffusé à tous les clients identifiés, **y compris celui qui l'a
demandé**. Un client peut donc se contenter d'écouter les événements pour tenir son état à jour.
`app` indique l'app émettrice, ce qui permet à un client branché sur plusieurs apps de tout
traiter dans une seule boucle.

## Domaine `core` (obligatoire pour toutes les apps)

| Requête | Données | Réponse |
|---|---|---|
| `GetAppInfo` | — | `app`, `protocol`, `capabilities` |
| `GetRequestList` | — | `requests` : liste des requêtes acceptées |
| `Ping` | — | `pong: true` |

## Découverte

- Ports par défaut : Studio `4460`, Nino `4461` (les nouvelles apps prennent les suivants).
- Sur le réseau local, chaque app s'annonce en mDNS / Bonjour sous `_suitemedia._tcp`
  *(v1.2, fait pour le studio)*. Nom d'instance : le nom affiché de l'app, unique sur le
  réseau (« Maya Studio (mac-antoine) »). Champs TXT :

  | Champ | Exemple | Sens |
  |---|---|---|
  | `app` | `studio` | identifiant de l'app (`studio`, `nino`…) |
  | `version` | `0.1.0` | version de l'app |
  | `protocol` | `1` | version majeure du protocole |
  | `name` | `Maya Studio (mac-antoine)` | nom affiché |
  | `auth` | `1` | `1` si un jeton est exigé à l'identification (le jeton n'est jamais annoncé) |

  Le client se connecte à `ws://<adresse>:<port>` avec l'adresse et le port de l'annonce.
- `studiod` s'annonce dès que son API écoute au-delà du bouclage (`--listen 0.0.0.0:4460`
  ou une adresse du réseau) ; sur `127.0.0.1` (défaut, et app desktop) il ne s'annonce pas,
  puisqu'on ne peut pas le joindre depuis une autre machine. Options : `--mdns auto|on|off`,
  `--name` pour le nom affiché. L'annonce est retirée (paquet « goodbye ») à l'arrêt.
- `studiod --discover [secondes]` liste les apps de la suite trouvées sur le réseau, une
  ligne JSON par app (`name`, `app`, `version`, `protocol`, `auth`, `host`, `port`,
  `addresses`, `url`).

## Versionnement

- Ajouter une requête, un événement, un champ optionnel ou un domaine : **compatible**, pas de changement de version majeure.
- Renommer ou supprimer quelque chose, changer un type : **nouvelle version majeure** du protocole.
- Un client ignore les champs et événements qu'il ne connaît pas.

---

# Domaines de Maya Studio (`app.id = "studio"`)

### `studio.scenes`

| Requête | Données |
|---|---|
| `GetStudio` | — (état complet : canvas, scènes, sources, programme, aperçu) |
| `GetSceneList` | — |
| `GetScene` | `scene` |
| `CreateScene` | `name` |
| `RemoveScene` | `scene` (refusé si à l'antenne : `scene_on_air`) |
| `RenameScene` | `scene`, `name` |
| `SetProgramScene` | `scene` (passe à l'antenne) |
| `SetPreviewScene` | `scene` |
| `Cut` | — (aperçu ↔ programme) |
| `SetCanvas` | `width`, `height`, `fps` (refusé si une sortie tourne) |

Événements : `SceneCreated`, `SceneRemoved`, `SceneRenamed`, `ProgramSceneChanged`,
`PreviewSceneChanged`, `CanvasChanged`.

### `studio.sources`

| Requête | Données |
|---|---|
| `AddSource` | `scene`, `name`, `kind` + réglages, `transform` optionnel, `meta` optionnel |
| `UpdateSource` | `scene`, `source`, puis au choix `name`, `visible`, `transform`, `volume`, `muted`, `meta`, `kind` + réglages |
| `RemoveSource` | `scene`, `source` |
| `MoveSource` | `scene`, `source`, `index` (0 = tout en dessous) |
| `GetCaptureStatus` | — (état des captures en cours, voir plus bas) |

Types de sources (`kind`) et leurs réglages :

| `kind` | Réglages | Image | Son |
|---|---|---|---|
| `color` | `rgba` | ✓ | |
| `image` | `path` (PNG ou JPEG) | ✓ | |
| `test_pattern` | — | ✓ | |
| `camera` | `device_id`, `width`, `height`, `fps` (tous optionnels) | ✓ | |
| `display_capture` | `display_id` optionnel (index d'écran ; sous X11 numéro d'écran ou nom d'affichage) | ✓ | |
| `window_capture` | `window_id` (XID sous X11, HWND sous Windows ; non disponible sous macOS) | ✓ | |
| `audio_input` | `device_id` optionnel | | ✓ |
| `media_file` | `path` (chemin local ou URI), `loop` (faux par défaut) | ✓ | ✓ |
| `srt_input` | `url` (`srt://hôte:port`, `?mode=listener` pour attendre l'émetteur) | ✓ | ✓ |

À venir : `ndi_input`, `browser`.

- `device_id` : identifiant renvoyé par `GetInputDevices`. Sans `device_id`, le
  périphérique par défaut de la plateforme. Un identifiant inconnu est essayé comme
  chemin ou index pour l'élément de la plateforme (par exemple `/dev/video2` sous Linux).
- `width` / `height` / `fps` d'une caméra : mode souhaité ; l'image est mise à l'échelle
  si la caméra ne le propose pas.
- Une image de capture est étirée dans le rectangle `transform` (sans conserver le
  rapport largeur / hauteur : c'est au client de choisir un rectangle adapté).
- Les sources de capture tournent dès qu'elles sont dans **une** scène, même hors
  antenne : passer une scène à l'antenne est instantané.
- `media_file` est lu en temps réel. Sans `loop`, la dernière image reste affichée à la fin.

Chaque source porte aussi `volume` (gain linéaire de 0 à 2, 1 par défaut) et `muted`
(faux par défaut), voir `studio.audio`.

`transform` : `x`, `y`, `width`, `height` en pixels du canvas, `opacity` de 0 à 1.

`meta` *(v1.1)* : objet JSON libre, 4 Kio au plus une fois sérialisé, conservé tel quel
par le studio et renvoyé avec la source. Il permet à un client de reconnaître les
sources qu'il a créées (Nino y range par exemple `nino_owner`, `nino_project`) et de
ne jamais toucher celles de l'opérateur. Dans `UpdateSource`, `meta` remplace l'objet
entier et `meta: null` l'efface. Code d'erreur : `invalid_meta` (pas un objet, ou trop gros).

Événements : `SourceAdded`, `SourceUpdated`, `SourceRemoved`, `SourceReordered`, et pour
les sources de capture :

- `SourceStarted` : `source_id`, `kind` — la capture livre ses premières images ou son
  premier son (aussi après une reprise) ; une entrée SRT en écoute sans émetteur ne
  l'émet qu'à l'arrivée du flux ;
- `SourceFailed` : `source_id`, `kind`, `error`, `retry_in_ms` — la capture a échoué
  (périphérique absent ou débranché, fichier illisible, flux SRT coupé) ; elle est
  relancée automatiquement après `retry_in_ms` (de 1 s à 30 s, délai doublé à chaque
  échec). La source ne dessine rien pendant la panne.

`GetCaptureStatus` donne l'état courant de chaque capture, pour un client qui se connecte
après ces événements : une entrée par source de capture présente dans une scène,
`source_id`, `kind`, `state` (`starting` tant que rien n'est arrivé, `running`, `failed`) et,
pour `failed`, `error` et `retry_in_ms` du dernier échec.

```json
{"sources":[{"source_id":"…","kind":"media_file","state":"running"},
            {"source_id":"…","kind":"audio_input","state":"failed",
             "error":"pulsesrc0 : Failed to connect: Connection refused","retry_in_ms":4000}]}
```

### `studio.outputs`

| Requête | Données |
|---|---|
| `StartRecording` | `path` optionnel, `format` optionnel (`mp4` par défaut ou `mkv`, sinon déduit de l'extension de `path`), `fragmented` optionnel (MP4 fragmenté, lisible même après un arrêt brutal), `bitrate_kbps` optionnel (6000 par défaut) |
| `StopRecording` | — |
| `PauseRecording` *(v1.1)* | — |
| `ResumeRecording` *(v1.1)* | — |
| `StartStream` | `url` (`rtmp://…/clé`, `rtmps://…/clé` ou `srt://hôte:port`), `bitrate_kbps` optionnel (4500 par défaut), *(v1.2)* `reconnect` optionnel (`true` par défaut) |
| `StopStream` | — |
| `GetOutputStatus` | — |

Chaque sortie porte une piste vidéo H.264 et une piste audio AAC 48 kHz stéréo (le mix
des sources audio, voir `studio.audio`).
Conteneurs : MP4 ou Matroska pour l'enregistrement, FLV pour RTMP(S), MPEG-TS pour SRT.

Réponse de `StartRecording` / `StartStream` et données de `OutputStarted` :

```json
{"output":"record","target":"recordings/enregistrement-1794907353.mp4","backend":"gstreamer",
 "encoder":"openh264enc","bitrate_kbps":6000,"format":"mp4"}
```

`StopRecording` / `StopStream` et `OutputStopped` ajoutent `frames`, `dropped_frames`,
`duration_s`, `paused`, `bytes` (enregistrement), `finalized` (vrai si le fichier a été
finalisé proprement) et, en cas de problème, `warning`.

`GetOutputStatus` :

```json
{"backend":"gstreamer",
 "record":{"active":true,"target":"…","encoder":"vtenc_h264_hw","bitrate_kbps":6000,"format":"mp4",
           "frames":912,"dropped_frames":0,"duration_s":30.4,"paused":false,"bytes":18874368},
 "stream":{"active":false}}
```

`dropped_frames` compte les images perdues parce que l'encodeur ou le réseau ne suivait pas :
la boucle de rendu n'attend jamais une sortie. `duration_s` exclut les pauses. `bytes`
*(v1.1)* est la taille actuelle du fichier enregistré (enregistrement seulement) : un
client peut vérifier qu'elle grossit.

**Pause** *(v1.1)* : `PauseRecording` arrête d'envoyer images et son à l'enregistrement,
`ResumeRecording` reprend. Le fichier ne contient ni trou ni saut : la reprise suit
directement l'image d'avant la pause. La diffusion n'a pas de pause. Réponse et données
des événements `RecordingPaused` / `RecordingResumed` :

```json
{"output":"record","paused":true,"duration_s":12.4}
``` Une sortie en cours de démarrage (pipeline
en construction) apparaît avec `"active":false,"starting":true`.

Codes d'erreur : `output_already_active` (sortie active ou en démarrage), `output_not_active`,
`output_paused` (pause demandée alors que l'enregistrement est déjà en pause),
`output_not_paused` (reprise demandée sans pause),
`missing_url`, `unsupported_url`, `invalid_bitrate`, `shutting_down` (studiod est en train de
s'arrêter), `output_error` (détail dans `message`, par exemple encodeur introuvable).

Événements : `OutputStarted`, `OutputStopped`, `OutputFailed` (`output`, `error` : la sortie
s'est arrêtée seule, par exemple connexion RTMP ou SRT refusée au démarrage, disque plein,
reconnexion abandonnée), et *(v1.2)* `OutputReconnecting`, `OutputReconnected`.

**Reconnexion de la diffusion** *(v1.2)* : quand une diffusion **établie** (qui a tenu au
moins 10 s) tombe, RTMP(S) comme SRT, le studio ne l'arrête pas. Il reconstruit le
pipeline avec la même URL et les mêmes réglages, après 1 s, puis 2 s, 4 s… jusqu'à 30 s entre
deux tentatives. Le direct reste `active` pendant la coupure, garde son heure de début
(`duration_s` continue) et son compteur d'images. Une diffusion bloquée sans erreur (plus
aucune image transmise pendant 10 s, par exemple réseau perdu sans fermeture TCP) est traitée
comme une coupure. Le client n'a rien à relancer.

- `OutputReconnecting` à chaque tentative prévue :
  `{"output":"stream","error":"sink : Failed to write to SRT socket…","attempt":1,"retry_in_ms":1000,"outage_s":0.0}`.
- `OutputReconnected` quand la diffusion a repris **et tenu 10 s** (`srtsink` et `rtmp2sink`
  ne signalent un refus qu'au bout de leur délai de connexion) : données de `OutputStarted`
  plus `reconnects` (reconnexions réussies depuis le début du direct), `attempt` (tentatives
  qu'il a fallu) et `outage_s` (durée de la coupure).
- Abandon après 5 min de coupure (option `--stream-reconnect-timeout` de `studiod`, en
  secondes ; 0 désactive la reconnexion) : `OutputStopped` puis `OutputFailed` avec, en plus,
  `attempts` et `outage_s`.
- Dans `GetOutputStatus`, la diffusion porte `reconnecting` (vrai pendant la coupure et
  jusqu'à la confirmation) et `reconnects` ; pendant une coupure aussi `attempt`,
  `outage_s` et `error` (dernière erreur).
- `StopStream` pendant une coupure arrête les tentatives (`OutputStopped` avec
  `"reconnecting":true`). `StartStream` est refusé (`output_already_active`) tant que la
  reconnexion est en cours.
- Une diffusion qui tombe dans ses 10 premières secondes (URL fausse, clé refusée, serveur
  absent) échoue tout de suite avec `OutputFailed`, sans boucler sur une erreur de saisie.
- `StartStream` avec `"reconnect": false` garde l'ancien comportement : toute coupure donne
  `OutputFailed`, et c'est au client de relancer.

La reconnexion interne de `srtsink` reste désactivée : sans elle, une coupure SRT devient
une erreur visible, que le studio traite comme ci-dessus.

`SetCanvas` est refusé (`outputs_active`) tant qu'une sortie est active ou en démarrage.

À la réception de SIGINT (Ctrl-C) ou SIGTERM, `studiod` arrête proprement toutes les sorties
(EOS, finalisation des MP4) avant de quitter.

### `studio.encoders`

| Requête | Données | Réponse |
|---|---|---|
| `GetEncoders` | — | `backend`, `requested` (`auto` ou nom demandé au lancement), `encoders` |

Chaque entrée de `encoders` : `name` (élément GStreamer), `hardware`, `available`,
`selected` (celui qu'utilisera la prochaine sortie), `gpl` (vrai pour `x264enc`, jamais
choisi automatiquement).

```json
{"backend":"gstreamer","requested":"auto","encoders":[
  {"name":"nvh264enc","hardware":true,"available":false,"selected":false,"gpl":false},
  {"name":"vah264enc","hardware":true,"available":true,"selected":true,"gpl":false},
  {"name":"openh264enc","hardware":false,"available":true,"selected":false,"gpl":false},
  {"name":"x264enc","hardware":false,"available":true,"selected":false,"gpl":true}]}
```

Avec le backend `ffmpeg`, la liste est vide.

### `studio.inputs`

| Requête | Données | Réponse |
|---|---|---|
| `GetInputDevices` | — | `video`, `audio` : périphériques d'entrée présents |

Chaque entrée : `id` (à passer en `device_id`), `name`, `caps_summary` (résumé lisible des
formats). Les listes peuvent être vides (aucun périphérique, ou pas de fournisseur de
périphériques sur la machine) : ce n'est pas une erreur.

```json
{"video":[{"id":"/dev/video0","name":"Integrated Camera",
           "caps_summary":"video/x-raw (YUY2), image/jpeg · jusqu'à 1920x1080"}],
 "audio":[{"id":"alsa_input.usb-Focusrite-00","name":"Scarlett 2i2",
           "caps_summary":"audio/x-raw (S32LE) · 2 canaux · 48000 Hz"}]}
```

### `studio.audio`

| Requête | Données |
|---|---|
| `SetSourceVolume` | `scene`, `source`, `volume` (gain linéaire de 0 à 2 ; 1 = inchangé, 2 ≈ +6 dB) |
| `SetSourceMuted` | `scene`, `source`, `muted` |

Le mixeur somme, par blocs de 10 ms, les sources qui ont du son (`audio_input`,
`media_file`, `srt_input`) de la **scène programme**, visibles et non coupées, chacune avec
son volume, puis écrête le résultat. Ce mix part dans la piste AAC de chaque sortie active
(du silence s'il n'y a aucune source). L'audio est horodaté sur la même horloge que la
vidéo de la sortie : chaque bloc est placé par rapport à la position de la dernière image
envoyée, ce qui garde les deux pistes calées même si le rendu prend du retard.

Codes d'erreur : `invalid_volume` (hors de 0..2), `scene_not_found`, `source_not_found`.

Événements :

- `SourceVolumeChanged` : `scene_id`, `source_id`, `volume` ;
- `SourceMuteChanged` : `scene_id`, `source_id`, `muted` ;
- `InputLevels` (environ 10 fois par seconde, seulement s'il y a des sources ou des entrées audio) :
  niveaux sur les 100 dernières ms, après le volume, en dBFS par canal (gauche, droite),
  arrondis au dixième, plancher à -100 pour le silence. `muted` et `audible` (la source
  part dans le mix) permettent d'afficher un VU-mètre grisé.

```json
{"sources":[{"source_id":"…","peak_db":[-6.1,-6.0],"rms_db":[-9.1,-9.0],
             "muted":false,"audible":true}],
 "inputs":[{"input_id":"…","peak_db":[-20.3,-20.1],"rms_db":[-26.0,-25.8],
            "muted":false,"audible":true}]}
```

`inputs` *(v1.1)* porte les niveaux des entrées audio globales (voir `studio.mixer`) ;
un client v1 l'ignore. Les niveaux sont mesurés même pour une source hors antenne ou
coupée.

Un client qui n'affiche pas de VU-mètres peut ignorer `InputLevels` (ou s'identifier avec
`events: false` s'il n'a besoin d'aucun événement).

### `studio.mixer` *(v1.1)*

Entrées audio **globales** : un micro déclaré une fois pour tout le studio, comme une
tranche de console. Une entrée part toujours dans le mix, quelle que soit la scène à
l'antenne, sauf si elle est coupée. Son nom est unique : un client peut la désigner par
son nom ou par son identifiant. Les sources audio des scènes (`studio.sources`) restent
là pour le son qui doit suivre l'image.

| Requête | Données | Réponse |
|---|---|---|
| `GetAudioInputs` | — | `inputs` |
| `CreateAudioInput` | `name`, `kind` optionnel (`audio_input`, seul type pour l'instant), `device_id` optionnel, `volume` optionnel (1 par défaut), `muted` optionnel, `meta` optionnel | `input` |
| `UpdateAudioInput` | `input`, puis au choix `name`, `meta`, ou `kind: "audio_input"` + `device_id` pour changer de périphérique | `input` |
| `RemoveAudioInput` | `input` | `input_id` |
| `SetAudioInputVolume` | `input`, `volume` (0 à 2) | `input_id`, `volume` |
| `SetAudioInputMuted` | `input`, `muted` | `input_id`, `muted` |

Une entrée :

```json
{"id":"…","name":"Micro Anne","kind":"audio_input","device_id":"alsa_input.usb-Focusrite-00",
 "volume":1.0,"muted":false,"meta":{"nino_participant":"p1"}}
```

`GetStudio` contient aussi `audio_inputs`. La capture d'une entrée apparaît dans
`GetCaptureStatus` avec `"input":true`, et émet `SourceStarted` / `SourceFailed` avec
son identifiant dans `source_id`.

Événements : `AudioInputCreated` (`input`), `AudioInputRemoved` (`input_id`),
`AudioInputUpdated` (`input`), `AudioInputVolumeChanged` (`input_id`, `volume`),
`AudioInputMuteChanged` (`input_id`, `muted`). Les niveaux arrivent dans `InputLevels.inputs`.

Codes d'erreur : `input_not_found`, `input_name_taken`, `invalid_input_kind`,
`invalid_volume`, `invalid_meta`.

### `studio.network` *(v1.2)*

« Visible sur le réseau » à la demande. Un studio lancé sur `127.0.0.1` (cas de l'app
desktop) n'est pas joignable depuis une autre machine ; ce domaine lui ouvre une **seconde**
écoute sur `0.0.0.0` sans le relancer (l'interface reste connectée, les scènes et les sorties
continuent).

| Requête | Données | Réponse |
|---|---|---|
| `GetNetworkAccess` | — | état (ci-dessous) |
| `SetNetworkAccess` | `visible` (booléen), `port` optionnel (4460 par défaut) | état |

```json
{"visible":true,"port":4460,"urls":["ws://192.168.1.20:4460"],"announced":true,
 "fixed":false,"name":"Maya Studio (mac-antoine)","token_required":true}
```

- L'écoute réseau exige **le même jeton** que l'écoute locale. Un studio sans jeton refuse
  de s'ouvrir (`token_required`).
- Seul un client connecté en local (adresse de bouclage) peut appeler `SetNetworkAccess`
  (`forbidden` sinon) : un poste distant ne peut ni ouvrir ni fermer l'accès.
- Si le port 4460 est pris et qu'aucun `port` n'est demandé, un port libre est pris : les
  clients le trouvent par mDNS. Un `port` explicite indisponible donne `network_error`.
- Ouvert, le studio est annoncé en mDNS (sauf `--mdns off`). Fermé, l'écoute réseau
  s'arrête, **les clients distants sont coupés** et l'annonce est retirée.
- `fixed: true` : `studiod` a été lancé avec `--listen 0.0.0.0:…`, l'accès réseau est
  permanent (`SetNetworkAccess` répond `network_fixed`).
- Événement `NetworkAccessChanged` (mêmes données) à chaque ouverture ou fermeture.
- L'accès n'est jamais ouvert au démarrage : l'app desktop le laisse fermé à chaque
  lancement, et le jeton y est tiré au hasard à chaque lancement.

### `studio.preview`

| Requête | Données |
|---|---|
| `GetScreenshot` | `scene` optionnelle (programme par défaut), `format` `png` ou `jpeg`, et *(v1.1)* `width`, `height`, `quality` optionnels |

Réponse : `image` en data URL.

*(v1.1)* `width` / `height` réduisent l'image (jamais au-delà du canvas). Avec une seule
dimension, l'autre suit le rapport du canvas. `quality` (1 à 100, 80 par défaut) règle la
compression JPEG. Pour une miniature : `{"format":"jpeg","width":320,"quality":65}`.

---

# Ajouts prévus pour Nino (pas encore implémentés)

Ces ajouts sont décrits dans [besoins-nino.md](besoins-nino.md). Ils resteront compatibles
avec la v1.

- **Lecture de médias pilotée** : `MediaAction` (`source`, `action` parmi `restart`,
  `pause`, `resume`, `stop`), `GetMediaStatus` (`state` parmi `playing`, `paused`,
  `ended`, `stopped`, plus `position_ms`, `duration_ms`), événement `MediaEnded`.
- **Invités à distance** : type de source `browser` (page web avec son), sortie
  « retour vidéo » pour les invités, réglage de retour casque par source (avec MAYA-101).
