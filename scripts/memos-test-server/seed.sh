#!/usr/bin/env bash
# Seed a throwaway memos test server: create the first (admin) user, sign in,
# mint a personal access token and create a couple of memos.
#
# Prints `export MEMOS_TEST_URL=...` / `export MEMOS_TEST_TOKEN=...` lines on
# stdout so a caller can `eval "$(./seed.sh)"`. Nothing is written to disk.
# The password and token are test-only and die with the throwaway data volume.
set -euo pipefail

URL="${MEMOS_TEST_URL:-http://127.0.0.1:5230}"
USER_NAME="${MEMOS_TEST_USER:-memose-test}"
# Random per-run password unless one is given; never commit a real one.
PASSWORD="${MEMOS_TEST_PASSWORD:-$(head -c 18 /dev/urandom | base64 | tr -d '/+=')}"

for _ in $(seq 1 30); do
  curl -fsS "$URL/api/instance/profile" >/dev/null 2>&1 && break
  sleep 1
done

json() { python3 -c "import sys,json; print(json.load(sys.stdin)$1)"; }

# First user on a fresh instance becomes the admin (host). Ignore "already exists".
curl -sS -X POST "$URL/api/users" -H 'Content-Type: application/json' \
  -d "{\"username\":\"$USER_NAME\",\"password\":\"$PASSWORD\",\"role\":\"ADMIN\"}" >/dev/null || true

signin=$(curl -fsS -X POST "$URL/api/auth/signin" -H 'Content-Type: application/json' \
  -d "{\"passwordCredentials\":{\"username\":\"$USER_NAME\",\"password\":\"$PASSWORD\"}}")
session=$(printf '%s' "$signin" | json "['accessToken']")
user=$(printf '%s' "$signin" | json "['user']['name']")

pat=$(curl -fsS -X POST "$URL/api/$user/personalAccessTokens" \
  -H "Authorization: Bearer $session" -H 'Content-Type: application/json' \
  -d '{"description":"memose test token","expiresInDays":1}')
token=$(printf '%s' "$pat" | json "['token']")

for content in "Seed memo one #memose-test" "Seed memo two (private)"; do
  curl -fsS -X POST "$URL/api/memos" -H "Authorization: Bearer $token" \
    -H 'Content-Type: application/json' \
    -d "{\"content\":\"$content\",\"visibility\":\"PRIVATE\"}" >/dev/null
done

echo "export MEMOS_TEST_URL=$URL"
echo "export MEMOS_TEST_TOKEN=$token"
