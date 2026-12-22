# Spec — Eve Console UI v4 moderne

## Problem Statement

L'utilisateur utilise Eve Console toute la journée pour suivre Eve, ses sous-agents, les commandes Eve Run et le chat. L'interface v3 fonctionne, mais sa hiérarchie visuelle est trop plate : le texte secondaire est petit et peu contrasté, les cartes manquent d'air, les statuts se distinguent mal d'un coup d'œil (un échec ne saute pas aux yeux), la sortie des commandes n'est ni copiable ni repliable, et le chat ne distingue pas assez clairement ses messages de ceux d'Eve. La section sous-agents liste les workers en cartes uniformes sans regroupement par worker.

## Solution

Refondre le rendu de l'app bureau dans un style sombre raffiné inspiré de Linear et Raycast : échelle typographique claire, grille d'espacement 4/8 px, palette à trois niveaux de gris et un seul accent indigo, badges de statut à icônes, section sous-agents divisée par worker (« Sous-Agent X »), commandes copiables et repliables avec durée honnête, chat en bulles alignées par auteur avec avatars et horodatage HH:MM. Aucun comportement ne change : mêmes sources de données, même exécuteur, même chat, mêmes limites d'affichage.

## User Stories

1. As the user, I want des titres de section nettement plus grands que le texte courant, so that je repère la structure de l'app d'un coup d'œil.
2. As the user, I want un texte secondaire plus grand et plus contrasté, so that je lis les détails sans fatiguer mes yeux.
3. As the user, I want des cartes aérées avec des espacements réguliers, so that l'interface paraît calme et professionnelle.
4. As the user, I want une section par worker intitulée « Sous-Agent X » avec son nom, so that je sais immédiatement qui fait quoi.
5. As the user, I want la tâche de chaque worker en gras avec sa description tronquée sur une ligne, so that je survole l'avancement sans ouvrir chaque carte.
6. As the user, I want déplier les détails d'un worker au clic, so that je lis le texte complet quand j'en ai besoin.
7. As the user, I want l'heure de début et la durée de chaque worker en métadonnées discrètes, so that je juge si un travail traîne.
8. As the user, I want des badges de statut avec icônes distinctes, so that je distingue en cours, terminé, échec et expiré sans lire le texte.
9. As the user, I want qu'un échec soit repérable immédiatement (badge rouge plein, carte soulignée), so that je réagis vite.10. As the user, I want copier la sortie d'une commande en un clic avec un retour « Copié », so that je colle le résultat dans un rapport sans sélectionner le texte à la souris.
11. As the user, I want la durée d'exécution affichée quand elle est dérivable honnêtement, so that je compare les commandes sans chiffre inventé.
12. As the user, I want replier la sortie des commandes, so that la liste reste compacte quand je cherche une commande précise.
13. As the user, I want mes messages à droite en teinte accent et ceux d'Eve à gauche en surface neutre, avec avatar initiale, so that je suis la conversation comme dans une messagerie moderne.
14. As the user, I want l'heure HH:MM sur chaque message, so that je situe les échanges dans la journée.
15. As the user, I want que le chat défile automatiquement vers le dernier message, so that je vois toujours la réponse d'Eve arriver.
16. As the user, I want un champ de saisie arrondi et un bouton Envoyer bien visible, actif seulement quand il y a du texte, so that l'envoi est évident et sans erreur.
17. As the user, I want des états hover et focus visibles avec des transitions courtes, so que l'interface répond sans animation lourde.
18. As the user, I want des contrastes conformes WCAG AA et une navigation au clavier complète, so that l'app reste utilisable longtemps et sans souris.
19. As the user, I want que rien ne change au comportement (données, exécuteur, chat, limites 100 messages / 10 commandes), so that la v4 ne casse pas mes habitudes ni les 41 tests existants.

## Implementation Decisions

- **Design tokens** centralisés dans un module de thème : fonds app #0F1115, panneau #14161D, surface #171A21, relevé #1F232E ; bordure #262B36 ; texte #EDEFF5 ; secondaire #A9B3C7 ; accent indigo #5E6AD2 (remplissage), accent texte #9AA6FF, sur-accent blanc ; sémantiques vert #4CC38A / texte #5BD69B, rouge #E05A5A / texte #FF9D9D / plein échec #C93A3A, ambre #E8B34C / texte #F0C05A, violet bloqué #A37DE8 / texte #C4A8F5. Coins : cartes 8, contrôles 6, badges pilule. Espacements multiples de 4/8 : padding cartes 16, écarts de sections 16–24.
- **Échelle typographique** : titre app 20 gras, titre de section 16 gras, titre de carte 14 gras, corps 13, secondaire 12,5, métadonnées 11,5–12, monospace 12,5. Le « semibold » est rendu par le gras egui (pas de famille semibold embarquée).
- **Badges** : mapping pur statut → badge (couleur, texte, icône dessinée au painter : point pulsant, coche, croix, horloge, pause, point neutre). Agents : en cours = accent pulsant, terminé = vert coche, échec = rouge plein croix, bloqué = violet pause, inconnu = neutre. Commandes : en cours = accent pulsant, succès = vert coche, échec (code) = rouge plein croix, en attente = neutre horloge, expirée = ambre horloge (en attente depuis plus de 600 s, aligné sur l'expiration de l'exécuteur). Le badge échec est plein pour être repéré immédiatement ; la carte en échec reçoit un liseré rouge renforcé.- **Sections Sous-Agent X** : un regroupement pur numérote les agents du snapshot dans l'ordre d'affichage (1..N, stable tant que l'ordre ne change pas). En-tête : « Sous-Agent X » + nom du worker + badge. Corps : tâche d'agent en gras, avancement tronqué sur une ligne (ellipsis), métadonnées (démarrage HH:MM, durée écoulée si en cours, sinon ancienneté relative), bouton Détails dépliable au clic et au clavier révélant tâche et avancement complets. La barre d'activité des agents en cours passe à l'accent.
- **Commandes** : la durée est dérivée honnêtement — horodatage de la commande vers mtime du fichier résultat (`.exit` prioritaire, sinon `.txt`) pour les terminées, vers maintenant pour les en cours ; absente sinon. Sortie en bloc monospace sur fond relevé, bouton Copier (copie l'extrait affiché, retour « Copié » ~1,5 s), bloc repliable (ouvert par défaut, comportement actuel préservé). Bouton Arrêter et interrupteur de l'exécuteur inchangés.
- **Chat** : bulles alignées (Eve à gauche surface relevée, l'utilisateur à droite teinte accent), avatar circulaire à initiale (E / U), en-tête auteur + HH:MM (ancienneté en infobulle), largeur de bulle bornée à ~75 % du panneau. Défilement automatique conservé (ancrage bas existant). Saisie : cadre arrondi 12 sur surface, champ sans bordure interne, bouton Envoyer accent actif uniquement si le texte trimmé est non vide et le chat connecté (comportement actuel). Entrée, Alt+Entrée/Ctrl+J/Maj+Entrée, collage multiligne, brouillon hors ligne, Renvoyer et « Eve écrit… » inchangés.
- **Micro-interactions** : survol des cartes animé 150–200 ms (fondu de remplissage/liseré accent), anneau de focus accent sur les contrôles, pulsation existante conservée pour les statuts en cours. Aucune animation lourde ajoutée.
- **Accessibilité** : paires de contraste testées (texte et secondaire sur chaque niveau de fond ≥ 4,5:1 ; texte de badge sur son fond teinté ≥ 4,5:1 ; blanc sur accent et sur rouge plein ≥ 4,5:1). Boutons icônes avec texte d'aide au survol ; en-têtes dépliables = vrais boutons (Tab + Entrée/Espace).
- **Architecture** : extraction de modules profonds à interfaces étroites — thème (tokens, badges, contrastes), logique UI pure (regroupement, troncature, durées, envoi), rendu agents, rendu commandes, rendu chat. Les modules de données, d'exécuteur et de chat WebSocket et leurs protocoles sont intouchés. Version 0.4.0.

## Testing Decisions

- Un bon test vérifie un comportement à une couture publique, pas un détail de rendu : les coutures v4 sont les fonctions pures (ratio de contraste, mapping badges agents/commandes incl. expiration dérivée, numérotation des sections, troncature une ligne, format et dérivation de durée, condition d'envoi, côté de bulle et initiale d'avatar, format HH:MM).
- Modules testés : thème et logique UI pure (nouveaux tests), les 41 tests existants (données, protocole, exécuteur) restent verts sans modification.
- Prior art : les tests purs du module de données (noms français, littéraux indépendants) ; les valeurs attendues des contrastes viennent de la formule WCAG, pas du code testé.
- Le rendu egui n'est pas testé unitairement : preuve visuelle par captures avant/après sur le PC de l'utilisateur et smoke test bout-en-bout de l'exécuteur après déploiement.

## Out of Scope

- Aucun changement de comportement : sources de données, schéma de snapshot, exécuteur, protocole chat, limites d'affichage, libellés français.
- Pas de suivi automatique des sessions SSH (chantier séparé déjà suivi), pas de nouveau panneau, pas de thème clair, pas de réglages utilisateur.
- Pas de PR GitHub : le repo n'a pas de remote ; commits locaux et rapport.

## Further Notes

- L'interligne exact de 1,35 n'est pas exposé par egui 0.32 par texte ; le rythme vertical est obtenu par la grille d'espacement (item_spacing et espaces de section), ce qui produit l'effet recherché sans hack.
- La durée d'un agent terminé n'est pas affichée comme durée totale : le snapshot ne contient pas d'heure de fin ; seule l'ancienneté du démarrage est honnête.
## Addendum SSH — sessions SSH visibles (couches A + B, décision du 21/12/2026)

### Problème

Les sessions SSH directes lancées par Eve ou ses workers (Tests 1 et 2 du 20/12) sont
invisibles dans la Console : l'app ne lit que `status.json`, `commands.jsonl`,
`chat.jsonl`, et le SSH direct n'enregistre aucun agent. Le retest visible a prouvé le
chemin d'affichage, mais l'enregistrement restait manuel.

### Solution

Deux couches livrées ensemble dans la v4 :

- **Couche A (affichage, app)** : une session SSH est une tâche dans la section de son
  Sous-Agent parent, avec badge « SSH » (icône terminal) + badge de statut ; sans
  parent, elle va dans une section « Sessions SSH ». Carte : résumé de commande en
  monospace tronqué sur une ligne, durée en direct si en cours, puces worktree/branche
  et machine cible, détails dépliables (commande complète sans secret — plafond de
  sécurité 4000 caractères, troncature marquée — départ, durée, code de sortie).
- **Couche B (enregistrement automatique, côté Eve)** : le wrapper `eve-ssh.sh`
  (outillage Eve, VM) enregistre chaque session SSH directe dans `status-source.json`
  avant lancement, puis met à jour statut/code/durée à la fin. Le bridge pousse le
  snapshot toutes les ~5 s ; le serveur persiste `status.json`. Transport vérifié
  additif : bridge et serveur transportent les agents en `serde_json::Value` verbatim,
  aucun filtrage de champs — aucun changement bridge/serveur requis.

### Schéma additif (rétrocompatible)

`agents[]` gagne des champs optionnels, tous avec valeur par défaut au parsing
(`data.rs`, seul écart autorisé à l'intouchabilité, prouvé par test) :

- `kind` : `"agent"` (défaut) ou `"ssh"` ; toute autre valeur retombe sur `"agent"`.
- `parent` : nom du Sous-Agent parent, ou absent.
- `command` : commande complète expurgée des secrets (jamais de token/mot de passe/code ; plafond 4000 caractères, troncature marquée) ; le résumé affiché en dérive (première ligne tronquée).
- `worktree`, `branch` : puces affichées si présentes.
- `exit_code` : code de sortie si terminé.
- `duration_s` : durée totale en secondes si terminé.
- `ssh_id` : identifiant unique de session émis par le wrapper (distingue les
  sessions parallèles homonymes pour l'état déplié).
- `machine` : machine cible affichée en puce si connue (jamais codée en dur
  côté app).

Un ancien `status.json` sans ces champs rend exactement l'UI v4 actuelle (test de
rétrocompatibilité). Un parent inconnu du snapshot envoie la session dans la section
« Sessions SSH » (jamais perdue).

### Couche B — contrat du wrapper

- Enregistrement avant lancement : id unique, `kind=ssh`, `parent` depuis
  `$EVE_WORKER_NAME` si défini, `command` complète expurgée des secrets (le résumé affiché en dérive), `machine`, `started_at`,
  worktree/branche depuis `$EVE_SSH_WORKTREE`/`$EVE_SSH_BRANCH` ou extraction du `cd`
  de la commande.
- Exécution SSH avec les mêmes options Tailscale que l'accès direct ; code de sortie
  propagé à l'appelant (exit explicite : son code ; erreur terminante : 1 ; sinon 0 si la dernière opération réussit, sinon code du dernier programme natif exécuté s'il a échoué, sinon 1).
- Écritures `status-source.json` atomiques sous `flock` (tmp + mv) : lancements
  parallèles sans corruption.
- Rétention : 20 dernières sessions SSH terminées au maximum ; les sessions en cours
  ne sont jamais purgées.
- Tests : session simple, échec (exit ≠ 0), 5 parallèles sans corruption JSON,
  parent présent/absent, rétention.

### Critères d'acceptation (rejoués pour de vrai après déploiement)

1. Test 1 via wrapper, sans injection manuelle : 5 pings parallèles 20–30 s → 5
   sessions `running` visibles dans `status.json` pendant, puis `done` exit 0.
2. Test 2 : 2 worktrees Ytap (`test-w1`/`test-w2`), `git status` via wrapper avec
   worktree/branche → puces présentes dans `status.json` ; nettoyage worktrees +
   branches ensuite.
3. Échec : session exit 3 → `failed` + code 3 dans `status.json` et à l'écran.
4. Rétrocompatibilité : ancien snapshot sans champs SSH → rendu v4 inchangé (test).
5. Aucune régression : tests v3/v4 verts, commandes Eve Run et chat inchangés,
   cadence bridge ~5 s respectée.
6. Capture APRÈS pendant une session SSH en cours ou juste après : sections
   Sous-Agent + badges SSH visibles. Entrées SSH de test purgées après acceptation.

### Hors périmètre

- Détection des sessions via les logs sshd du PC (écartée : fragile, droits admin,
  perd le libellé d'intention).
- Affichage de la sortie SSH dans l'app (le résumé + le code suffisent ; la sortie
  reste dans le terminal de l'appelant).