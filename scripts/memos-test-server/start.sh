#!/usr/bin/env bash
# Start the throwaway memos test server (localhost only) and seed it.
# Usage: eval "$(scripts/memos-test-server/start.sh)"
set -euo pipefail
cd "$(dirname "$0")"
docker compose -f compose.yaml up -d >&2
MEMOS_TEST_URL="http://127.0.0.1:${MEMOS_TEST_PORT:-5230}" ./seed.sh
