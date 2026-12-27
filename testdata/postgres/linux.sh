#!/bin/bash
# Runs the backup tests of PostgreSQL on Linux, with the tools of each version next to its server,
# TLS from an authority of its own, and settings of the user that must change nothing.
# Everything is in containers, removed at the end: `testdata/postgres/linux.sh 17 18`.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'docker rm -f rowdeo-backup-test >/dev/null 2>&1; docker volume rm rowdeo-backup-build >/dev/null 2>&1; rm -r "$work"' EXIT

docker run --rm -v "$root:/rowdeo:ro" -v rowdeo-backup-build:/build -e CARGO_TARGET_DIR=/build \
  -w /rowdeo rust:1-slim sh -c 'CARGO_PROFILE_DEV_DEBUG=0 cargo test --locked -p rowdeo-postgres \
  --test backup --no-run && cp "$(find /build/debug -type f -name "backup-*" -perm -100 | head -1)" /build/tests'

cd "$work"
for ca in ca other; do
  openssl req -x509 -newkey rsa:2048 -nodes -keyout $ca.key -out $ca.pem -days 2 -subj "/CN=$ca"
done 2>/dev/null
# <name of the file> <authority> <name of the server>
certificate() {
  openssl req -newkey rsa:2048 -nodes -keyout "$1.key" -out "$1.csr" -subj "/CN=$3"
  openssl x509 -req -in "$1.csr" -CA "$2.pem" -CAkey "$2.key" -CAcreateserial -days 2 \
    -extfile <(echo "subjectAltName=DNS:$3") -out "$1.pem"
} 2>/dev/null
certificate good ca db.test
certificate stranger other db.test
certificate misnamed ca elsewhere.test
cat >inside.sh <<'INSIDE'
set -e
data=$(psql -U rowdeo -Atc 'SHOW data_directory')
cp /work/{good,stranger,misnamed}.{pem,key} "$data"
chown postgres "$data"/*.{pem,key} && chmod 600 "$data"/*.key
psql -qU rowdeo -c "ALTER SYSTEM SET ssl_cert_file = 'good.pem'" \
  -c "ALTER SYSTEM SET ssl_key_file = 'good.key'" -c 'ALTER SYSTEM SET ssl = on' \
  -c 'SELECT pg_reload_conf()' >/dev/null
cp /work/ca.pem /tmp/trusted.pem
# What the user may have, and would send the tools elsewhere.
echo '*:*:*:*:wrong' >~/.pgpass && chmod 600 ~/.pgpass
echo '\! touch /tmp/psqlrc' >~/.psqlrc
mkdir -p ~/.postgresql && cp /work/other.pem ~/.postgresql/root.crt
printf '[wrong]\nhost=192.0.2.1\n' >~/.pg_service.conf
export PGHOST=192.0.2.1 PGHOSTADDR=192.0.2.1 PGPORT=1 PGUSER=nobody PGPASSWORD=wrong PGSERVICE=wrong \
  PGSSLMODE=disable PGOPTIONS='-c search_path=wrong' PGDATABASE=wrong
export SSL_CERT_FILE=/tmp/trusted.pem ROWDEO_PG_HOST=db.test ROWDEO_PG_PORT=5432 ROWDEO_PG_TLS=1 \
  ROWDEO_PG_TOOLS=/usr/lib/postgresql/$1/bin
# Out of the terminal, as the sidecar does when it starts: the tools would ask there.
setsid -w /build/tests --test-threads=2
setsid -w /build/tests --ignored
[ ! -e /tmp/psqlrc ]
INSIDE
for version in "${@:-17}"; do
  echo "=== PostgreSQL $version"
  docker run --rm -d --name rowdeo-backup-test --hostname db.test --memory 700m -v "$work:/work:ro" \
    -v rowdeo-backup-build:/build:ro -e POSTGRES_USER=rowdeo -e POSTGRES_PASSWORD=rowdeo_dev \
    "postgres:$version" >/dev/null
  until docker exec rowdeo-backup-test pg_isready -qh db.test; do sleep 1; done
  # With a terminal, as when VS Code is started from one.
  docker exec -t rowdeo-backup-test bash /work/inside.sh "$version"
  docker rm -f rowdeo-backup-test >/dev/null
done
