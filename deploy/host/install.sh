#!/bin/sh
# Installe l'agent hôte DevForge sur la machine réelle.
# L'agent n'écoute que sur un socket Unix et exige un jeton local.
#
# NAS / Docker (root) :
#   sudo sh deploy/host/install.sh --nas --allow /DATA --bin ./devforge-host
# PC Demeter / Flatpak (utilisateur) :
#   sh deploy/host/install.sh --user --allow "$HOME" --bin ./devforge-host
set -eu

MODE=""
BIN=""
ALLOWS=""

usage() {
  echo "Usage : $0 --nas|--user --bin CHEMIN --allow DOSSIER [--allow DOSSIER...]" >&2
  exit 1
}

while [ $# -gt 0 ]; do
  case "$1" in
    --nas) MODE=nas; shift ;;
    --user) MODE=user; shift ;;
    --bin) BIN=$2; shift 2 ;;
    --allow) ALLOWS="$ALLOWS
$2"; shift 2 ;;
    *) usage ;;
  esac
done

[ -n "$MODE" ] || usage
[ -n "$BIN" ] && [ -x "$BIN" ] || { echo "Indique --bin vers le binaire devforge-host." >&2; exit 1; }
[ -n "$(echo "$ALLOWS" | tr -d '[:space:]')" ] || { echo "Indique au moins un --allow DOSSIER." >&2; exit 1; }

HERE=$(CDPATH= cd -- "$(dirname "$0")" && pwd)

if [ "$MODE" = nas ]; then
  PREFIX=/usr/local/bin
  STATE=/DATA/AppData/devforge/host
  CONFIG=/etc/devforge-host/config.json
  UNIT_DIR=/etc/systemd/system
  UNIT_SRC="$HERE/devforge-host.service"
  SYSTEMCTL="systemctl"
else
  PREFIX="${HOME}/.local/bin"
  STATE="${HOME}/.local/share/devforge-host"
  CONFIG="${HOME}/.config/devforge-host/config.json"
  UNIT_DIR="${HOME}/.config/systemd/user"
  UNIT_SRC="$HERE/devforge-host.user.service"
  SYSTEMCTL="systemctl --user"
fi

mkdir -p "$PREFIX" "$STATE" "$(dirname "$CONFIG")" "$UNIT_DIR"
install -m 755 "$BIN" "$PREFIX/devforge-host"

set -- 
OLDIFS=$IFS
IFS='
'
for dir in $ALLOWS; do
  [ -n "$dir" ] || continue
  set -- "$@" --allow "$dir"
done
IFS=$OLDIFS

# Le jeton est créé s'il n'existe pas. Il n'est pas affiché.
"$PREFIX/devforge-host" init \
  --config "$CONFIG" \
  --socket "$STATE/host.sock" \
  --token-file "$STATE/token" \
  "$@"

chmod 700 "$STATE"
chmod 600 "$STATE/token"
# Le conteneur, souvent root, doit pouvoir lire le jeton et le socket
# dans le volume de données déjà monté.
if [ "$MODE" = nas ]; then
  chmod 755 "$STATE"
fi

install -m 644 "$UNIT_SRC" "$UNIT_DIR/devforge-host.service"
$SYSTEMCTL daemon-reload
$SYSTEMCTL enable --now devforge-host.service

echo "Agent hôte installé."
echo "Socket : $STATE/host.sock"
echo "Dossiers autorisés enregistrés dans $CONFIG"
echo "Redémarre DevForge pour qu'il voie le socket."
