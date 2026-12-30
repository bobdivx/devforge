# Runners

Page `/app/runners` : runners **GitHub Actions self-hosted** gérés par DevForge (crate `runner`).

- Liste, création, sync
- Start / stop / remove
- Logs et jobs
- Stream d’événements `GET /api/v1/runners/events`

Un **stop** désactive le runner (`enabled = 0`) : DevForge ne le relance plus. Un **start** le réactive.

Si GitHub confirme que l’inscription du runner a été supprimée, DevForge arrête le conteneur, le marque désactivé avec une erreur visible, et **conserve le volume**. Recréez le runner (jeton neuf) ou supprimez-le. Une erreur réseau ou GitHub transitoire ne désactive pas le runner.

Les runners encore activés qui crash-loopent pour une autre raison sont relancés avec un backoff basé sur les crashs récents (démarrages très courts), pas sur le compteur Docker cumulé.

Ce n’est **pas** la même chose que les **workers cluster** (compute DevForge). Runners = CI GitHub. Cluster = où tes apps PaaS tournent. Tu peux avoir les deux sur la même machine.

API : `/api/v1/runners`, `.../{id}/logs`, `.../jobs`, `.../{id}/{action}`, `POST /api/v1/runners/sync`.
