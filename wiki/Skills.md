# Skills

Les skills sont des consignes réutilisables (`SKILL.md`) pour les bots et les agents de projet.

## Chargement

Le prompt ne reçoit que le catalogue (identifiant, nom, description). Le corps est lu avec `load_skill` quand la tâche en a besoin.

Un skill est **non fiable** : il ne contourne ni les accords, ni les permissions, ni les secrets.

## Portées

- **Compte** : bots de l'assistant.
- **Projet** : agents de ce projet seulement. Un agent ne voit pas les skills d'un autre projet. Il voit aussi les skills du compte, en lecture.

Les agents de projet qui installent, créent, modifient ou retirent un skill s'arrêtent sur une demande. Le propriétaire approuve dans **Skills**.

## Page

`/app/skills` : liste, création, import d'une URL ou d'un `SKILL.md`, modification, retrait, et validation des demandes.

Stockage : fichiers sous le volume de données (`skills/`), sans migration SQL.

## API

- `GET/POST /api/v1/skills`
- `GET/DELETE /api/v1/skills/{id}`
- `POST /api/v1/skill-approvals/{id}` `{ "approve": true }`
