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
  printf 'subjectAltName=DNS:localhost,DNS:grimo-pg-ssl\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n' > ext.cnf
  openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out server.crt -days 3650 -extfile ext.cnf
  cd - >/dev/null
fi

# The tunnelled VerifyFull test dials grimo-pg-ssl by name from the bastion, so
# the server cert must carry that SAN (and not 127.0.0.1, which would hide an SNI bug).
if ! openssl x509 -in "$CERTDIR/server.crt" -noout -text 2>/dev/null | grep -q "DNS:grimo-pg-ssl"; then
  cd "$CERTDIR"
  printf 'subjectAltName=DNS:localhost,DNS:grimo-pg-ssl\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n' > ext.cnf
  openssl req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj "/CN=localhost"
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

# --- sshd bastion container for tunnel tests ---
# The bastion joins the same user-defined network as the postgres containers so
# its sshd resolves grimo-pg and grimo-pg-ssl by container name.
SSHDIR="$(pwd)/target/grimo-ssh"
mkdir -p "$SSHDIR"
if [ ! -f "$SSHDIR/id_ed25519" ]; then
  ssh-keygen -q -t ed25519 -N "" -f "$SSHDIR/id_ed25519" -C "grimo-sshd-test"
fi
chmod 600 "$SSHDIR/id_ed25519"

cat > "$SSHDIR/start-sshd.sh" <<'EOF'
#!/bin/sh
set -e
apk add --no-cache openssh >/dev/null
id grimo >/dev/null 2>&1 || adduser -D -s /bin/sh grimo
echo 'grimo:grimo-test-ssh' | chpasswd
ssh-keygen -A >/dev/null
mkdir -p /run/sshd
touch /tmp/grimo-sshd-ready
exec /usr/sbin/sshd -D -e -p 22 \
  -o PermitRootLogin=no \
  -o PasswordAuthentication=no \
  -o KbdInteractiveAuthentication=no \
  -o PubkeyAuthentication=yes \
  -o AuthorizedKeysFile=/keys/id_ed25519.pub \
  -o StrictModes=no \
  -o AllowTcpForwarding=yes \
  -o AllowAgentForwarding=no
EOF
chmod +x "$SSHDIR/start-sshd.sh"

docker network inspect grimo-test >/dev/null 2>&1 || docker network create grimo-test >/dev/null
docker network connect grimo-test grimo-pg 2>/dev/null || true
docker network connect grimo-test grimo-pg-ssl 2>/dev/null || true

docker rm -f grimo-sshd >/dev/null 2>&1 || true
docker run -d --name grimo-sshd --network grimo-test -p 2222:22 \
  -v "$SSHDIR":/keys:ro alpine:3.20 sh /keys/start-sshd.sh >/dev/null

i=0
until docker exec grimo-sshd test -f /tmp/grimo-sshd-ready >/dev/null 2>&1 \
  && bash -c 'exec 3<>/dev/tcp/127.0.0.1/2222' >/dev/null 2>&1; do
  i=$((i+1)); [ "$i" -gt 90 ] && { echo "grimo-sshd never became ready" >&2; docker logs grimo-sshd >&2 || true; exit 1; }
  sleep 1
done

echo "ready: grimo-pg on :5433, grimo-pg-ssl on :5435, grimo-sshd on :2222 (CA at $CERTDIR/ca.pem)"
echo "ssh test key: $SSHDIR/id_ed25519 (user grimo, network grimo-test)"
echo "for VerifyFull tests: GRIMO_CA_BUNDLE=$CERTDIR/ca.pem"
