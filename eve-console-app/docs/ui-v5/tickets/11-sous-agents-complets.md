# T11 — F2 : Sous-Agents complets

Branche : `ticket/t11-agents-complets` (worktree dédié).

## Objectif

Rubrique Sous-Agents complète : filtres par statut avec compteurs,
recherche texte, regroupement actifs/historique, cartes riches — sur les
seules données du snapshot existant.

## Diagnostic / Fonction

F2 (brief de l'utilisateur 03:03). Spec : « F2 ». Construit sur les corrections
T06.

## Fichiers

- `src/ui_agents.rs` (filtres, groupes, cartes riches, états vides)
- `src/ui_logic.rs` (`AgentFilter`, `filter_agents`, `agent_matches`,
  `group_agents_v5`, `filter_counts`, `agent_card_meta`)
- `src/main.rs` (état filtre/recherche, rangée de filtres dans le panneau
  gauche)
- `src/widgets.rs` (bouton bascule de filtre avec `focus_ring`, si non
  couvert par l'existant)

## Bloqué par / Bloque

- Bloqué par : T06, T09 + diagnostic post-corrections vert.
- Bloque : T14.

## Tests d'abord (rouges à écrire)

- `filtre_agents_statut` : chaque filtre ne garde que son statut ; la
  bascule SSH masque/affiche les sessions sans toucher aux agents.
- `recherche_agents_texte` : insensible à la casse, cherche nom/tâche/
  avancement/commande SSH ; requête vide = tout.
- `compteurs_filtres` : compteurs par filtre cohérents avec la liste
  filtrée (SSH comptées à part).
- `historique_terminees_replie` : en vue Tous, les terminés sont dans le
  groupe Historique fermé ; échecs et bloqués restent dans « Actifs et
  échecs ».
- `tri_actifs_avant_historique` : `started_at` décroissant dans chaque
  groupe, sans-date en dernier, ordre stable.
- `carte_agent_riche_meta` : méta inclut « N sessions SSH » quand > 0.

## Critères d'acceptation

- Filtres : Tous / En cours / Échecs / Bloqués / Terminés + bascule
  « Sessions SSH », compteurs sur chaque bouton, état conservé pendant la
  session.
- Recherche : filtrage immédiat à la frappe ; état vide par filtre avec
  bouton de réinitialisation.
- Historique replié par défaut ; un échec n'est jamais dans l'historique.
- Cartes : nom, badge, tâche, avancement + détails (T06), méta complète,
  SSH repliées dépliables.
- Aucune donnée nouvelle requise : un ancien `status.json` rend la rubrique
  complète (test de rétrocompatibilité existant conservé).
- Performance : filtrage pur sur ≤ quelques dizaines d'agents, aucun coût
  par frame mesurable.

## Preuves attendues

- `cargo test` vert.
- Captures : chaque filtre, recherche active, historique déplié, état vide.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
