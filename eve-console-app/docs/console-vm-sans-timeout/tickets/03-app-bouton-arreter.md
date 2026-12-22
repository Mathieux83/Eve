# 03: App Eve Console — bouton Arrêter console VM

**What to build:** suppression échéance 35 s, temps écoulé, bouton Arrêter actif uniquement pendant l'exécution, état « Arrêt en cours… », badge « Arrêtée », échec d'envoi géré.

**Blocked by:** None (contrat figé dans la spec).

**Status:** ready-for-agent

- [ ] Aucun timeout app : Running sans échéance
- [ ] Arrêter visible/actif seulement en Running
- [ ] Résultat arrêté : badge « Arrêtée », console libérée
- [ ] Échec d'envoi annulation : retour Running + message
- [ ] cargo test vert, chiffres cités
