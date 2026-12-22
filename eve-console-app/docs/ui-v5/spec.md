# Spec — Eve Console UI v5 : corrections du diagnostic v4 + panneau Eve

Chantier autorisé en autonomie par l'utilisateur le 21/12/2026 à 03:03. Baseline :
`main` `cc99b73`, branche d'intégration `integration/ui-v5`, `cargo test` 67/67 verts.
Version cible : **0.5.0**.

## Problem Statement

Eve Console v4 fonctionne, mais le diagnostic UI du 21/12/2026
(`diagnostic-ui-eve-console-v4-2026-12-21.md`, skill ui-review croisée
frontend-ui-engineering) a prouvé 5 défauts bloquants (M1–M5), 15 défauts
importants (S1–S15) et 7 finitions (N1–N7) : horodatages du chat décalés
d'une heure, échecs invisibles dans les lignes de résumé, chat écrasé en
fenêtre réduite, frontières non textuelles à 1,11–1,33:1 (SC 1.4.11),
barre d'activité trompeuse sans reduced-motion. Le but de l'écran — voir
immédiatement ce qui tourne et ce qui a échoué, et parler à Eve — est
directement atteint par M2 et M3.

L'utilisateur a en outre demandé trois fonctions nouvelles (21/12 03:03, corrigées
03:06 et 03:08) :

- **F1** : monitorer le système de **la machine d'Eve (VM Linux)** — pas le PC
  de l'utilisateur (correction 03:06 : « c'est pas mon PC a monitorer mais le
  tien ») : CPU, load, RAM, swap, disques, uptime, processus, GPU honnêtement
  absent sur cette VM.
- **F2** : une rubrique Sous-Agents vraiment complète, spécialisée Eve.
- **F3** : un panneau Eve donnant accès à ses settings et à ses fichiers de
  configuration **en lecture et écriture** (correction 03:08), à la liste des
  outils et skills installés (lecture), et à une section pour faire exécuter
  des commandes sur la VM d'Eve.

## Solution

Un chantier en deux temps sur `integration/ui-v5` :

1. **Corrections T01–T09** : chaque constat M/S/N du diagnostic est corrigé à
   la racine, dans le système de design existant (skill ui-polish : mêmes
   composants, mêmes tokens, caractère Linear/Raycast sombre inchangé), avec
   tests d'abord et critères mesurables. Merge des corrections, puis
   diagnostic UI complet (capture fraîche + ui-review + re-mesure
   contrastes/focus) : aucun Must résiduel toléré avant les fonctions.
2. **Fonctions T10–T13** : F1 (monitoring VM), F2 (agents complets), F3a
   (panneau Eve infos + édition de configuration), F3b (console VM). Chaque
   merge relance le diagnostic UI. T14 intègre, livre 0.5.0, déploie.

Aucun comportement existant ne change hors ce que cette spec énonce :
exécuteur Eve Run, protocole chat, sources de données et limites
(100 messages, 10 commandes) restent identiques. Les seuls ajouts de
protocole sont additifs : `eve_system`, `eve_info`, `eve_file_write`,
`eve_command` (voir « Protocoles additifs »).

## User Stories

1. As the user, I want les horodatages du chat en heure locale de mon PC, so that la chronologie Eve/utilisateur est lisible sans décalage d'une heure.
2. As the user, I want un échec de commande visible dès la ligne de résumé (badge rouge « Échec · code N » + heure), so that je repère les échecs là où mon œil passe en premier.
3. As the user, I want le chat utilisable même en fenêtre réduite (hauteur minimale garantie), so that je peux toujours lire la dernière sortie et répondre à Eve.
4. As the user, I want des contours interactifs ≥ 3:1 et un focus clavier 2 px distinct du survol, so that l'interface est utilisable au clavier et lisible (WCAG 2.2 AA).
5. As the user, I want un indicateur d'activité honnête qui respecte le réglage reduced-motion de Windows, so that rien ne bouge en permanence sans raison.
6. As the user, I want des compteurs libellés (« 1 en cours · 20 au total »), so that je sais ce que les chiffres comptent.
7. As the user, I want le nom du worker en titre de carte et les sessions SSH repliées par défaut, so that la rubrique Sous-Agents reste lisible quand beaucoup de sessions tournent.
8. As the user, I want mes bulles de chat à la largeur du contenu, alignées à droite, so that trois mots ne forment plus une dalle pleine largeur.
9. As the user, I want les glyphes ☐, → et ✓ rendus correctement, so that les messages d'Eve ne montrent plus de carrés vides.
10. As the user, I want les tâches à faire d'abord et les terminées repliées, avec libellé lecteur d'écran, so that je vois ce qui reste à faire.
11. As the user, I want voir la charge de la machine d'Eve (CPU par cœur, load, RAM, disques, uptime) avec sa fraîcheur, so that je sais si sa VM sature pendant les chantiers.
12. As the user, I want filtrer et chercher dans les sous-agents (statut, texte), so that je retrouve un worker précis parmi vingt.
13. As the user, I want lire et **modifier** les fichiers de configuration d'Eve (AGENTS, SOUL, IDENTITY, USER, MEMORY, TOOLS, PROACTIVE_PREFERENCES) depuis la Console, avec protection anti-conflit et backup daté, so that je règle son comportement sans ouvrir un éditeur sur sa VM.
14. As the user, I want la liste des skills et outils installés sur la VM d'Eve, so that je sais de quoi elle dispose.
15. As the user, I want exécuter une commande bash sur la VM d'Eve depuis la Console et voir code de sortie, sortie et durée, so that je vérifie un fait sans passer par un terminal SSH.
16. As the user, I want qu'aucun secret ne transite par ces fonctions (allowlist stricte, jamais token/credentials), so that le panneau Eve reste sûr.
17. As the user, I want un diagnostic UI relancé à chaque merge, so qu'aucune régression Must ne passe en silence.

## Périmètre

- Corrections M1–M5, S1–S15, N1–N7 (mapping exhaustif plus bas).
- F1 monitoring VM d'Eve (bridge → `eve-system.json` → app).
- F2 rubrique Sous-Agents complète (filtres, recherche, historique regroupé,
  cartes riches) sur les seules données du snapshot existant.
- F3a panneau Eve : settings (résumé + accès édition), configuration
  lecture/écriture des 7 fichiers allowlistés, inventaire outils & skills
  (lecture).
- F3b console VM : `eve_command` bout en bout, historique 20 commandes.
- Version 0.5.0, build release, déploiement avec backup daté, acceptation par
  captures et aller-retours prouvés.

## Hors périmètre

- **Le PC de l'utilisateur n'est pas monitoré** (correction 03:06). Aucune
  collecte de métriques côté Windows, aucune dépendance de collecte dans
  l'app Windows : le parsing se fait côté bridge (Linux, `/proc`).
- Protocoles chat et exécuteur inchangés, sauf les ajouts additifs nommés.
  Le contrat Eve Run (`commands.jsonl`, `results\<id>.txt/.exit`, claim,
  verrou, ADR 0003/0004) est intouché.
- Aucune édition de fichier hors des 7 `path_key` allowlistés ; aucun chemin
  libre ; aucun fichier de secret, token ou credentials n'est lu, affiché,
  copié ou écrit par F3.
- Pas de thème clair, pas de réglages utilisateur de la Console, pas de
  nouveau rôle WebSocket, pas de PR GitHub (repo sans remote).
- Pas de terminal interactif VM (commandes non interactives, timeout 30 s).
- Pas de modification du TUI `eve` ni de `send-command.sh`/`eve-ssh.sh`.

## Architecture d'écran

Layout actuel (v4) : barre supérieure (titre, badges présence/chat/
exécuteur, bouton Désactiver, horloge) ; panneau gauche `SidePanel`
(Sous-agents puis Tâches) ; panneau central (Commandes Eve Run puis Chat).
L'action clé — voir échecs/activité + parler à Eve — doit survivre à
l'ajout de Système Eve et du panneau Eve.

**Décision : navigation par vues dans le panneau central, chat épinglé.**

- Le panneau **gauche reste la colonne Sous-agents + Tâches**, toujours
  visible (F2 y vit). Bornes T04 : `width_range(320..=560)`, défaut 450.
- Le panneau **central** reçoit, sous son bord supérieur, un contrôle segmenté
  à deux vues : **« Activité »** | **« Eve »**.
  - Vue **Activité** : Commandes Eve Run (comportement v4, bornes T04).
  - Vue **Eve** : section **Système Eve** (F1) en tête, puis onglets
    **[Settings] [Configuration] [Outils & Skills] [Console VM]** (F3).
- Le **Chat est épinglé sous la zone de vue, dans les deux vues** : en-tête,
  zone de défilement à hauteur minimale garantie (T04), rangée de saisie.
  Parler à Eve ne demande jamais de changer de vue.
- **Visibilité des échecs depuis la vue Eve** : le bouton « Activité » porte
  un badge d'alerte rouge quand il existe au moins une commande en échec
  visible ou un agent en échec ou bloqué (compteur pur `activity_alert_count`,
  testé) ; la colonne agents de gauche montre déjà les échecs d'agents.
  Aucune alerte ne devient invisible en changeant de vue. (Alignement superviseur 21/12/2026 : les agents bloqués comptent dans le badge, comme dans les filtres T11 — un agent bloqué exige attention.)
- La barre supérieure est inchangée hors corrections (réserves T04, libellé
  T08, horloge T08).

Justification : empiler Système + Eve sous les commandes écraserait le chat
(exactement M3) ; un troisième panneau à droite rendrait les trois colonnes
illisibles à la taille minimale 820×520. La vue centrale borne le coût :
une seule zone change, le chat et les agents — les deux moitiés de l'action
clé — ne bougent jamais. Alternative écartée : fenêtre séparée « Eve »
(egui `Window`) — elle masquerait le chat et compliquerait le focus clavier.

État UI ajouté à `ConsoleApp` : `view: CentralView { Activity, Eve }`,
`eve_tab: EveTab { Settings, Configuration, ToolsSkills, VmConsole }`,
états système/info/éditeurs/console décrits aux sections F1/F3.

## Direction visuelle et tokens

Caractère inchangé : sombre Linear/Raycast existant (skill frontend-design :
le brief gagne, pas de changement de caractère). Tokens v4 conservés, écarts
suivants, tous dans `theme.rs` (T01, sauf mentions) :

| Token | v4 | v5 | Raison / mesure |
|---|---|---|---|
| `ACCENT` | `#5E6AD2` | `#5563C8` | N5 : blanc dessus 4,70 → **5,24:1** |
| `BORDER_STRONG` (nouveau) | — | `#6B7078` | M4 : ≥ 3:1 sur BG 3,79 / PANEL 3,63 / SURFACE 3,49 / RAISED **3,15**. Le `#62666F` du diagnostic donne 2,73 sur RAISED : ajusté. |
| bordure badge teintée | `blend(BORDER, base, 0.45)` | `blend(BORDER, fg, 0.55)` | M4 : 1,99–2,98 → 3,27–3,97 vs RAISED |
| badge neutre/SSH stroke | `BORDER` | `BORDER_STRONG` | M4 |
| `SIZE_META` | 11,5 | **12** | N4 : méta ≥ 12 px |
| `SIZE_SECONDARY` | 12,5 | **13** | N4 : échelle entière ; secondaire distingué par la couleur |
| `SIZE_MONO` (nouveau) | (= SECONDARY) | **12** | N4 |
| focus | 1 px = survol | **2 px `ACCENT_TEXT`** | S1 : `ACCENT_TEXT` vs SURFACE 7,69:1 |
| `SCROLL_BAR_W` (nouveau) | 8 | **11** | S9 |
| bulle utilisateur tint | 0,20 | **0,15** (`BUBBLE_TINT`) | N7 : TEXT dessus 13,17:1 |
| géométrie | littéraux épars | tokens nommés (T04/T09) | N6 |

Règles d'application :

- `BORDER` reste le contour décoratif (cartes au repos, séparateurs) ;
  `BORDER_STRONG` porte les contours **interactifs** : `bg_stroke` des
  widgets inactifs, cadre du champ de saisie au repos, badges neutres/SSH,
  puces. Survol et actif gardent `ACCENT_TEXT` 1 px ; le focus ajoute un
  anneau 2 px `ACCENT_TEXT` peint hors du rect (`widgets::focus_ring`),
  distinct du survol par l'épaisseur. La carte se surligne aussi quand un
  enfant a le focus (focus-within : le helper enregistre le rect focalisé
  dans les données temporaires du contexte ; `card()` le lit).
- Texte : tous les ratios v4 restent ≥ 4,5:1 ; les paires touchées par
  `ACCENT #5563C8` et `BUBBLE_TINT 0,15` sont re-testées (T01/T07/T09).
- Mouvement : transitions 180 ms conservées ; reduced-motion (T05) met
  `animation_time` à 0, fige la pulsation (0,85) et le segment d'activité,
  et retombe la repeinture à 1 s.
- Espacements 4/8/12/16 inchangés ; aucun littéral géométrique hors
  `theme.rs` après T09 (preuve par grep avec allowlist explicite).

## Corrections du diagnostic — mapping exhaustif

Chaque constat est assigné à exactement un ticket propriétaire (les mentions
« +Tn » sont des contributions bornées, pas des co-propriétés). Les critères
sont mesurables : ratio calculé, test nommé, ou capture à taille donnée.

### Must fix

| Constat | Ticket | Correction | Critère mesurable |
|---|---|---|---|
| M1 horodatages +1 h (`ui_logic.rs:200-202`) | T02 | `hhmm` convertit en `chrono::Local` via `hhmm_tz(ts, tz)` générique testable | Test : même instant en +00:00 et +01:00 → même HH:MM local ; capture : « Eve 02:44 » puis « l'utilisateur 02:45 » |
| M2 échec invisible en résumé | T03 | Lignes de résumé structurées : badge « Échec · code N » rouge plein / « Succès » vert, heure HH:MM, id relégué en détail | Test badge + capture : ligne code 1 rouge dès le haut de section |
| M3 chat écrasé | T04 | `width_range(320..=560)` ; hauteurs calculées : chat ≥ `CHAT_MIN_H` garanti, commandes bornées, réserves tâches | Test `layout_heights` à 300/430/800 px ; capture 820×520 : dernière sortie + saisie visibles |
| M4 frontières 1,11–1,33:1 | T01 (+T09 tests) | `BORDER_STRONG #6B7078` sur contours interactifs ; bordures badges `blend(BORDER, fg, 0.55)` | Tests : `BORDER_STRONG` ≥ 3:1 sur 4 fonds ; chaque stroke de badge ≥ 3:1 vs SURFACE et RAISED |
| M5 activité trompeuse, pas de reduced-motion | T05 | Barre indéterminée assumée (segment traversant, aucun % implicite) + emplacement réservé ; lecture du réglage Windows `SPI_GETCLIENTAREAANIMATION` (FFI user32, aucun crate ajouté) : pulsation figée, segment statique, repeinture 1 s | Tests `pulse_at`/`activity_segment`/`repaint_interval` ; capture reduced-motion activé : rien ne bouge |

### Should fix

| Constat | Ticket | Correction | Critère mesurable |
|---|---|---|---|
| S1 focus = survol | T01 | Anneau focus 2 px `ACCENT_TEXT` (`focus_ring`) + carte surlignée au focus d'un enfant ; adoption sur les boutons touchés par T03/T06/T07/T08 | Test `focus_stroke` (2 px, ACCENT_TEXT) ; tab-through filmé/capturé : focus visible et distinct du survol à chaque étape |
| S2 infos au survol seul | T03, T07 | Copier toujours actif (copie l'extrait même replié) ; ancienneté chat visible en méta « HH:MM · il y a X » | Test `copy_enabled` ; capture : aucun texte d'aide indispensable au survol |
| S3 décalages de layout | T04, T05 | Largeurs réservées barre supérieure (slots badges à largeur min token) ; emplacement barre d'activité toujours réservé (hauteur constante) | Captures avant/après changement d'état : aucun élément voisin ne bouge |
| S4 compteurs muets | T06, T08 | `section_header` prend un texte libellé : agents « 1 en cours · 20 au total », tâches « 3 à faire · 5 au total », commandes « 10 commandes · 1 échec », chat « 100 messages » | Tests des fonctions pures de libellés (singulier/pluriel, zéro) |
| S5 nom worker déclassé | T06 | Nom du worker en titre (gras, tronqué borné), badge toujours visible ; « Sous-Agent N » relégué en méta | Capture : titre = nom, badge visible même nom long |
| S6 densité déséquilibrée | T03, T06, T04 | Sortie pleine largeur, extrait élargi (8 lignes/1200 car.), repliée par défaut si > 4 lignes ; cartes terminées compactes ; hauteur rendue au chat (T04) | Test `output_default_open` ; captures : carte échec pleine largeur utile |
| S7 SSH dépliées par défaut | T06 | Corps SSH replié par défaut : une ligne [SSH][statut][résumé tronqué][Détails SSH] | Test `ssh_default_open == false` ; capture 3 sessions : les agents restent visibles |
| S8 bulles pleine largeur | T07 | Largeur au contenu mesurée (galley) bornée à 75 % ; alignées à droite | Test `bubble_width` ; capture : « ok » = petite bulle à droite |
| S9 haut du chat tranché, scrollbars invisibles | T07 | Fondu haut (bandes translucides peintes), `SCROLL_BAR_W = 11`, `ScrollBarVisibility::AlwaysVisible` chat + agents ; tab-through vérifié | Capture : fondu + scrollbar visible ; checklist clavier consignée au diag |
| S10 glyphes tofu ☐ → | T07 | Police de secours embarquée DejaVu Sans (`assets/fonts/`, licence incluse) en fallback Proportional + Monospace | Capture fixture « ☐ → ✓ » rendue sans carré ; test de présence fallback |
| S11 libellés ambigus | T03, T06, T08 | « Échec · code N » ; « Désactiver l'exécuteur » ; « Détails de l'agent » / « Détails SSH » ; clic sur commande tronquée = expansion ; ids bruts hors lignes de résumé | Tests libellés ; grep : aucun « échec ( » ni bouton « Détails » nu |
| S12 boutons serrés | T08 | Espacement 8 px (`BTN_GAP`) entre boutons voisins ; cibles ≥ 24 px (SC 2.5.8) déjà tenues par le padding, vérifiées | Capture + audit grep des `item_spacing` < 8 dans les rangées de boutons |
| S13 tâches terminées | T08 | « À faire » d'abord, terminées repliées sous « Terminées (N) », libellé AccessKit « Tâche terminée : … » / « Tâche à faire : … » | Tests tri + libellé a11y ; capture |
| S14 tokens sans espaces | T03 (+T06, T07) | Coupure par le layout (`break_anywhere = false`) : frontière de mot, puis ponctuation, puis caractère en dernier recours pour les tokens plus larges que la ligne (aucun caractère inséré ; la copie garde le texte brut, y compris en sélection) | Tests galley (prose aux frontières de mots, token borné, copie brute) + fixture base64/chemin long en capture : aucun débordement |
| S15 tests contraste incomplets | T09 (+T01) | Paires non textuelles ≥ 3:1 (bordures fortes, strokes badges, focus, scrollbar), état désactivé ≥ 4,5:1 tenu en interne, commentaire « Contrastes AA prouvés » corrigé | Suite de tests de contraste étendue verte ; commentaire exact |

### Nice to have

| Constat | Ticket | Correction | Critère mesurable |
|---|---|---|---|
| N1 conventions badges | T09 | Table de conventions (ci-dessous) appliquée et testée | Tests d'égalité des textes de badges |
| N2 horloge | T08 | `%H:%M` (plus de secondes) ; titre unique « Eve Console » déjà tenu | Capture barre supérieure |
| N3 formats de temps | T09 | Règle unique : début = HH:MM local, écoulé = relatif (« il y a 3 min »), durée = s/min ; helpers unifiés dans `ui_logic` | Tests des helpers ; grep des formats ad hoc |
| N4 méta 12 px, échelle entière | T01 | `SIZE_META 12`, `SIZE_SECONDARY 13`, `SIZE_MONO 12` | Test d'échelle (valeurs entières, méta ≥ 12) |
| N5 ACCENT #5563C8 | T01 | Voir tokens | Test blanc/ACCENT = 5,24 ≥ 4,5 |
| N6 géométrie en tokens | T09 (T04 pour le layout) | 28, −60, −118, −110, fractions… → tokens nommés `AVATAR_SIZE`, `BUBBLE_CHROME_W`, `INPUT_BUTTON_W`, `CHAT_RESERVE_H`… | Grep : aucun littéral géométrique hors `theme.rs` (allowlist 0/1/2 documentée) |
| N7 bulle utilisateur | T07 | Tint 0,15, avatar décollé de `SP_4` | Capture ; contraste TEXT/tint 13,17 testé |

**Conventions de badges (N1)** — icône toujours à gauche du texte ; rouge
plein réservé aux échecs ; agents : « en cours / terminé / échoué / bloqué » ;
commandes : « en cours / succès / Échec · code N / en attente / expirée » ;
présence/chat/exécuteur : textes v4 inchangés.

## F1 — Monitoring système Eve (VM)

Correction 03:06 : la machine monitorée est la **VM Linux d'Eve**. Collecte
côté bridge, affichage dans la vue Eve, section « Système Eve ».

### Collecte (bridge, `bridge/src/system.rs`)

Toutes les **3 s** (tick dédié du daemon, distinct du tick status 5 s), le
bridge lit et parse :

- `/proc/stat` : lignes `cpu` et `cpuN` ; % = delta entre deux lectures
  (total = somme des champs, inactif = idle + iowait). Premier échantillon :
  `global_pct: null`, `per_core_pct: []`.
- `/proc/loadavg` : load 1/5/15.
- `/proc/meminfo` : `MemTotal`, `MemAvailable`, `SwapTotal`, `SwapFree` ;
  `used_kb = MemTotal − MemAvailable`.
- `/proc/uptime` : secondes d'uptime.
- Processus : nombre d'entrées numériques de `/proc`.
- Disques : `statvfs` (crate `libc` ajouté au bridge, seul ajout de
  dépendance F1) sur `/` et `$HOME`, dédupliqués par `st_dev` ; étiquettes
  `/` et `~`.
- GPU : tentative `nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits`
  (timeout 2 s) ; échec ou absence → `gpu: null`. La VM n'a aucun GPU
  (vérifié 21/12 : pas de `nvidia-smi`, pas de `/dev/dri`) : `null` est le
  cas nominal, pas une erreur.

Fonctions de parsing pures sur `&str`, testées sur fixtures `/proc/stat` et
`/proc/meminfo` (T10). Une lecture ratée produit un champ `null`/absent,
jamais un crash du daemon ; le tick suivant réessaie.

### Schéma `eve-system.json` (exact)

```json
{
  "schema": 1,
  "generated_at": "2026-12-21T03:20:00+01:00",
  "host": { "hostname": "muse", "os": "Linux", "uptime_s": 123456, "processes": 87 },
  "cpu": { "cores": 4, "global_pct": 23.5, "per_core_pct": [31.0, 12.5, 40.2, 10.3],
           "load1": 0.42, "load5": 0.35, "load15": 0.28 },
  "memory": { "total_kb": 7997000, "available_kb": 4100000, "used_kb": 3897000,
              "swap_total_kb": 0, "swap_free_kb": 0 },
  "disks": [ { "mount": "/", "total_bytes": 8053063680, "used_bytes": 4000000000, "free_bytes": 4053063680 },
             { "mount": "~", "total_bytes": 161061273600, "used_bytes": 30000000000, "free_bytes": 131061273600 } ],
  "gpu": null
}
```

`gpu` non nul : `{ "name": "…", "usage_pct": 0.0, "vram_used_mb": 0, "vram_total_mb": 0, "temp_c": 0 }`.
Transport : enveloppe `{"type":"eve_system","system":{…}}` bridge → serveur ;
le serveur persiste `C:\Users\Public\eve-chat\eve-system.json` atomiquement
(même patron que `status.json`). L'app surveille le fichier (watcher sur le
dossier, voir Implémentation) et parse via `data::parse_eve_system`.

### Affichage (app, `ui_system.rs`)

- Jauges CPU global (grand % + sparkline), mini-barres par cœur, load
  1/5/15 en texte, RAM (barre + « 3,9 / 8,0 Go · 49 % »), swap si total > 0,
  une barre par disque (« / · 4,0 / 7,5 Go »), uptime (« 2 j 4 h 12 min »),
  processus. Seuils de teinte des jauges : < 85 % accent, 85–94 % ambre,
  ≥ 95 % rouge texte — le chiffre est toujours affiché (jamais la couleur
  seule).
- Sparkline : historique côté app, anneau de **40 échantillons** (~2 min à
  3 s) pour CPU global et RAM %, échelle fixe 0–100, polyligne peinte
  (`widgets::sparkline`), hauteur 28 px. Aucune repeinture supplémentaire :
  le watcher déclenche le repaint à l'arrivée du fichier ; le tick 1 s
  existant suffit à rafraîchir l'âge affiché.
- GPU : `null` → ligne neutre « GPU : aucun sur cette machine (VM) ».
  Jamais de jauge factice.
- Fraîcheur : « mis à jour il y a X s » depuis `generated_at` ; > 15 s :
  badge ambre « Données anciennes » ; > 60 s : mention « le bridge ne pousse
  plus — vérifier `eve-bridge daemon` » ; fichier absent : état vide « En
  attente des données système du bridge… ». Les valeurs périmées restent
  affichées, jamais remplacées par des zéros.
- Formats humains purs et testés : Go à 1 décimale (virgule), durées
  j/h/min, % entier.

## F2 — Sous-Agents complets

Données : le snapshot existant uniquement (`agents[]` incl. champs SSH
additifs v4, `tasks[]`). Aucun champ nouveau requis.

- **Filtres** (rangée de boutons bascule, état dans `ConsoleApp`) : Tous /
  En cours / Échecs / Bloqués / Terminés, + bascule « Sessions SSH »
  (affichées/masquées). Compteurs sur chaque filtre (« Échecs · 2 »).
- **Recherche texte** : champ filtre insensible à la casse sur nom, tâche,
  avancement et commande SSH ; fonction pure `agent_matches(agent, query)`.
  Incluse : coût faible, testée (hypothèse documentée).
- **Regroupement** : en vue « Tous », sections « Actifs et échecs » (en
  cours, bloqués, échecs — jamais masqués) puis « Historique (N terminés) »
  replié par défaut, dépliable. Tri dans chaque groupe : `started_at`
  décroissant (les sans-date en dernier, ordre snapshot stable).
- **Cartes riches** : nom en titre (T06), badge statut, tâche, avancement
  tronqué + détails, méta complète (démarrage HH:MM local, écoulé/relatif,
  nombre de sessions SSH rattachées « 3 sessions SSH »), sessions SSH
  repliées (T06) avec puces worktree/branche/machine et détails dépliables.
- **Compteurs libellés** (T06) et état vide par filtre (« Aucun agent en
  échec. ») avec action de réinitialisation du filtre.
- Le compteur d'alerte de la vue Activité (architecture) réutilise les
  mêmes fonctions pures.

## F3 — Panneau Eve

Vue Eve, onglets [Settings] [Configuration] [Outils & Skills] [Console VM],
sous la section Système Eve (F1). Données d'inventaire : `eve-info.json`
généré par le bridge, persisté par le serveur dans
`C:\Users\Public\eve-chat\eve-info.json`, surveillé par l'app.

### F3a — `eve-info.json` et édition de configuration

Correction 03:08 : settings et fichiers de configuration en **lecture et
écriture**. L'inventaire outils & skills reste en lecture.

#### Allowlist stricte (7 fichiers, vérifiés existants le 21/12 03:08)

| `path_key` | Fichier VM | Nom affiché |
|---|---|---|
| `agents` | `~/AGENTS.md` | AGENTS.md |
| `soul` | `~/SOUL.md` | SOUL.md |
| `identity` | `~/IDENTITY.md` | IDENTITY.md |
| `user` | `~/USER.md` | USER.md |
| `memory` | `~/MEMORY.md` | MEMORY.md |
| `tools` | `~/TOOLS.md` | TOOLS.md |
| `proactive` | `~/PROACTIVE_PREFERENCES.md` | PROACTIVE_PREFERENCES.md |

Le `path_key` est une énumération fermée des deux côtés (app et bridge) :
aucun chemin libre ne traverse le protocole, aucune traversée possible.
Aucun autre fichier n'est lu pour `eve-info.json` hors : frontmatters des
skills (ci-dessous), sondes `--version`, `/etc/os-release`,
`/proc/sys/kernel/hostname`, `/etc/timezone`, et le résumé settings optionnel
`~/workspace/eve-chat-v2/eve-settings.json`. Jamais `token.txt`, `.env`,
credentials, clés, ni aucun fichier sous `~/.ssh`, `~/.aws`, `~/.gnupg`.

#### Schéma `eve-info.json` (exact)

```json
{
  "schema": 1,
  "generated_at": "2026-12-21T03:20:00+01:00",
  "settings": {
    "agent_name": "Eve",
    "model": "Muse Spark",
    "timezone": "Europe/Paris",
    "proactivity": "Résumé court des préférences de proactivité…",
    "hostname": "muse",
    "os": "Debian GNU/Linux 12"
  },
  "config_files": [
    { "key": "agents", "name": "AGENTS.md", "path": "~/AGENTS.md",
      "size_bytes": 16526, "mtime": "2026-12-21T02:40:00+01:00",
      "sha256": "…64 hex…", "content": "…texte complet…" }
  ],
  "skills": [
    { "name": "ui-review", "description": "Review any user interface…", "dir": "ui-review" }
  ],
  "tools": [
    { "name": "rustc", "version": "rustc 1.8x.0 (…)" }
  ]
}
```

- `settings.model/timezone/proactivity` : lus de `eve-settings.json` s'il
  existe (fichier maintenu par Eve, créé au déploiement T12) ; replis :
  timezone ← `/etc/timezone` sinon offset local ; proactivity ← premières
  lignes non vides de `PROACTIVE_PREFERENCES.md` tronquées à 280 car. ;
  model ← `null` (l'UI affiche « non renseigné »). `agent_name` ← champ
  `**Name:**` d'`IDENTITY.md` sinon « Eve ».
- `config_files` : les 7 entrées, contenu complet plafonné à 512 Ko par
  fichier (au-delà : `content` tronqué + `"truncated": true`, édition
  désactivée pour ce fichier avec mention explicite).
- `skills` : `~/workspace/custom-skills/*/SKILL.md`, frontmatter YAML
  `name` + `description` (parseur manuel borné : lignes du bloc `---`,
  description tronquée à 240 car.), triés par nom.
- `tools` : sondes fixes `[rustc, cargo, node, python3, git, uv, docker,
  gh, pandoc, semgrep, ffmpeg, coderabbit]`, `<cmd> --version` première
  ligne, timeout 2 s, PATH augmenté (`~/.local/bin`, `~/.cargo/bin`,
  `~/workspace/tools/bin`, `~/workspace/tools/node/bin` + PATH hérité),
  cache 10 min ; absents omis.
- Cadence : régénération toutes les **30 s** et **immédiatement après chaque
  écriture réussie**. Transport : enveloppe `eve_info` (même patron que
  `eve_system`).

#### Protocole d'écriture `eve_file_write`

App → serveur → bridge : `{"type":"eve_file_write","id":"<uuid>","path_key":"tools","content":"…","base_sha256":"…64 hex…"}`.
Le bridge (`bridge/src/info.rs`) :

1. Valide `path_key` ∈ allowlist et `id` UUID ; sinon résultat `error`.
2. Refuse contenu vide (après trim) ou > 512 Ko → `error` explicite.
3. Lit le fichier actuel, calcule son sha256 ; si ≠ `base_sha256` → résultat
   `conflict` avec `current_content` + `current_sha256` (aucune écriture).
4. Copie de sauvegarde datée : `<fichier>.bak-YYYYMMDD-HHmmss` dans le même
   dossier (règle permanente « copie .bak datée avant remplacement »).
5. Écriture atomique : fichier temporaire dans le même dossier + `rename`.
6. Journalise dans `~/workspace/eve-chat-v2/eve-file-writes.jsonl` :
   `{ts, path_key, sha_before, sha_after, backup_name, bytes}`.
7. Répond `{"type":"eve_file_write_result","id":…,"status":"ok","new_sha256":…,"mtime":…,"backup_name":…}`
   ou `{"status":"conflict","current_content":…,"current_sha256":…}` ou
   `{"status":"error","error":"…"}` ; puis régénère et pousse `eve_info`.

Tests bridge sur répertoire temporaire (jamais les vrais fichiers en test
unitaire) : allowlist, conflit, refus vide/>512 Ko, backup + atomique +
journal (T12).

#### UI Configuration (éditeur)

- Sélecteur des 7 fichiers (nom, taille, mtime, sha court 8 car.).
- Éditeur texte monospace multiligne, sélectionnable/copiable, chargé avec
  son `sha256` de base ; indicateur « modifié » dès que le tampon diffère ;
  bouton **Enregistrer** (désactivé si non modifié ou envoi en cours) ;
  bouton **Recharger** (reprend le contenu `eve-info` courant ; si modifié,
  libellé « Recharger (perd les modifications) »).
- Recherche simple : champ + compteur d'occurrences + bouton « Occurrence
  suivante » qui place le curseur (état `TextEdit`).
- Après succès : « Enregistré · sauvegarde `TOOLS.md.bak-20261221-032015` » ;
  mention permanente : « Pris en compte au prochain échange avec Eve. »
- Conflit : dialogue « Le fichier a changé sur la VM depuis le chargement »
  avec [Recharger la version VM] / [Écraser avec ma version] (réémet avec
  `base_sha256 = current_sha256`) / [Annuler]. Aucune écrasement silencieux.
- Pas de réponse sous 15 s : erreur « pas de réponse du bridge » (état
  conservé, réessai possible). Fichier `truncated` (> 512 Ko) : édition
  désactivée pour ce seul fichier, avec mention explicite — garde-fou de
  taille, pas un mode du panneau.
- Machine à états pure testée : `SaveState { Idle, Saving, Saved{backup},
  Conflict{current_sha}, Error(String) }` + transitions sur résultats.

#### UI Settings et Outils & Skills

- **Settings** : cartes de résumé (agent, modèle, timezone, proactivité,
  hôte, OS, fraîcheur `eve-info`) et boutons « Éditer » qui basculent vers
  Configuration avec le fichier porteur du réglage sélectionné (SOUL,
  IDENTITY, USER, PROACTIVE_PREFERENCES). Les faits runtime (modèle) ne sont
  pas éditables : ils ne sont pas des fichiers d'Eve. Interprétation
  documentée en hypothèses.
- **Outils & Skills** (lecture) : tableau outils (nom, version) ; liste des
  skills (nom + description) avec champ de filtre texte.

### F3b — Console VM (`eve_command`)

App → serveur → bridge : `{"type":"eve_command","id":"<uuid>","cmd":"echo ok"}`.
Le bridge (`bridge/src/exec.rs`) exécute `bash -lc <cmd>`, cwd `$HOME`,
stdin fermé, PATH augmenté (même liste que les sondes), **timeout 30 s**
(kill de l'enfant, `error: "timeout 30 s"`, `exit: null`), exécutions
**sérialisées** (un mutex ; les suivantes attendent). Sorties plafonnées :
stdout ≤ 16 Kio, stderr ≤ 4 Kio (troncature sur frontière de caractère +
`truncated: true`). Réponse :
`{"type":"eve_command_result","id":…,"exit":0,"stdout":"…","stderr":"","duration_ms":123,"truncated":false,"error":null}`.

Historique : le serveur, à chaque résultat, ajoute une ligne à
`C:\Users\Public\eve-chat\eve-commands.jsonl`
(`{id, ts, cmd, exit, duration_ms, truncated, stdout, stderr}` ; `cmd`
retrouvé dans la table des requêtes en attente) et réécrit le fichier
atomiquement en gardant les **20 dernières** lignes. L'app charge et
surveille ce fichier : l'historique survit aux redémarrages.

UI Console VM : champ commande (Entrée ou bouton Exécuter ; désactivé si
vide ou exécution en cours), état « exécution… (max 30 s) », résultat :
badge « Succès · code 0 » / « Échec · code N » / « Timeout », durée,
blocs stdout/stderr monospace sélectionnables avec boutons Copier, mention
de troncature ; historique 20 (heure, commande tronquée, badge, dépliable
vers la sortie). Pas de réponse sous 35 s : erreur explicite (serveur/bridge
pas à jour ?).

**Frontière de confiance** : `eve_command` donne un shell sur la VM. Le
serveur ne relaie `eve_command`/`eve_file_write` que depuis le rôle
`client` (l'app de l'utilisateur, authentifiée par token sur le tailnet) et les
résultats que depuis le rôle `bridge`. C'est le même niveau de confiance que
le token du chat ; la spec le dit explicitement pour que l'acceptation le
vérifie (un `eve_command` émis par un rôle bridge est ignoré — test serveur).

## Protocoles additifs

Enveloppes ajoutées à `eve-chat-common` (`Envelope`, tag `type` minuscule) :

| Type | Émetteur → destinataire | Charge utile | Effet serveur |
|---|---|---|---|
| `eve_system` | bridge → serveur | `system: Value` | persiste `eve-system.json` (atomique) |
| `eve_info` | bridge → serveur | `info: Value` | persiste `eve-info.json` (atomique) |
| `eve_file_write` | client → bridge | `id, path_key, content, base_sha256` | relais aux bridges seuls |
| `eve_file_write_result` | bridge → client | `id, status, new_sha256?, mtime?, backup_name?, current_content?, current_sha256?, error?` | relais aux clients seuls |
| `eve_command` | client → bridge | `id, cmd` | relais aux bridges seuls + table d'attente |
| `eve_command_result` | bridge → client | `id, exit?, stdout, stderr, duration_ms, truncated, error?` | relais clients + historique `eve-commands.jsonl` |

Mécanique serveur : `Fanout` gagne un ciblage de rôle (`All` par défaut,
comportement actuel inchangé pour msg/typing/presence ; `Bridge` pour les
requêtes, `Client` pour les résultats) ; la tâche d'écriture filtre par rôle
de la connexion. `persist_status` est généralisé en `persist_json(path,
value)` (tmp + rename, mêmes garanties).

Côté app : `data::parse_ws_envelope` reconnaît `eve_file_write_result` et
`eve_command_result` (les autres types restent `Ignored`) ;
`build_eve_file_write_envelope` / `build_eve_command_envelope` ;
`ChatCmd::EveFileWrite` / `ChatCmd::EveCommand` transitent par le thread
`chat_ws` existant (même connexion rôle client, ADR 0002).

**Rétrocompatibilité** : un serveur ancien échoue à parser les nouvelles
variantes et les ignore (`Err(_) => continue`) ; une app ancienne ignore les
nouveaux types ; un bridge ancien ignore les trames non-chat. Aucun crash
dans aucun sens. Ordre de déploiement : bridge + serveur d'abord, app
ensuite ; l'app affiche une erreur explicite si un résultat n'arrive pas.

## Implementation Decisions

- **Modules app** : `theme` (tokens, badges, focus, contrastes), `widgets`
  (rendu générique : badges, cartes, jauges, sparklines, focus_ring),
  `ui_logic` (fonctions pures testées), `ui_agents`, `ui_chat`,
  `ui_commands` (existants) ; **nouveaux** : `ui_system` (F1), `ui_eve`
  (F3 : onglets Settings/Configuration/Outils & Skills/Console VM). `data`
  gagne les parseurs `parse_eve_system`, `parse_eve_info`,
  `parse_eve_commands` et les enveloppes sortantes ; `SourceKind` gagne
  `EveSystem`, `EveInfo`, `EveCommands`.
- **Watcher** : `start_watcher` surveille le dossier `EVE_DIR`
  (NonRecursive) + `results/` au lieu de fichiers individuels — les
  nouveaux fichiers peuvent ne pas exister au démarrage ; `classify_path`
  route par nom. Repli polling 1 s étendu aux trois nouveaux fichiers ;
  `reload_all` les recharge.
- **Bridge** : modules `system`, `info`, `exec` à côté de `main.rs`
  (daemon/watch/send inchangés dans leur contrat) ; ticks : status 5 s
  (inchangé), system 3 s, info 30 s + après écriture. Dépendance ajoutée :
  `libc` (statvfs) — `Cargo.lock` du bridge commité avec le ticket.
- **Serveur** : ciblage `Fanout`, `persist_json`, historique commandes
  (rotation 20, fonction pure testée), table d'attente `id → cmd`.
- **Frontières** : aucun module existant ne change de responsabilité ;
  `executor.rs` et le contrat Eve Run sont intouchés ; `data.rs` reste sans
  dépendance UI ; toute logique nouvelle testable vit en fonctions pures
  (`ui_logic`, `data`, modules bridge) — le rendu egui n'est pas testé
  unitairement (patron v4).
- **Police de secours** : `assets/fonts/DejaVuSans.ttf` + `LICENSE-DejaVu`
  dans le repo app, `include_bytes!`, enregistrée en fallback dans
  `apply_style` (familles Proportional et Monospace).
- **Reduced-motion** : FFI `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`
  sous `#[cfg(windows)]`, lu au démarrage puis toutes les 10 s dans `pump` ;
  hors Windows : `false`. Aucun crate ajouté.
- **Version** : `Cargo.toml` 0.4.0 → 0.5.0 en T14 ; `Cargo.lock` régénéré
  par le build et commité.
- **Branches** : une branche `ticket/tNN-<slug>` + worktree par ticket sur le
  PC ; merges tickets → `integration/ui-v5` libres (autonomie 03:03) ;
  `integration/ui-v5` → `main` seulement si toutes les portes sont vertes.

## Testing Decisions

- TDD par ticket (skill mp-tdd) : les tests nommés dans chaque ticket sont
  écrits rouges d'abord, à des coutures publiques pures (parseurs, libellés,
  ratios, machines à états, deltas `/proc`), jamais sur des détails de
  rendu. Les valeurs attendues viennent des formules (WCAG, arithmétique
  `/proc`) et des fixtures, pas du code testé.
- Baseline : les 67 tests v4 restent verts à chaque ticket (les seuls tests
  modifiés sont ceux qui encodaient un comportement fautif : `heure_hhmm`,
  libellé « échec (3) » — remplacés dans T02/T03 avec justification).
- Bridge et serveur : `cargo test` dans `eve-chat-v2` (common + server) et
  dans le bridge ; tests d'écriture F3a sur répertoires temporaires.
- Preuve rendue (skill frontend-ui-engineering, finish-gate) : captures
  avant/après sur le PC à 1240×760 et 820×520, tab-through clavier,
  re-mesure des contrastes touchés, suite de tests verte. Pas de preuve
  visible = pas « fait ».
- Acceptations bout en bout : T10 (jauges vivantes + péremption simulée),
  T12 (aller-retour d'édition + conflit provoqué), T13 (`echo` de bout en
  bout + timeout + échec), T14 (smoke Eve Run + chat inchangés).

## Portes qualité et merges

À chaque ticket : TDD (rouge → vert), `cargo test` complet vert, revue deux
axes (Standards + Spec, skill mp-code-review) jusqu'à PASS/PASS, captures
avant/après. **À chaque merge** (règle de l'utilisateur 03:03) : diagnostic UI en
plus du workflow habituel — capture fraîche sur le PC, grille ui-review,
re-mesure contrastes et focus ; tout Must = blocage, corrigé avant le merge
suivant. Deux relances max par branche en échec, puis blocage signalé.

Séquence : T01 → (T02 ∥ T07) → T03 → T04 → T05 → T06 → T08 → T09 → **merge
corrections + diagnostic complet** → T10 → T11 → T12 → T13 → T14 (revue
finale, diagnostic final, merge `main`, build release, déploiement).

Graphe bloquant (fichiers disjoints = parallèle possible) :

- T01 bloque tout (tokens partagés, séquentiel premier).
- T02 ∥ T07 après T01 (fichiers disjoints : `ui_logic` vs `ui_chat`+`theme`).
- T03 après T02 (`ui_logic`, `main.rs` partagés).
- T04 après T03 (`main.rs`), T05 après T04 (`main.rs`, `widgets.rs`),
  T06 après T05 (`widgets.rs`), T08 après T05 (`main.rs`).
- T09 après T01–T08 (balayage theme/widgets + conventions).
- T10 après T08 (`main.rs` intégration) et après le diagnostic corrections.
- T11 après T06 et le diagnostic corrections. T12 après T10 (vue Eve),
  T13 après T12 (bridge/common partagés). T14 après tout.

## Déploiement et acceptation (T14)

1. Revue deux axes finale + diagnostic UI final verts sur `integration/ui-v5`.
2. Merge `integration/ui-v5` → `main` (repo local, autonomie 03:03, portes
   vertes exigées).
3. Déploiement bridge (VM : build release, redémarrage daemon) et serveur
   (PC : build, redémarrage de la tâche `EveChatServer`) **avant** l'app.
4. Build release app sur le PC ; localisation de l'exe déployé (processus en
   cours / raccourci), copie datée `eve-console-app.exe.bak-YYYYMMDD-HHmm`,
   remplacement, relance.
5. Captures d'acceptation : vue Activité, vue Eve (Système, Configuration,
   Console VM), fenêtre minimale, reduced-motion.
6. Smoke : commande Eve Run réelle, message chat aller-retour, `echo` VM,
   édition marqueur TOOLS.md aller-retour (T12).
7. Hygiène SSH : aucun orphelin `cmd/powershell`, aucun `CloseWait` ancien
   (procédure AGENTS.md) ; rapport final à l'utilisateur.

## Hypothèses et décisions (grill-me sauté)

L'utilisateur dort : `grill-me` est sauté, `grill-with-docs` est appliqué sur le
diagnostic, les ADR et le glossaire. Chaque hypothèse ci-dessous est un
choix par défaut documenté, réversible sur son mot :

1. **Layout** : vues Activité/Eve dans le panneau central, chat épinglé,
   agents à gauche (justifié en Architecture). Alternative écartée :
   panneau droit.
2. **F1 = VM d'Eve** (correction 03:06) ; cadence 3 s ; historique 40
   échantillons ; `libc` pour `statvfs` plutôt qu'un parse de `df` (fragile)
   ou une dépendance de collecte lourde ; GPU via `nvidia-smi` si présent,
   sinon `null` honnête.
3. **F2 recherche texte incluse** (coût faible, fonction pure).
4. **F3a lecture+écriture** (correction 03:08) ; settings runtime (modèle)
   non éditables car non portés par un fichier d'Eve — l'onglet Settings
   renvoie vers l'édition des fichiers porteurs. `eve-settings.json`
   maintenu par Eve pour modèle/timezone/proactivité.
5. **F3b** : `bash -lc`, sérialisé, timeout 30 s, plafonds 16 Kio/4 Kio,
   historique côté serveur (survit aux redémarrages des deux côtés).
6. **BORDER_STRONG `#6B7078`** plutôt que `#62666F` du diagnostic (échoue
   sur RAISED : 2,73 < 3).
7. **Échelle typographique** : SECONDARY 13 (distingué par la couleur),
   META 12, MONO 12.
8. **Police de secours DejaVu Sans** embarquée (~700 Ko) plutôt que
   substitution de glyphes dans le texte (le contenu d'Eve ne doit pas être
   altéré).
9. **Reduced-motion** par FFI user32 plutôt qu'un crate `windows` complet.
10. **Tickets en `docs/ui-v5/tickets/`** (versionnés) plutôt que
    `.scratch/` : la phase 0 est un livrable documentaire du chantier.

## Bootstrap mp- constaté

État du repo `eve-console-app` au 21/12 : `GLOSSARY.md` présent ;
`docs/` présent (specs v1/v3/v4, `docs/adr/0001–0004`,
`docs/eve-ssh-wrapper.md`) ; `.scratch/` présent (issues des chantiers
précédents, ex. `.scratch/ui-v4/issues/01–07`) mais **absent du
`.gitignore`** (qui ne couvre que `target/` et `*.log`) ; aucun `AGENTS.md`
de repo ; **aucun remote** (`git remote -v` vide) donc aucun label GitHub
possible. Pattern local retenu : spec + tickets Markdown versionnés sous
`docs/ui-v5/` avec arêtes bloquantes écrites dans chaque ticket (équivalent
local des `blocked_by`), glossaire et ADR existants réutilisés tels quels ;
le bootstrap n'est pas modifié pendant ce chantier (phase docs seule).

## Further Notes

- Le test v4 `heure_hhmm` (`ui_logic.rs:579-581`) encode le comportement
  fautif de M1 : T02 le remplace, ce n'est pas une régression.
- `CmdState::label` produit « échec (3) » (testé dans `theme.rs`) : T03 le
  remplace par « Échec · code 3 » (S11) et met à jour le test.
- Le watcher v4 surveille des fichiers individuels : les nouveaux fichiers
  F1/F3 peuvent ne pas exister au premier démarrage — d'où la surveillance
  du dossier (Implémentation). Point dur à prouver en T10 (démarrage sans
  `eve-system.json`, puis apparition).
- egui 0.32 ne distingue pas focus et survol dans `WidgetVisuals` : l'anneau
  2 px est peint manuellement (`focus_ring`). Le rendu exact du focus et le
  défilement clavier des `ScrollArea` restent à prouver par tab-through sur
  le PC (non vérifiables depuis le code, comme le note le diagnostic).
- La scrollbar egui 0.32 tire ses couleurs des visuels de widgets : T09 doit
  identifier la paire réelle dans les sources egui 0.32 sur le PC avant de
  fixer le token `SCROLL_THUMB` (≥ 3:1 vs fond de piste).
- `eve-info.json` transporte le contenu complet des 7 fichiers (~30–60 Ko
  aujourd'hui) toutes les 30 s sur le WebSocket : comparable au snapshot de
  statut actuel, acceptable sur le tailnet.


---

## Amendement 2026-12-21 03:19 — F1 RAM balloon-aware (baseline mesurée)

Source : baseline mesurée sur la VM d'Eve le 21/12/2026 ~03:16 (`/proc/meminfo`, `/proc/pressure/*`). L'hôte reprend 6,3 Go via le pilote balloon virtio : MemTotal 8 189 768 kB, **Balloon 6 304 952 kB**, MemAvailable 234 644 kB. Le calcul naïf `(MemTotal − MemAvailable) / MemTotal` afficherait **97,1 % en permanence** alors que la pression réelle est faible (PSI memory `some avg300 = 0,18 %`) : faux signal permanent, interdit.

Formule obligatoire côté bridge :

- `total_effectif = MemTotal − Balloon` (1 884 816 kB à la mesure).
- `utilisé_effectif = total_effectif − MemAvailable`.
- **Jauge RAM = `utilisé_effectif / total_effectif`** (87,6 % à la mesure).
- Balloon affiché séparément en secondaire : « Réservée par l'hôte (balloon) : X Gio » — jamais compté comme utilisé par Eve.
- Afficher aussi : MemAvailable en valeur absolue, swap utilisé + zswap (« swap 45 %, dont 370 Mio compressés en RAM »), pression PSI memory `some avg60` (`/proc/pressure/memory`) comme indicateur de souffrance réel.
- Seuils d'alerte RAM : `MemAvailable / total_effectif < 10 %` **et** PSI memory `some avg60 > 5 %` (jamais le pourcentage naïf). La couleur de jauge RAM suit ces seuils, pas le seul pourcentage.
- Champ `Balloon` absent de `/proc/meminfo` → retomber sur MemTotal (total_effectif = MemTotal).
- Champs `eve-system.json` ajoutés : `mem_total_kb`, `balloon_kb` (nullable), `mem_available_kb`, `mem_used_effective_pct`, `swap_used_pct`, `zswapped_kb`, `psi_memory_some_avg60`, `psi_cpu_some_avg60`.
- Disques mesurés : `/` 8,1 Go (11,6 %), `/home/<utilisateur-vm>` 161,0 Go (5,3 %) via statvfs. Uptime court normal (redéploiements runtime), jamais présenté comme incident. Si top processus un jour : libeller « processus visibles » (leur somme RSS ≠ RAM utilisée : slab noyau, shmem, cache).

Tests d'acceptation F1 (fixtures) :

1. Valeurs baseline ci-dessus → jauge 87,6 % (±0,5), balloon 6,0 Gio affiché séparément, aucun état « saturée » (PSI 0,18 %).
2. Fixture sans champ Balloon → jauge = (Total − Available)/Total, pas de crash.
3. Fixture MemAvailable < 10 % du total effectif + PSI > 5 % → état d'attention visible (icône + texte, jamais couleur seule).
4. GPU absent → texte « aucun », aucune jauge.
5. Fraîcheur : horodatage de collecte affiché ; bridge muet → « données périmées » explicite.

---

## Amendement 2026-12-21 10:33 — cadence du diagnostic UI (décision de l'utilisateur)

Règle initiale (03:03) : diagnostic UI relancé à chaque merge de ticket.
Décision de l'utilisateur (10:33, « accélérer ») : le diagnostic UI complet
(capture fraîche + grille ui-review + re-mesure contrastes/focus) ne se
relance plus qu'aux clôtures de vague et avant le merge vers main :

- Vague corrections (T01→T09) : diag UI complet après le merge de T09.
- Vague features (T10â†’T13) : aucun diag aux merges T10, T11, T12 ;
  diag UI complet après le merge de T13.
- T14 : diag UI final avant le merge vers main (inchangé, obligatoire) ;
  un Must ouvert interdit le merge vers main.

Tout le reste est inchangé : TDD, tests verts sur le PC de l'utilisateur,
revue deux axes Standards+Spec par ticket, captures d'acceptation des
features, parallélisme des fichiers disjoints. Le gain visé est le temps
de diag par ticket, pas les portes de qualité.
