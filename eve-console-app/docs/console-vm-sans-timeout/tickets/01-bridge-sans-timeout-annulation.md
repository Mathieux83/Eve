# 01: Bridge VM — suppression timeout + annulation

**What to build:** le bridge exécute `eve_command` sans timeout total et honore `eve_command_cancel {id}` par kill du groupe, résultat `exit: null`, `error: "arrêtée par l'utilisateur"`.

**Blocked by:** None (contrat figé dans la spec).

**Status:** ready-for-agent

- [ ] Commande longue jamais coupée par un timer (test)
- [ ] Annulation en cours : kill groupe, 0 orphelin, résultat arrêté
- [ ] Annulation id inconnu/terminé : no-op
- [ ] Sérialisation, stdin fermé, plafonds inchangés
- [ ] cargo test vert, chiffres cités
