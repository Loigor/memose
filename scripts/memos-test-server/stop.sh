#!/usr/bin/env bash
# Stop the throwaway memos test server and drop all of its data.
set -euo pipefail
cd "$(dirname "$0")"
docker compose -f compose.yaml down -v
