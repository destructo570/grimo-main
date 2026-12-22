#!/bin/sh
# Starts the docker databases the grimo test suite needs:
#   grimo-pg      plaintext, localhost:5433
#   grimo-pg-ssl  TLS with a repo-local self-signed CA, localhost:5435
# Certificates are generated under target/grimo-tls (never committed).
set -e
CERTDIR="$(pwd)/target/grimo-tls"
mkdir -p "$CERTDIR"

if ! docker info >/dev/null 2>&1; then
  echo "docker daemon not running (start Docker Desktop first)" >&2
  exit 1
fi

# --- certificates (only when missing) ---
if [ ! -f "$CERTDIR/ca.pem" ]; then
  cd "$CERTDIR"
  openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 3650 -subj "/CN=grimo-test-ca"
  openssl req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj "/CN=localhost"
  printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n' > ext.cnf
  openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out server.crt -days 3650 -extfile ext.cnf
  cd - >/dev/null
fi

# --- fix cert ownership for the postgres (uid 70) container user ---
docker rm -f grimo-pg-ssl >/dev/null 2>&1 || true
docker run --rm -v "$CERTDIR":/certs --entrypoint sh postgres:17-alpine \
  -c "chown 70:70 /certs/server.key /certs/server.crt && chmod 600 /certs/server.key && chmod 644 /certs/server.crt"

# --- plaintext container ---
docker start grimo-pg >/dev/null 2>&1 || docker run -d --name grimo-pg -p 5433:5432 \
  -e POSTGRES_USER=grimo -e POSTGRES_PASSWORD=grimo-test -e POSTGRES_DB=grimo_test postgres:17-alpine

# --- TLS container ---
docker run -d --name grimo-pg-ssl -p 5435:5432 \
  -e POSTGRES_USER=grimo -e POSTGRES_PASSWORD=grimo-test -e POSTGRES_DB=grimo_ssl \
  -v "$CERTDIR":/certs \
  postgres:17-alpine postgres -c ssl=on -c ssl_cert_file=/certs/server.crt -c ssl_key_file=/certs/server.key

# --- wait for readiness ---
for c in "grimo-pg grimo_test" "grimo-pg-ssl grimo_ssl"; do
  set -- $c
  i=0
  until docker exec "$1" pg_isready -U grimo -d "$2" >/dev/null 2>&1; do
    i=$((i+1)); [ "$i" -gt 30 ] && { echo "$1 never became ready" >&2; exit 1; }
    sleep 1
  done
done

echo "ready: grimo-pg on :5433, grimo-pg-ssl on :5435 (CA at $CERTDIR/ca.pem)"
echo "for VerifyFull tests: GRIMO_CA_BUNDLE=$CERTDIR/ca.pem"
