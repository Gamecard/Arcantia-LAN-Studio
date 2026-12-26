#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SERVER_DIR="$ROOT_DIR/server"
MYSQLD_BIN="$SERVER_DIR/mysql/bin/mysqld"

cd "$SERVER_DIR"

# Falls ein alter mysqld-Prozess ohne arcantia-server uebrig geblieben ist, sauber beenden
if ! pgrep -u "$(id -un)" -x arcantia-server >/dev/null 2>&1; then
  if pgrep -u "$(id -un)" -f "$MYSQLD_BIN" >/dev/null 2>&1; then
    echo "Bereinige uebrig gebliebenen MySQL-Prozess vom letzten Lauf..."
    pkill -TERM -u "$(id -un)" -f "$MYSQLD_BIN" || true
    for _ in $(seq 1 20); do
      pgrep -u "$(id -un)" -f "$MYSQLD_BIN" >/dev/null 2>&1 || break
      sleep 0.25
    done
    if pgrep -u "$(id -un)" -f "$MYSQLD_BIN" >/dev/null 2>&1; then
      pkill -KILL -u "$(id -un)" -f "$MYSQLD_BIN" || true
      sleep 0.5
    fi
  fi
fi

LAN_IP="$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="src"){print $(i+1); exit}}')"
if [ -z "$LAN_IP" ]; then
  LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
fi
LAN_IP="${LAN_IP:-127.0.0.1}"

echo "=== Arcantia LAN-Server ==="
echo "LAN-Adresse: ${LAN_IP}:7777 (TCP + UDP)"
echo "Ordner:      $SERVER_DIR"
echo "Beenden:     Strg+C (speichert sauber & stoppt MySQL)"
echo "==========================="
echo ""

exec ./iniciar-servidor.sh "$@"
