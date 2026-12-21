#!/usr/bin/env bash
# Asks the 4B ingredient model about unknown recipe lines that have no saved answer. A person still approves each one.
# With scripts/models.sh running, the pipeline already does this after each publish; this catches up on the rest.
# Without it, this starts the ingredient model for the job and stops it afterwards.
#   scripts/suggest.sh         needs scripts/dev.sh running; starts the model only while the chat model is out of memory
#   scripts/suggest.sh --now   also starts it while the chat model is in use, which takes more than the 4 GB budget
set -euo pipefail
cd "$(dirname "$0")/.."
now=no
case "${1:-}" in
  --now) now=yes ;;
  "") ;;
  *) echo "usage: scripts/suggest.sh [--now]" >&2; exit 2 ;;
esac
[ -f .env ] && { set -a; . ./.env; set +a; }
gateway=${INGREDIENT_GATEWAY_URL:-}
[ -n "$gateway" ] || { echo "Set INGREDIENT_GATEWAY_URL and INGREDIENT_MODEL in .env first. See .env.example" >&2; exit 1; }
curl -fs "${AI_SERVICE_URL:-http://127.0.0.1:8092}/health" >/dev/null ||
  { echo "The AI service is not running. Start scripts/dev.sh first" >&2; exit 1; }

# Already running with scripts/models.sh: just ask.
if curl -fs -m 3 "${gateway%/v1}/health" >/dev/null; then
  exec app/target/debug/pipeline suggest
fi

# Both chat models together need about 6 GB. The small one leaves memory after ten minutes without use.
chat=${AI_GATEWAY_URL:-http://127.0.0.1:8093/v1}
if [ "$now" = no ] && state=$(curl -fs -m 3 "${chat%/v1}/props") && ! grep -q '"is_sleeping": *true' <<<"$state"; then
  echo "The chat model is in memory. Try again after ten minutes without chat, or use --now" >&2
  exit 1
fi

INGREDIENT_PORT=$(sed -E 's|.*:([0-9]+)(/.*)?$|\1|' <<<"$gateway") scripts/models.sh ingredients & model=$!
trap 'kill "$model" 2>/dev/null || true; wait "$model" 2>/dev/null || true' EXIT
trap 'exit 130' INT TERM
for _ in $(seq 300); do
  curl -fs "${gateway%/v1}/health" >/dev/null && break
  kill -0 "$model" 2>/dev/null || { echo "The ingredient model did not start" >&2; exit 1; }
  sleep 0.2
done
app/target/debug/pipeline suggest
