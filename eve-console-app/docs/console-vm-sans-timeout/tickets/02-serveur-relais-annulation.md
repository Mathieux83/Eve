# 02: Serveur eve-chat — relais authentifié de l'annulation

**What to build:** enveloppe `eve_command_cancel` dans common, relais serveur aux bridges seulement si id en attente et même connexion émettrice ; champ `error` additif dans l'historique.

**Blocked by:** None (contrat figé dans la spec).

**Status:** ready-for-agent

- [ ] Rôle Bridge émetteur : ignoré
- [ ] Id inconnu / autre connexion : aucun relais
- [ ] Id en attente + même connexion : relais bridges
- [ ] Historique : `error` persisté, anciennes lignes lisibles
- [ ] cargo test workspace vert, chiffres cités
