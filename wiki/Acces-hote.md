# Accès hôte des bots

Les bots de l'assistant peuvent exécuter une commande et lire, écrire, créer, lister, déplacer ou supprimer des fichiers **sur la machine réelle**. Sans l'agent hôte, une commande resterait dans le conteneur Docker ou dans le bac à sable Flatpak.

Les agents de projet (atelier, coordinateur, réparation) n'ont pas ces outils. Un bot dédié à une application non plus.

Le contrôle de l'écran et du bureau est hors de ce mécanisme.

## Pourquoi un agent sur la machine

DevForge, dans Docker, ne voit que ses volumes (`/data`, socket Docker). En Flatpak, il ne voit que le dossier personnel autorisé, et `flatpak-spawn` ne relaie que `docker`, `git`, `npm`, `node` et `ssh`.

L'agent `devforge-host` tourne **hors** du conteneur et **hors** du Flatpak. Il :

- n'écoute que sur un canal local : socket Unix sous Linux, named pipe `\\.\pipe\devforge-host` sous Windows, jamais sur un port TCP ;
- refuse toute requête sans le jeton local ;
- refuse tout chemin hors des dossiers autorisés, y compris via `..`, un lien symbolique ou une jonction Windows.

Le jeton reste sur la machine. Il n'est pas dans le dépôt. Pour un autre nœud du cluster, le leader appelle `POST /internal/host` avec le secret de nœud, comme pour `/internal/exec`. Ce nœud parle ensuite à **son** agent hôte. Le jeton de l'agent ne traverse pas le réseau.

Chaque action (commande ou fichier, lecture comprise) demande un accord par défaut. La carte montre la machine, le dossier, et la commande ou l'opération.

## NAS ZimaOS (DevForge dans Docker)

Prérequis : un shell root sur le NAS, et le binaire `devforge-host`. L'image Docker le contient :

```bash
docker cp devforge:/usr/local/bin/devforge-host ./devforge-host
```

Depuis une copie du dépôt :

```bash
sudo sh deploy/host/install.sh --nas --allow /DATA --bin ./devforge-host
```

L'installeur :

1. place le binaire dans `/usr/local/bin/devforge-host` ;
2. crée le socket et le jeton dans `/DATA/AppData/devforge/host/`, déjà monté dans le conteneur sous `/data/host/` ;
3. autorise `/DATA` (modifiable ensuite) ;
4. active le service systemd `devforge-host`.

Redémarre le conteneur DevForge. Dans le chat, une commande demandera ton accord et s'exécutera sur le NAS, pas dans le conteneur.

Pour changer les dossiers autorisés, édite `/etc/devforge-host/config.json` (`allowed_roots`) puis :

```bash
sudo systemctl restart devforge-host
```

N'autorise pas `/` sauf si tu veux vraiment tout le disque.

## PC Demeter (DevForge en Flatpak)

Le Flatpak voit le dossier personnel (`--filesystem=home`). L'agent doit tourner dans ta session, pas dans le Flatpak.

Récupère le binaire depuis l'installation Flatpak :

```bash
install -Dm755 \
  "$(flatpak info --show-location io.github.bobdivx.DevForge)/files/bin/devforge-host" \
  ./devforge-host
```

Puis, depuis le dépôt :

```bash
sh deploy/host/install.sh --user --allow "$HOME" --bin ./devforge-host
```

L'installeur place :

- le binaire dans `~/.local/bin/devforge-host` ;
- le socket et le jeton dans `~/.local/share/devforge-host/` ;
- la config dans `~/.config/devforge-host/config.json` ;
- le service utilisateur `devforge-host`.

```bash
systemctl --user status devforge-host
```

Relance DevForge. Les commandes et les fichiers restent bornés à `$HOME`, sauf si tu ajoutes d'autres dossiers dans `allowed_roots`.

Si le service utilisateur ne démarre pas à l'ouverture de session :

```bash
loginctl enable-linger "$USER"
```

## PC Windows (assistant d’installation)

L’installeur Windows copie `devforge-host.exe` à côté de `devforge-server.exe`. Au premier lancement il :

1. crée le jeton et la config dans `{app}\data\host\` ;
2. autorise le dossier personnel (`%USERPROFILE%`), comme `--user --allow "$HOME"` sous Linux ;
3. démarre l’agent sur le named pipe `\\.\pipe\devforge-host`.

Le pipe refuse les clients distants (`PIPE_REJECT_REMOTE_CLIENTS`) et sa DACL n’autorise que le compte qui a lancé l’agent. Avant d’envoyer le jeton, le client vérifie que le processus serveur du pipe appartient au même compte. Le jeton et la config ont la même restriction. C’est l’équivalent Windows du socket Unix en `0660` plus le jeton local.

Un chemin UNC (`\\serveur\partage\...`) ou un autre lecteur (`D:\...`) n’est accepté que s’il reste dans une racine autorisée, après résolution. Un lecteur distinct du dossier autorisé est hors jail.

Les chemins refusés sous Windows, en plus des règles communes :

- préfixes de périphérique ou verbatim (`\\.\`, `\\?\`, `\??\`) ;
- flux de données alternatifs (`fichier.txt:flux`) ;
- noms réservés (`NUL`, `COM1`, …) ;
- segments qui finissent par un point ou un espace ;
- jonctions et liens qui sortent du dossier autorisé, après résolution.

Installation manuelle, depuis le dossier d’installation :

```powershell
.\devforge-host.exe init --config "$env:LOCALAPPDATA\Programs\DevForge\data\host\config.json" --socket "\\.\pipe\devforge-host" --token-file "$env:LOCALAPPDATA\Programs\DevForge\data\host\token" --allow "$env:USERPROFILE"
.\devforge-host.exe serve --config "$env:LOCALAPPDATA\Programs\DevForge\data\host\config.json"
```

Pour changer les dossiers autorisés, édite `allowed_roots` dans `config.json` puis relance `devforge-host.exe`.

## Cluster

`list_nodes` liste les machines. Une action sur un worker exige que **ce** worker ait son propre agent hôte, installé comme ci-dessus selon Docker ou Flatpak. Le worker doit être joignable par son URL d'annonce.

## Ce que l'agent refuse

- jeton absent ou faux ;
- chemin relatif, `..`, ou hors des dossiers autorisés ;
- sous Windows : périphérique, chemin verbatim, ADS, nom réservé, jonction ou lien qui sort de la racine ;
- suppression d'un dossier autorisé lui-même ;
- fichier lu ou écrit au-delà de 256 Kio.

Les opérations de fichiers restent dans les dossiers autorisés. Une commande shell démarre dans un dossier autorisé, mais le shell de la machine peut encore nommer un autre chemin : l'accord affiché est donc la vraie limite pour une commande.

Les déploiements continuent d'utiliser l'exécuteur local du conteneur ou du Flatpak. L'accès hôte ne sert qu'aux bots de l'assistant, après accord.
