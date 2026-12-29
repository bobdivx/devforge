# Builder et agents

Les agents sont **attachés à un projet**, pas à une nav globale.

```
Workspace
 └── Projet
      ├── Agents required (Ops, Deploy, Reviewer) — seed à la création
      ├── Agents custom (utilisateur)
      └── Sous-agents spawnés pour une tâche (parent requis)
```

Chat toujours scoped `project_uuid`. Historique persisté.

## Rôles

| Kind | Qui | Exemple |
|------|-----|---------|
| `required` | Système | deploy, ops, reviewer |
| `custom` | Toi | Agent métier |
| `subagent` | Spawn parent | Fix tests, audit env |

## Posture

Les agents **agissent** : diagnostiquer → corriger (fichiers, env, deploy) → vérifier → rapporter. Ils ne se contentent pas de « tu devrais… ». Confirmation seulement pour actions destructives, choix produit ambigus, ou credentials manquants.

## Accès web

Les agents de projet et les bots assistant peuvent chercher sur le web (`web_search`) et ouvrir une page publique (`web_fetch`) : texte, HTML source, liste des CSS, JS et images liés. Les agents qui écrivent dans le projet, et le bot dédié d'une app, peuvent enregistrer ces fichiers avec `web_save`.

Limites : HTTP(S) public uniquement ; adresses privées, locales et métadonnées cloud refusées ; pas d'identifiants envoyés ; taille et délai plafonnés. Sur l'installation Docker, `web_fetch` rend le DOM après JavaScript dans un conteneur Chromium séparé : utilisateur non privilégié, capacités retirées, bac à sable Chromium conservé, aucun montage de `/data` ni du socket Docker, racine en lecture seule, 512 Mo, 1 CPU, 256 processus. Ce conteneur est sur un réseau interne dont le pont n'a pas d'adresse IPv4 côté hôte, donc il ne joint ni le réseau local ni les services de l'hôte ; il ne sort que par un proxy qui réapplique les refus SSRF, y compris pour les websockets. Le proxy reste démarré à la demande (128 Mo). Sans Docker utilisable, un Chromium local n'est lancé que hors root et avec son bac à sable. Sinon, le HTML initial est renvoyé avec un message clair. Un seul rendu à la fois, 15 s, texte plafonné à 16 000 caractères, HTML plafonné à 2 Mo. Pas de profil ni de cookie. L'image gagne Chromium (environ quelques centaines de Mo).

## Skills

Les bots et les agents de projet listent les skills (`list_skills`) et n'en chargent un (`load_skill`) que pour la tâche en cours. Voir [[Skills]].

## Scaffold depuis un prompt

1. Wizard builder → `POST /api/v1/projects/scaffold` `{ title, prompt }`
2. Projet `draft` + agent Deploy seedé
3. Auto-kick idempotent du tour LLM (~500 ms)
4. Outils typiques : `create_github_repo` → `write_project_file` → `upsert_env_var` → `trigger_deploy` → logs / smoke
5. Workspace : messages + preview dès que l’app est `live`

Si le LLM est en **stub** : badge dans l’UI, pas de génération réelle. Configure **Settings → Agents / LLM**.

## API

- `GET/POST /api/v1/projects/{uuid}/agents`
- messages : `GET/DELETE .../agents/{agent}/messages`
- `POST /api/v1/agent/chat` (contexte + ~20 derniers tours)
- `GET/POST/DELETE /api/v1/llm/*` — providers (admin, hot-reload)

Tools locaux listés : `GET /api/v1/agent/tools`. Extensions : [[MCP]].
