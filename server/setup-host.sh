#!/usr/bin/env bash
# Idempotent host provisioning for an Ubuntu 24.04 OCI instance.
# Run by `infra bootstrap` as root; safe to re-run any time to apply updates.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ -f "$HERE/bootstrap.env" ]; then
  # shellcheck disable=SC1091
  . "$HERE/bootstrap.env"
  rm -f "$HERE/bootstrap.env"
fi

: "${DEPLOY_PUBKEY:?DEPLOY_PUBKEY is required}"
: "${ACME_EMAIL:?ACME_EMAIL is required}"
ADMIN_USER="${ADMIN_USER:-ubuntu}"
PLATFORM_DIR=/opt/platform
export DEBIAN_FRONTEND=noninteractive

log() { printf '\n\033[1;34m==> %s\033[0m\n' "$*"; }

. /etc/os-release
if [ "$ID" != ubuntu ]; then
  echo "This script supports Ubuntu only (found $PRETTY_NAME). Recreate the instance with a Canonical Ubuntu 24.04 image." >&2
  exit 1
fi

log "Waiting for cloud-init"
cloud-init status --wait >/dev/null 2>&1 || true

log "Packages"
apt-get update -qq
apt-get install -y -qq ca-certificates curl rsync jq fail2ban rclone iptables-persistent unattended-upgrades >/dev/null
systemctl enable --now fail2ban unattended-upgrades >/dev/null

log "Swap (helps Rust/Next builds)"
if ! swapon --show=NAME --noheadings | grep -q '^/swapfile$'; then
  fallocate -l 4G /swapfile
  chmod 600 /swapfile
  mkswap /swapfile >/dev/null
  swapon /swapfile
fi
grep -q '^/swapfile ' /etc/fstab || echo '/swapfile none swap sw 0 0' >> /etc/fstab

log "Docker"
if ! command -v docker >/dev/null; then
  curl -fsSL https://get.docker.com | sh >/dev/null
fi
mkdir -p /etc/docker
cat > /etc/docker/daemon.json.new <<'JSON'
{
  "log-driver": "local",
  "log-opts": { "max-size": "20m", "max-file": "5" },
  "live-restore": true
}
JSON
if ! cmp -s /etc/docker/daemon.json.new /etc/docker/daemon.json; then
  mv /etc/docker/daemon.json.new /etc/docker/daemon.json
  systemctl restart docker
else
  rm /etc/docker/daemon.json.new
fi
systemctl enable --now docker >/dev/null

log "Users"
id deploy >/dev/null 2>&1 || useradd --create-home --shell /bin/bash deploy
usermod -aG docker deploy
usermod -aG docker "$ADMIN_USER"
install -d -m 700 -o deploy -g deploy /home/deploy/.ssh
printf '%s\n' "$DEPLOY_PUBKEY" > /home/deploy/.ssh/authorized_keys
chown deploy:deploy /home/deploy/.ssh/authorized_keys
chmod 600 /home/deploy/.ssh/authorized_keys

log "SSH hardening"
cat > /etc/ssh/sshd_config.d/60-infra.conf <<'CONF'
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
# docker-over-ssh opens many sessions in parallel
MaxSessions 64
MaxStartups 64:30:128
CONF
sshd -t && systemctl reload ssh

log "Firewall"
# Oracle's Ubuntu images ship iptables rules that REJECT everything except SSH.
RULES=/etc/iptables/rules.v4
if [ -f "$RULES" ] && ! grep -q 'infra-web' "$RULES"; then
  sed -i '/^-A INPUT -j REJECT/i -A INPUT -p tcp -m state --state NEW -m tcp --dport 80 -m comment --comment infra-web -j ACCEPT\n-A INPUT -p tcp -m state --state NEW -m tcp --dport 443 -m comment --comment infra-web -j ACCEPT\n-A INPUT -p udp -m udp --dport 443 -m comment --comment infra-web -j ACCEPT' "$RULES"
  # Docker manages FORWARD itself (policy DROP); Oracle's blanket REJECT breaks published ports.
  sed -i '/^-A FORWARD -j REJECT/d' "$RULES"
fi
for spec in "-p tcp --dport 80" "-p tcp --dport 443" "-p udp --dport 443"; do
  # shellcheck disable=SC2086
  iptables -C INPUT $spec -m comment --comment infra-web -j ACCEPT 2>/dev/null \
    || iptables -I INPUT 1 $spec -m comment --comment infra-web -j ACCEPT
done
while iptables -D FORWARD -j REJECT --reject-with icmp-host-prohibited 2>/dev/null; do :; done

log "Docker networks"
docker network inspect web >/dev/null 2>&1 || docker network create web >/dev/null
docker network inspect db >/dev/null 2>&1 || docker network create db >/dev/null

log "Platform stack"
install -d -m 755 "$PLATFORM_DIR"
rsync -a --delete --exclude .env "$HERE/platform/" "$PLATFORM_DIR/"
chmod +x "$PLATFORM_DIR/maintenance.sh"

ENV_FILE="$PLATFORM_DIR/.env"
touch "$ENV_FILE"
chmod 600 "$ENV_FILE"
set_env() { # key value — replace or append, skip empty values
  [ -n "$2" ] || return 0
  grep -v "^$1=" "$ENV_FILE" > "$ENV_FILE.tmp" || true
  printf '%s=%s\n' "$1" "$2" >> "$ENV_FILE.tmp"
  mv "$ENV_FILE.tmp" "$ENV_FILE"
  chmod 600 "$ENV_FILE"
}
grep -q '^POSTGRES_PASSWORD=' "$ENV_FILE" || set_env POSTGRES_PASSWORD "$(openssl rand -hex 24)"
set_env ACME_EMAIL "$ACME_EMAIL"
# Size Postgres to the machine (24 GB A1 → ~2.4 GB buffers; 1 GB micro → ~100 MB).
mem_mb=$(( $(awk '/^MemTotal:/ {print $2}' /proc/meminfo) / 1024 ))
set_env PG_SHARED_BUFFERS "$(( mem_mb / 10 ))MB"
set_env PG_EFFECTIVE_CACHE "$(( mem_mb / 4 ))MB"
set_env BACKUP_S3_BUCKET "${BACKUP_S3_BUCKET:-}"
set_env BACKUP_S3_ENDPOINT "${BACKUP_S3_ENDPOINT:-}"
set_env BACKUP_S3_REGION "${BACKUP_S3_REGION:-}"
set_env BACKUP_S3_ACCESS_KEY "${BACKUP_S3_ACCESS_KEY:-}"
set_env BACKUP_S3_SECRET_KEY "${BACKUP_S3_SECRET_KEY:-}"

(cd "$PLATFORM_DIR" && docker compose pull -q && docker compose up -d --remove-orphans --wait)

log "Nightly backups + cleanup"
install -m 644 "$PLATFORM_DIR/infra-maintenance.service" /etc/systemd/system/
install -m 644 "$PLATFORM_DIR/infra-maintenance.timer" /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now infra-maintenance.timer >/dev/null

log "Done"
docker ps --format 'table {{.Names}}\t{{.Status}}'
