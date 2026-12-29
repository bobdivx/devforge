# MCP

DevForge est **serveur MCP** (ses tools agent) et **client MCP** (serveurs distants et stdio pour les agents).

## Serveur (tools DevForge)

`GET /api/v1/mcp/tools` — schéma MCP des tools locaux.  
JSON-RPC : `POST /api/v1/mcp`.

Les agents DevForge consomment déjà ce registry en interne.

Outils `assistant_*` (compte authentifié, sans collision avec les routines projet) :
`list_assistant_bots`, `create_assistant_bot`, `update_assistant_bot`, `delete_assistant_bot`,
`list_assistant_messages`, `send_assistant_message`, `list_assistant_routines`,
`create_assistant_routine`, `update_assistant_routine`, `delete_assistant_routine`,
`run_assistant_routine_now`, `list_assistant_memories`, `get_assistant_settings`.
L'identité vient du jeton MCP. Les clés, jetons et secrets ne sont jamais renvoyés.

Transport : MCP Streamable HTTP (réponses JSON, notifications → `202`). Auth Bearer :

- session `df_…` ou token API `dfat_…` (Compte → Tokens) ;
- access token OAuth `dfoa_…` (connecteurs distants, voir ci-dessous).

### Connecteur Grok (et autres clients OAuth)

Dans Grok : **Connecteurs → Nouveau connecteur → Personnalisé**, URL du serveur :
`https://<instance>/api/v1/mcp`. Laisse Client ID / Client Secret vides.

Découverte OAuth 2.1 :

- `401` sur le MCP + `WWW-Authenticate: Bearer resource_metadata="…/.well-known/oauth-protected-resource/api/v1/mcp"`
- `GET /.well-known/oauth-protected-resource[/api/v1/mcp]` (RFC 9728)
- `GET /.well-known/oauth-authorization-server` (RFC 8414)
- `POST /oauth/register` (DCR, RFC 7591) — ou `client_id` en URL https (Client ID Metadata Document ; sans document JSON, la `redirect_uri` doit partager l’origine du `client_id`, ex. `https://grok.com`)
- `GET /oauth/authorize` (PKCE S256 obligatoire) → page de consentement `/oauth/consent/` (session DevForge / Pocket ID)
- `POST /oauth/token` (`authorization_code`, `refresh_token` tournant), `POST /oauth/revoke`

Access token 1 h, refresh 90 jours. Les tokens OAuth ne valent que pour le MCP (pas l’API REST).
Applications connectées et révocation : **Compte → Tokens**. L’URL publique vient de l’URL d’instance
(Admin → Domaine), sinon des en-têtes `Host` / `X-Forwarded-Proto`.

### Plugin Cursor

Le dépôt embarque le plugin `devforge-mcp` (`cursor-plugin/devforge/`, manifeste
`.cursor-plugin/marketplace.json`). L’URL MCP est une variable `DEVFORGE_MCP_URL`
(`https://<hôte>/api/v1/mcp`) : chaque instance est la sienne. Cursor s’enregistre
en OAuth (PKCE) ; la redirection `cursor://anysphere.cursor-mcp/oauth/callback` est acceptée.
Mode d’emploi : [`cursor-plugin/devforge/README.md`](../cursor-plugin/devforge/README.md).

## Client (serveurs distants et stdio)

Page **MCP** (`/app/mcp`) :

- Catalogue (Turso, Slack, GitHub, X, …)
- Coller une URL → `POST /api/v1/mcp/probe` (transport + auth, LAN autorisé, métadonnées cloud refusées)
- Serveur local / conteneur : `transport: stdio` avec `command`, `args`, `env`, `docker_image`
- Import `mcp.json` : `POST /api/v1/mcp/import` (HTTP/SSE **et** entrées `command` / `args` / `env`)
- `GET/POST /api/v1/mcp/servers`
- Tools : `GET /api/v1/mcp/servers/{id}/tools`
- Runtime stdio : `GET /api/v1/mcp/servers/{id}/runtime`, `POST /api/v1/mcp/servers/{id}/restart`
- Transport distant : Streamable HTTP, repli SSE historique (`auto` | `streamable_http` | `sse`)
- Transport local : JSON-RPC ligne à ligne sur stdin/stdout
- OAuth 2.1 : CIMD (`GET /.well-known/mcp-client.json`), DCR, identifiants manuels, refresh automatique

Isolation stdio : argv direct (jamais `sh -c`), `env_clear()` + PATH/HOME minimaux, secrets `env` masqués comme les autres secrets MCP. Si Docker est disponible, `npx` / `uvx` / `node` / `python3` et les images MCP tournent dans un conteneur éphémère (`--rm`, `--cap-drop=ALL`, `no-new-privileges`, 512 Mo, 1 CPU, pas de montage hôte). Sinon, processus local isolé. Variable `DEVFORGE_MCP_STDIO_ISOLATION=auto|docker|local`.

Outils agent : `mcp_list_servers`, `mcp_list_remote_tools`, `mcp_call_tool`.
L’assistant personnel appelle tous les serveurs MCP activés (distants ou stdio). Il peut sonder une URL (`mcp_probe`) et installer un connecteur distant ou stdio (`mcp_install`) après la carte de confirmation. Un jeton ne se colle pas dans le chat : un champ sécurisé l’envoie hors conversation. OAuth : l’utilisateur se connecte comme aujourd’hui, depuis MCP. Si un service manque, le bot peut aussi afficher une carte `connect_mcp` vers `/app/mcp`.

Les agents de projet : le coordinateur et les workers utilisaient déjà MCP. Deploy, réparation et ops peuvent maintenant lister et appeler les connecteurs (les écritures GitHub restent soumises à validation). Le reviewer peut seulement lister. Les rôles de surveillance (runner, actions, crons) restent sans MCP : ils tournent sans personne devant l’écran.

Sans MCP GitHub, `create_github_repo` échoue avec un hint vers Settings → MCP.

## OAuth MCP

Redirect : `/api/v1/mcp/oauth/callback`. Configure l’URL d’instance avant de lancer un flow.
