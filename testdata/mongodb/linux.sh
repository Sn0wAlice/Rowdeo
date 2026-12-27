#!/bin/bash
# Runs the tests of a replica set of three members on Linux: TLS from an authority of its own,
# elections, client certificates and old accounts. macOS only trusts the authorities of its keychain,
# which no test should change. One container, removed at the end: `testdata/mongodb/linux.sh`.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
name=rowdeo-mongodb-cluster-test
trap 'docker rm -f $name >/dev/null 2>&1; docker volume rm rowdeo-mongodb-build >/dev/null 2>&1; rm -r "$work"' EXIT

docker run --rm -v "$root:/rowdeo:ro" -v rowdeo-mongodb-build:/build -e CARGO_TARGET_DIR=/build \
  -w /rowdeo rust:1-slim sh -c 'CARGO_PROFILE_DEV_DEBUG=0 cargo test --locked -p rowdeo-mongodb \
  --test cluster --no-run && cp "$(ls -t $(find /build/debug -type f -name "cluster-*" -perm -100) | head -1)" /build/tests'

cd "$work"
for ca in ca other; do
  openssl req -x509 -newkey rsa:2048 -nodes -keyout $ca.key -out $ca.crt -days 2 -subj "/CN=$ca"
done 2>/dev/null
# <name of the file> <authority> <subject> [name of the server]
certificate() {
  openssl req -newkey rsa:2048 -nodes -keyout "$1.key" -out "$1.csr" -subj "$3"
  openssl x509 -req -in "$1.csr" -CA "$2.crt" -CAkey "$2.key" -CAcreateserial -days 2 \
    ${4:+-extfile <(echo "subjectAltName=DNS:$4")} -out "$1.crt"
  cat "$1.crt" "$1.key" >"$1.pem"
} 2>/dev/null
certificate a ca /CN=a a.cluster.test
certificate b ca /CN=b b.cluster.test
# The certificate of the third member is for another server.
certificate c ca /CN=c elsewhere.test
certificate person ca /O=people/CN=alice
certificate nobody ca /O=people/CN=nobody
certificate stranger other /O=people/CN=alice
openssl pkcs8 -topk8 -v2 aes256 -passout pass:open-hunter2 -in person.key -out sealed.key
cat person.crt sealed.key >sealed.pem
cat person.crt nobody.key >mixed.pem
cat >inside.sh <<'INSIDE'
set -e
mkdir -p /set && cp /work/*.pem /work/ca.crt /set
head -c 48 /dev/urandom | base64 >/set/key && chmod 400 /set/key
# <name> <address>
cat >/set/start <<'START'
mkdir -p /set/$1
exec mongod --replSet rs --keyFile /set/key --dbpath /set/$1 --bind_ip $2 --port 27017 \
  --wiredTigerCacheSizeGB 0.25 --tlsMode preferTLS --tlsCertificateKeyFile /set/$1.pem \
  --tlsCAFile /set/ca.crt --tlsAllowConnectionsWithoutCertificates --tlsAllowInvalidHostnames \
  --setParameter enableTestCommands=1 --logpath /set/$1.log --unixSocketPrefix /set/$1 --fork
START
bash /set/start a 127.0.0.1 >/dev/null
bash /set/start b 127.0.0.2 >/dev/null
bash /set/start c 127.0.0.3 >/dev/null
mongosh --quiet 127.0.0.1 --eval '
  rs.initiate({ _id: "rs", settings: { electionTimeoutMillis: 3000 }, members: [
    { _id: 0, host: "a.cluster.test", priority: 2 }, { _id: 1, host: "b.cluster.test" },
    { _id: 2, host: "c.cluster.test", priority: 0 }] });
  while (!db.hello().isWritablePrimary) sleep(200);
  const admin = db.getSiblingDB("admin"), pwd = "rowdeo_dev";
  admin.createUser({ user: "rowdeo", pwd, roles: ["root"] });
  admin.auth("rowdeo", pwd);
  admin.createUser({ user: "old", pwd, roles: ["readWriteAnyDatabase"], mechanisms: ["SCRAM-SHA-1"] });
  db.getSiblingDB("demo").createUser({ user: "local", pwd, roles: ["readWrite"] });
  db.getSiblingDB("$external").createUser({ user: "CN=alice,O=people", roles: [{ role: "readWrite", db: "demo" }] });
  db.getSiblingDB("demo").items.insertMany(Array.from({ length: 5000 }, (_, i) => ({ _id: i, n: 0 })), { writeConcern: { w: 3 } });
' >/dev/null
export SSL_CERT_FILE=/set/ca.crt
/build/tests --ignored --test-threads=1
INSIDE
docker run --rm -d --name $name --memory 2500m --entrypoint sleep -v "$work:/work:ro" \
  -v rowdeo-mongodb-build:/build:ro --add-host a.cluster.test:127.0.0.1 \
  --add-host b.cluster.test:127.0.0.2 --add-host c.cluster.test:127.0.0.3 \
  --add-host sub.evil.test:127.0.0.1 "${1:-mongo:9.0.9}" infinity >/dev/null
docker exec $name bash /work/inside.sh
