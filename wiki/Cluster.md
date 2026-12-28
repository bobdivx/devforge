# Cluster

Un **leader** (control plane + SQLite) et des **workers** (compute). L’identifiant de nœud `id` est le `server_id` des projets : tu choisis sur quelle machine tourne une forge. **Une forge = un nœud**, pas de copie automatique.

La page Cluster liste **toutes les forges** (nœud, rôle, statut app, statut nœud). Accueil et liste projets affichent aussi le nœud.

Enrôlement **100 % UX**. Pas de variables d’environnement pour le rôle ou le join.

## Rôles

| Rôle | Rôle |
|------|------|
| Leader | UI complète, API, SQLite, invitations, dispatch exec |
| Worker | Heartbeat + `/internal/exec`, page `/app/node` uniquement |

Le leader s’enregistre tout seul (`id = default`).

## Premier démarrage — mode « en attente »

Sur une machine neuve (aucun compte admin) :

1. DevForge affiche **En attente** : hostname + adresses LAN.
2. L’instance répond à `GET /api/v1/cluster/pending` (`pending: true`) pour être trouvée sur le réseau.
3. Depuis le **leader** : Cluster → **Trouver des nœuds** → **Ajouter** (un clic).
4. Sinon : **Créer une instance** (devenir leader) ou **Rejoindre avec un jeton** (secours).

L’écran « En attente » poll le bootstrap : dès qu’un leader adopte la machine, redirection vers `/app/node`.

Pour démarrer DevForge sur une machine **via clé USB** (live ou image flashable) : [[USB]].

## Ajouter un nœud depuis le leader

Page **Cluster** (`/app/cluster`, admin d’instance) :

1. **Trouver des nœuds** — scan HTTP du LAN (sous-réseaux locaux, ports DevForge). Liste les instances encore en attente → **Ajouter**.
2. **Image USB** — télécharge `DevForge-Node-*.img.xz` depuis la page Cluster (lien GitHub Releases), flashe, boote → machine en attente.
3. **Inviter un nœud** — génère un **jeton** `dfjoin_…` (TTL 24 h). Sur l’autre machine : jeton + **URL du leader joignable depuis ce nœud**. Nom optionnel.
4. **Via SSH** (avancé) — host, user, port. DevForge pousse le bootstrap. Clé SSH de Settings → Serveur.

Les nœuds en cours d’enrôlement apparaissent en statut **joining**. Un second join avec le même nom / URL / SSH **réutilise** le placeholder (pas de doublon).

Tu ne peux pas supprimer le leader. Le drain ne s’applique qu’aux workers (plus de nouveaux jobs via `ClusterAwareExecutor`).

Les tuiles affichent CPU, version DevForge, nombre d’apps, last_seen. Fiche nœud :

- **Infos** — rename, **URL du nœud / leader** (modifiable après ajout), métriques (CPU / RAM / disque / Docker), **mise à jour DevForge** (workers depuis le leader ; leader via Paramètres → Mise à jour), drain worker, CTA sauvegarde leader (`/app/settings?tab=backup`)
- **Apps** — liste des projets (`server_id`) + réassignation (le prochain deploy va sur la cible ; les conteneurs déjà lancés restent)
- **Diagnostic** — `uptime` / `free` / `df` / `docker ps` via exec

Si le **leader** tombe : après ~1 min sans heartbeat, le worker au plus petit `id` (non drainé, URL connue) **est élu** et promeut sa réplique Postgres (déjà alimentée en continu). Les écritures confirmées pendant qu’une réplique streame attendent que ce WAL soit rejoué. Sans réplique encore prête, l’élu recharge le dernier `pg_dump`. Les apps Docker déjà lancées **continuent**. Quand le leader d’origine revient, il reprend une copie physique de l’intérim puis redevient le control plane.

**Bascule DNS de l’intérim** (toutes les 60 s tant qu’il est intérim) :

- **Control plane** (hostname de l’URL d’instance, ex. `web.jeser.app`) : si `https://…/api/v1/health` ne répond plus, l’intérim pose une route Traefik locale `Host(…) → DevForge local` puis repointe le CNAME vers **son** tunnel. Si l’URL publique répond depuis un autre nœud (partition LAN), il ne touche à rien.
- **Apps** placées sur le leader d’origine : repointées seulement si leur tunnel est mort (Cloudflare 530 / aucune connexion). Une app encore servie (même en 502/404) reste où elle est.
- **Retour** : la cible d’origine est mémorisée avant la bascule (`cluster-dns-failover.json`) et restaurée quand l’intérim est rétrogradé. Le leader d’origine mémorise aussi sa cible (`control-plane-dns-origin.json`) et la remet si, sain et sans intérim actif, il trouve le control plane pointé vers un worker.

Un tunnel Cloudflare **uniquement sur le leader** est un point unique : les domaines publics meurent avec lui. Settings → Domaine → **Entrée publique** : un token (et le domaine si besoin).

- **Cloudflare** — un tunnel `devforge-{nœud}` par machine, CNAME proxied vers `{tunnel_id}.cfargotunnel.com`. Pas de 80/443 à ouvrir. Le connecteur `devforge-cloudflared` de chaque nœud ne rejoint que **son** tunnel. Un worker ou un leader intérimaire n’exécute pas en local les commandes du nœud `default` (sinon les deux connecteurs se partagent le tunnel du NAS et Cloudflare envoie ~50 % des requêtes au mauvais Traefik, qui répond `404 page not found`).
- **Secours si le tunnel est quand même partagé** — chaque nœud écrit `/traefik/dynamic/devforge-peer-forward.yaml` (priorité 1, un `Host` par nom qu’il n’héberge pas) vers `http://{IP d’annonce du nœud propriétaire}:80`, ou vers le leader si cette adresse manque. L’en-tête `X-DevForge-Forwarded` empêche une seconde transmission ; un nœud ne se renvoie pas à lui-même. Le fichier est recalculé toutes les minutes (changement d’élection compris).
- **`zz-fallback-nas.yml`** (secours manuel `PathPrefix(/)` vers le NAS) est supprimé par cette synchro. Après mise à jour, on peut aussi l’effacer à la main : `docker exec devforge-traefik rm -f /traefik/dynamic/zz-fallback-nas.yml`.
- **Porkbun** — record A vers l’IP publique du nœud. Ports 80/443 + HTTP-01.

Au démarrage, et toutes les minutes, DevForge pose `unless-stopped` sur les conteneurs qu’il gère (apps `df-*`, dev, previews de PR, sidecars, Postgres de projet, runners, `devforge-sso-*`, `devforge-keeper`) et relance ceux qui sont arrêtés. Un projet `stopped` ou `paused` n’est pas relancé, ni une app `draft` ou en cours de déploiement. La base Postgres du projet et une preview de PR déjà prête, elles, reviennent : l’action stop ne concerne que le conteneur d’app.

Traefik écoute sur **chaque nœud**. Cluster → Infos montre la cible auto (surcharge possible).

Si un **worker** tombe : seules les apps de ce nœud s’arrêtent. Réassigne + redéploie vers un nœud en ligne. Les autres workers et le leader restent.

## Bases de données

Quatre couches distinctes :

| Quoi | Où | Si le nœud change / tombe |
|------|----|---------------------------|
| Postgres DevForge (control plane) | Conteneur `devforge-pg` sur le nœud qui écrit, publié sur le port `5433` | Chaque worker tient `devforge-pg-ha`, réplique physique. Leader down → promotion de cette réplique. Le port 5433 doit être joignable entre les nœuds (mot de passe, pas d’accès public). Un fichier SQLite encore présent est importé une fois. |
| **PostgreSQL** du projet | Conteneur `df-pg-…` sur le nœud de la forge, volume Docker, port hôte pour la réplication | Une réplique `-ha` vit sur un autre nœud en ligne. Réassignation : copie puis retrait de la source. Nœud déjà hors ligne : la réplique est promue (ou copiée vers la cible). `DATABASE_URL` ne change pas (le nom du conteneur suit). |
| **Turso** liée au projet | Cloud (libSQL) | Les env `DATABASE_URL` / `TURSO_*` suivent le projet. La forge peut bouger de nœud, les données restent. |
| SQLite **dans le conteneur** de l’app | Disque du nœud qui run le container | Perdue au redéploy (nouveau conteneur). L’onglet Database peut la copier dans une instance PostgreSQL (`data/app.db` ou `DATABASE_URL=sqlite:…`). |

L’onglet projet **Database** crée une instance PostgreSQL (`postgres:16-alpine`, réseau Docker `devforge`) et peut y copier le SQLite du workdir. Turso reste disponible via MCP.

## Rejoindre depuis une machine neuve

**Recommandé** : laisser l’écran **En attente**, puis **Trouver des nœuds** sur le leader.

**Secours** : premier écran → **Rejoindre avec un jeton**. Colle le **jeton** `dfjoin_…`, puis l’**URL du leader** que cette machine peut joindre (DNS, IP LAN…). L’URL n’est pas dans le jeton.

Côté API locale : `POST /api/v1/cluster/local` `{ token, leader_url, name? }`. Un ancien collage `dfjoin_…@https://…` est encore accepté.

Adoption poussée (leader → machine en attente) : `POST /api/v1/cluster/adopt-remote` sur le leader, qui appelle `POST /api/v1/cluster/adopt` sur la cible.

Après succès : rôle persisté dans SQLite (`cluster_local`), heartbeat démarré, UI worker.

Les adresses restent modifiables ensuite :

- **Leader** — fiche nœud → Infos : URL du leader ou de chaque worker
- **Worker** — page `/app/node` : URL du leader (heartbeat) et URL de ce nœud (propagée au leader)

## Dispatch

`ClusterAwareExecutor` :

- `server_id` vide / `default` / `*` → executor local (ou SSH Settings)
- autre id → `POST {advertise_url}/internal/exec` sur le worker, authentifié par le secret de nœud
- accès hôte des bots → `POST {advertise_url}/internal/host`, puis l'agent `devforge-host` de cette machine ([[Accès hôte des bots|Acces-hote]])

## Tokens

- Token d’invitation : secret à usage de join, stocké **hashé** (SHA-256)
- Secret de nœud : heartbeat + exec interne
- Revocation : Cluster → invitations, ou expiration

Rate-limit join / adopt : 20 tentatives / IP / minute.

## Hors v1

- Mesh WireGuard entre nœuds
- Découverte mDNS (le scan HTTP LAN suffit)

Le crate `crates/cluster` + tables SQLite `cluster_*` portent le v1.

## API

| Méthode | Route | Auth |
|---------|--------|------|
| GET/POST | `/api/v1/cluster/nodes` | admin |
| PATCH | `/api/v1/cluster/nodes/{id}` | admin — `{ name?, drained?, advertise_url?, ingress_host? }` |
| DELETE | `/api/v1/cluster/nodes/{id}?reassign_to=` | admin |
| GET | `/api/v1/cluster/nodes/{id}/projects` | admin |
| POST | `/api/v1/cluster/nodes/{id}/reassign` | admin — `{ target_node_id, project_uuid? \| all }` |
| GET | `/api/v1/cluster/nodes/{id}/logs` | admin |
| GET/POST | `/api/v1/cluster/nodes/{id}/update` | admin — lance / suit la self-update du worker |
| POST | `/api/v1/cluster/update-workers` | admin — `{ target_version? }` tous les workers en ligne |
| GET/POST | `/api/v1/cluster/invites` | admin |
| DELETE | `/api/v1/cluster/invites/{id}` | admin |
| POST | `/api/v1/cluster/join` | token d’invitation |
| POST | `/api/v1/cluster/heartbeat` | secret nœud (+ métriques) |
| GET | `/api/v1/cluster/pending` | public — `{ pending, hostname, lan_urls, … }` si instance neuve |
| POST | `/api/v1/cluster/adopt` | public si 0 users — adoption poussée `{ leader_url, token, advertise_url? }` |
| POST | `/api/v1/cluster/discover` | admin — scan LAN, liste des peers `pending` |
| POST | `/api/v1/cluster/adopt-remote` | admin — `{ target_url, name? }` adopte un peer |
| GET | `/api/v1/cluster/node-image` | admin — URL de téléchargement `DevForge-Node-*.img.xz` (GitHub Releases) |
| GET/POST/PATCH | `/api/v1/cluster/local` | ouvert si 0 users, sinon admin — PATCH `{ leader_url?, advertise_url? }` (aussi sur un worker) |
| GET/POST | `/api/v1/settings/dns` | admin — `{ provider: cloudflare\|porkbun\|'', zone?, token? }` (CF) ou `{ api_key, secret }` (Porkbun) puis provision auto |
| GET | `/api/v1/settings/dns/status` | admin — état réel (tunnels, Traefik, cloudflared, domaines) |
| POST | `/api/v1/settings/dns/test` | admin — ping Cloudflare ou Porkbun |
