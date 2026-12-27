#!/bin/bash
# Runs the backup tests of MySQL and MariaDB on Linux, with the tools of each version next to its
# server, TLS from an authority of its own, and settings of the user that must change nothing.
# Everything is in containers, removed at the end: `testdata/mysql/linux.sh mysql:8.4 mariadb:11.4`.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'docker rm -f rowdeo-backup-test >/dev/null 2>&1; docker volume rm rowdeo-backup-build >/dev/null 2>&1; rm -r "$work"' EXIT

# An old system: the image of MySQL has an older libc than the usual one of Rust.
docker run --rm -v "$root:/rowdeo:ro" -v rowdeo-backup-build:/build -e CARGO_TARGET_DIR=/build \
  -w /rowdeo rust:1-slim-bullseye sh -c 'CARGO_PROFILE_DEV_DEBUG=0 cargo test --locked -p rowdeo-mysql \
  --test backup --no-run && cp "$(find /build/debug -type f -name "backup-*" -perm -100 | head -1)" /build/tests'

cd "$work"
for ca in ca other; do
  openssl req -x509 -newkey rsa:2048 -nodes -keyout $ca.key -out $ca.pem -days 2 -subj "/CN=$ca"
done 2>/dev/null
# As the server makes for itself: MariaDB may accept it from a server that knows the password.
openssl req -x509 -newkey rsa:2048 -nodes -keyout alone.key -out alone.pem -days 2 \
  -subj "/CN=db.test" -addext "subjectAltName=DNS:db.test" 2>/dev/null
# <name of the file> <authority> <name of the server>
certificate() {
  openssl req -newkey rsa:2048 -nodes -keyout "$1.key" -out "$1.csr" -subj "/CN=$3"
  openssl x509 -req -in "$1.csr" -CA "$2.pem" -CAkey "$2.key" -CAcreateserial -days 2 \
    -extfile <(echo "subjectAltName=DNS:$3") -out "$1.pem"
} 2>/dev/null
certificate good ca db.test
certificate stranger other db.test
certificate misnamed ca elsewhere.test
chmod 644 ./*.key
# For the server alone, which would refuse to start with what it does not trust.
cat ca.pem other.pem alone.pem >server-trusts.pem
# A login path, as mysql_config_editor writes it: a key of zeros, then each line with its length.
{
  head -c 24 /dev/zero
  for line in '[client]' 'host = login.invalid' 'user = nobody'; do
    printf '%s\n' "$line" | openssl enc -aes-128-ecb -K 00000000000000000000000000000000 >line
    printf "\\x$(printf %02x "$(wc -c <line)")\0\0\0"
    cat line
  done
} >login
cat >inside.sh <<'INSIDE'
set -e
product=$1
dump=mysqldump
[ "$product" = mariadb ] && dump=mariadb-dump
export HOME=/root
cp /work/ca.pem /tmp/trusted.pem
# What the user may have, and would send the tools elsewhere.
printf '[client]\nhost=nowhere.invalid\nport=1\nuser=nobody\npassword=wrong\n[%s]\nno-data\nnonsense\n' $dump |
  tee ~/.my.cnf >>/etc/my.cnf
$dump --print-defaults | grep -q nowhere.invalid
if [ "$product" = mysql ]; then
  cp /work/login ~/.mylogin.cnf && chmod 600 ~/.mylogin.cnf
  mysqldump --print-defaults | grep -q login.invalid
fi
export MYSQL_HOST=nowhere.invalid MYSQL_TCP_PORT=1 MYSQL_PWD=wrong MYSQL_HOME=/root MARIADB_HOME=/root
export SSL_CERT_FILE=/tmp/trusted.pem ROWDEO_MY_HOST=db.test ROWDEO_MY_PRODUCT=$product ROWDEO_MY_TOOLS=/usr/bin
/build/tests --test-threads=2
/build/tests --ignored
INSIDE
for image in "${@:-mysql:8.4.13}"; do
  echo "=== $image"
  product=${image%%:*}
  docker run --rm -d --name rowdeo-backup-test --hostname db.test --memory 1g -v "$work:/work:ro" \
    -v rowdeo-backup-build:/build:ro --tmpfs /tls:mode=755 -e MYSQL_ROOT_PASSWORD=rowdeo_dev \
    -e MYSQL_USER=rowdeo -e MYSQL_PASSWORD=rowdeo_dev --entrypoint sh "$image" \
    -c 'cp /work/good.pem /tls/server.pem; cp /work/good.key /tls/server.key
      exec docker-entrypoint.sh "$0" --ssl-cert=/tls/server.pem --ssl-key=/tls/server.key --ssl-ca=/work/server-trusts.pem --max-allowed-packet=64M' \
    "$([ "$product" = mariadb ] && echo mariadbd || echo mysqld)" >/dev/null
  # The server used during initialization does not listen there.
  until docker exec rowdeo-backup-test "$([ "$product" = mariadb ] && echo mariadb || echo mysql)" \
    --no-defaults --protocol=TCP -hdb.test -uroot -prowdeo_dev --ssl-ca=/work/ca.pem \
    -e "GRANT ALL ON *.* TO rowdeo@'%'" >/dev/null 2>&1; do sleep 1; done
  # With a terminal, as when VS Code is started from one.
  docker exec -t rowdeo-backup-test bash /work/inside.sh "$product"
  docker rm -f rowdeo-backup-test >/dev/null
done
