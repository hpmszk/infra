#!/usr/bin/env bash
# Nightly: dump every Postgres database + labelled volumes, ship to OCI Object Storage, prune Docker.
# Triggered by infra-maintenance.timer; run manually with `infra backup`.
set -euo pipefail
cd /opt/platform
set -a; . ./.env; set +a

BACKUP_DIR=/var/backups/infra
KEEP_LOCAL_DAYS="${KEEP_LOCAL_DAYS:-7}"
KEEP_REMOTE_DAYS="${KEEP_REMOTE_DAYS:-30}"
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
out="$BACKUP_DIR/$stamp"
install -d -m 700 "$out"

echo "postgres -> $out"
docker compose exec -T postgres pg_dumpall -U postgres --globals-only | gzip > "$out/_globals.sql.gz"
for db in $(docker compose exec -T postgres psql -U postgres -Atc \
  "select datname from pg_database where not datistemplate and datname <> 'postgres'"); do
  docker compose exec -T postgres pg_dump -U postgres -Fc "$db" > "$out/pg-$db.dump"
done

# Any Docker volume labelled infra.backup=true (e.g. SQLite or uploads) is tarred too.
for vol in $(docker volume ls -q --filter label=infra.backup=true); do
  echo "volume $vol"
  docker run --rm -v "$vol:/v:ro" alpine tar czf - -C /v . > "$out/vol-$vol.tar.gz"
done

find "$BACKUP_DIR" -mindepth 1 -maxdepth 1 -type d -mtime "+$KEEP_LOCAL_DAYS" -exec rm -rf {} +

if [ -n "${BACKUP_S3_BUCKET:-}" ]; then
  export RCLONE_CONFIG_OCI_TYPE=s3 \
    RCLONE_CONFIG_OCI_PROVIDER=Other \
    RCLONE_CONFIG_OCI_ENDPOINT="$BACKUP_S3_ENDPOINT" \
    RCLONE_CONFIG_OCI_REGION="$BACKUP_S3_REGION" \
    RCLONE_CONFIG_OCI_ACCESS_KEY_ID="$BACKUP_S3_ACCESS_KEY" \
    RCLONE_CONFIG_OCI_SECRET_ACCESS_KEY="$BACKUP_S3_SECRET_KEY" \
    RCLONE_CONFIG_OCI_FORCE_PATH_STYLE=true \
    RCLONE_CONFIG_OCI_NO_CHECK_BUCKET=true
  echo "upload -> oci:$BACKUP_S3_BUCKET/$stamp"
  rclone copy "$out" "oci:$BACKUP_S3_BUCKET/$stamp"
  rclone delete --min-age "${KEEP_REMOTE_DAYS}d" "oci:$BACKUP_S3_BUCKET" || true
  rclone rmdirs --leave-root "oci:$BACKUP_S3_BUCKET" || true
fi

echo "docker prune"
docker image prune -f >/dev/null
docker builder prune -f --filter until=168h >/dev/null
echo "ok"
