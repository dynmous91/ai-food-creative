#!/usr/bin/env bash
# Starts everything on this machine with invented recipes. Stop it with Ctrl+C.
#   scripts/dev.sh            uses the model behind AI_GATEWAY_URL; without one, plans use the basic method
#   scripts/dev.sh --fake-ai  uses fixed word rules in place of the model, to try the chat. This is not AI
set -euo pipefail
cd "$(dirname "$0")/.."

fake=no
case "${1:-}" in
  --fake-ai) fake=yes ;;
  "") ;;
  *) echo "usage: scripts/dev.sh [--fake-ai]" >&2; exit 2 ;;
esac
for tool in docker cargo uv node npm; do
  command -v "$tool" >/dev/null || { echo "Please install $tool first. See README.md" >&2; exit 1; }
done
node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)' ||
  { echo "Node 22 or newer is needed. With nvm: nvm use 22" >&2; exit 1; }

[ -f .env ] || cp .env.example .env
set -a; . ./.env; set +a
export WEB_DIR=web/dist
if [ "$fake" = yes ]; then
  # Its own model name, so its vectors never mix with real ones.
  export AI_GATEWAY_URL=http://127.0.0.1:8094/v1 AI_EMBEDDINGS_URL= EMBEDDING_MODEL=fake-rules CHAT_MODEL=fake-rules
  export INGREDIENT_GATEWAY_URL= INGREDIENT_MODEL=
fi

children=()
stop() { trap - EXIT INT TERM; [ ${#children[@]} -eq 0 ] || kill "${children[@]}" 2>/dev/null || true; wait; }
trap stop EXIT
trap 'exit 0' INT TERM

# Each part's lines start with its name, and are also kept in logs/<name>.log for this start.
# The logs hold names, counts, times and results, never what a user wrote. LOG_FORMAT=json and RUST_LOG=debug change them.
mkdir -p logs
rm -f logs/service.log logs/ai.log logs/pipeline.log logs/fake-ai.log
label() { tee -a "logs/$1.log" | sed -u "s/^/$(printf '%-11s' "[$1]")/"; }

wait_for() {
  for _ in $(seq 100); do curl -fs "$1" >/dev/null 2>&1 && return; sleep 0.2; done
  echo "$1 did not start" >&2; exit 1
}

echo "Building"
cargo build --quiet --manifest-path app/Cargo.toml
(cd ai && uv sync --quiet --locked)
(cd web && { [ -d node_modules ] || npm ci --no-audit --no-fund --silent; } && npm run --silent build >/dev/null)

echo "Database"
docker compose up -d --wait postgres
app/target/debug/pipeline init > >(label pipeline) 2>&1
docker compose exec -T postgres psql -qU postgres -d mealplan \
  -c "ALTER ROLE mealplan_service PASSWORD 'dev'" -c "ALTER ROLE mealplan_pipeline PASSWORD 'dev'"

[ -f synthetic/data/source/recipes.csv ] || python3 synthetic/generate.py

if [ "$fake" = yes ]; then
  echo "NOTE: --fake-ai answers with fixed word rules. It says nothing about a real model."
  (cd ai && exec .venv/bin/uvicorn tests.fake_gateway:app --port 8094 --log-level warning) > >(label fake-ai) 2>&1 & children+=($!)
  for _ in $(seq 100); do (echo > /dev/tcp/127.0.0.1/8094) 2>/dev/null && break; sleep 0.2; done
fi
(cd ai && exec .venv/bin/uvicorn service:app --port 8092 --log-level info --no-access-log) > >(label ai) 2>&1 & children+=($!)
wait_for http://127.0.0.1:8092/health

echo "Recipes"
app/target/debug/pipeline run > >(label pipeline) 2>&1
app/target/debug/service > >(label service) 2>&1 & children+=($!)
wait_for "http://$PUBLIC_ADDR/health"

# The local AI reads every ingredient line ahead, in the background, so grocery lists find its answers waiting.
# The first time this takes 1 to 2 seconds a wording; afterwards only new wordings are read.
if [ -n "${INGREDIENT_GATEWAY_URL:-}" ] && curl -fs -m 3 "${INGREDIENT_GATEWAY_URL%/v1}/health" >/dev/null; then
  app/target/debug/pipeline suggest > >(label pipeline) 2>&1 & children+=($!)
elif [ "$fake" = no ]; then
  echo "NOTE: the ingredient model is not running, so the AI does not read grocery lines. Start scripts/models.sh"
fi

echo
echo "Plan meals:          http://$PUBLIC_ADDR"
echo "Review ingredients:  http://$PRIVATE_ADDR"
echo "Logs:                each line starts with its part; also in logs/"
echo "Stop with Ctrl+C"
wait
