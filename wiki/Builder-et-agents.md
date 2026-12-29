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

Limites : HTTP(S) public uniquement ; adresses privées, locales et métadonnées cloud refusées ; pas d'identifiants envoyés ; taille et délai plafonnés. Quand Chromium est présent (image Docker), `web_fetch` peut rendre le DOM après JavaScript via un proxy local qui réapplique ces refus à chaque requête. Sinon, le HTML initial est renvoyé avec un message clair. Un seul rendu à la fois, 15 s, texte plafonné. Pas de profil ni de cookie. L'image Docker gagne Chromium (environ quelques centaines de Mo) ; aucun conteneur supplémentaire.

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
