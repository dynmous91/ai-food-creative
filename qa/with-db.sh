#!/usr/bin/env bash
# A fresh PostgreSQL 18 container per invocation. No .env or real client data.
set -euo pipefail
cd "$(dirname "$0")/.."
mode="${1:?usage: with-db.sh integration|acceptance|replica|serve|serve-load|serve-real}"
case "$mode" in integration|acceptance|replica|serve|serve-load|serve-real) ;; *) exit 2;; esac
project="mealplan-qa-$$"
# Another port lets a run start while an earlier one still holds the default.
export QA_POSTGRES_PORT="${QA_POSTGRES_PORT:-55439}" QA_MYSQL_PORT="${QA_MYSQL_PORT:-53316}"
dc=(docker compose -f qa/compose.yaml -p "$project")
children=""
raw=$(mktemp -d)
cleanup() {
  trap - EXIT INT TERM
  for pid in $children; do kill "$pid" 2>/dev/null || true; done
  for pid in $children; do wait "$pid" 2>/dev/null || true; done
  "${dc[@]}" down --volumes --remove-orphans >&2 || true
  rm -rf "$raw"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
"${dc[@]}" up -d --wait postgres
export TEST_POSTGRES_URL=postgres://postgres:qa-local@127.0.0.1:$QA_POSTGRES_PORT
# Never import an environment file or point at external resources.
export ADMIN_DATABASE_URL="$TEST_POSTGRES_URL/mealplan"
export SOURCE_DIR=synthetic/data/source RAW_DIR="$raw" CATALOG_DIR=catalog WEB_DIR=web/dist
export AI_SERVICE_URL=http://127.0.0.1:18092 AI_GATEWAY_URL=http://127.0.0.1:18094/v1
export AI_EMBEDDINGS_URL="$AI_GATEWAY_URL" CHAT_MODEL=fake-rules EMBEDDING_MODEL=fake-rules AI_GATEWAY_KEY=local
export PUBLIC_ADDR=127.0.0.1:18090 PRIVATE_ADDR=127.0.0.1:18091 DEMO_USERS=20 ALLOW_OTHER_MACHINES=no
[ -f synthetic/data/source/recipes.csv ] || python3 synthetic/generate.py
if [ "$mode" = integration ]; then
  cargo test --locked --manifest-path app/Cargo.toml --test api --test pipeline -- --test-threads=1
  exit
fi
if [ "$mode" = acceptance ]; then
  cargo test --locked --manifest-path app/Cargo.toml --test acceptance -- --test-threads=1
  exit
fi
if [ "$mode" = replica ]; then
  "${dc[@]}" up -d --wait mysql
  export TEST_MYSQL_ADDRESS=127.0.0.1:$QA_MYSQL_PORT/mobile
  cargo test --locked --manifest-path app/Cargo.toml --test replica -- --ignored --test-threads=1
  exit
fi
build=debug
if [ "$mode" = serve-load ] || [ "$mode" = serve-real ]; then
  build=release
  cargo build --release --locked --manifest-path app/Cargo.toml
else
  cargo build --locked --manifest-path app/Cargo.toml
fi
(cd web && npm run build)
if [ "$mode" = serve-real ]; then
  command -v llama-server >/dev/null || { echo "Missing llama-server" >&2; exit 1; }
  for model in models/Qwen3.5-2B-Q4_K_M.gguf models/Qwen3.5-4B-Q4_K_M.gguf models/multilingual-e5-small-f16.gguf; do
    [ -f "$model" ] || { echo "Missing local model: $model" >&2; exit 1; }
  done
  export AI_GATEWAY_URL=http://127.0.0.1:18093/v1 AI_EMBEDDINGS_URL=http://127.0.0.1:18095/v1
  export CHAT_MODEL=qwen3.5-2b EMBEDDING_MODEL=multilingual-e5-small
  # Q-02 starts this model itself, as scripts/suggest.sh does, so the load tests run without it.
  export INGREDIENT_GATEWAY_URL=http://127.0.0.1:18096/v1 INGREDIENT_MODEL=qwen3.5-4b
  common=(--host 127.0.0.1 --parallel 1 --offline --no-webui --sleep-idle-seconds 600 --log-verbosity 1)
  llama-server -m models/Qwen3.5-2B-Q4_K_M.gguf --alias "$CHAT_MODEL" --port 18093 --ctx-size 8192 --jinja --cache-ram 512 --ctx-checkpoints 4 "${common[@]}" & children="$children $!"
  llama-server -m models/multilingual-e5-small-f16.gguf --alias "$EMBEDDING_MODEL" --port 18095 --embedding --pooling mean --ctx-size 512 --batch-size 512 --ubatch-size 512 "${common[@]}" & children="$children $!"
else
  (cd ai && exec .venv/bin/uvicorn tests.fake_gateway:app --host 127.0.0.1 --port 18094) & children="$children $!"
fi
(cd ai && exec .venv/bin/uvicorn service:app --host 127.0.0.1 --port 18092) & children="$children $!"
wait_for() {
  for _ in $(seq 600); do
    curl -fsS "$1" >/dev/null 2>&1 && return
    sleep .2
  done
  echo "QA service not ready: $1" >&2; return 1
}
if [ "$mode" = serve-real ]; then
  wait_for http://127.0.0.1:18093/health
  wait_for http://127.0.0.1:18095/health
else
  wait_for http://127.0.0.1:18094/openapi.json
fi
wait_for http://127.0.0.1:18092/health
app/target/"$build"/pipeline init
"${dc[@]}" exec -T postgres psql -v ON_ERROR_STOP=1 -U postgres -d mealplan \
  -c "ALTER ROLE mealplan_service PASSWORD 'qa-local'" -c "ALTER ROLE mealplan_pipeline PASSWORD 'qa-local'"
export SERVICE_DATABASE_URL=postgres://mealplan_service:qa-local@127.0.0.1:$QA_POSTGRES_PORT/mealplan
export PIPELINE_DATABASE_URL=postgres://mealplan_pipeline:qa-local@127.0.0.1:$QA_POSTGRES_PORT/mealplan
app/target/"$build"/pipeline run
app/target/"$build"/service & service_pid=$!; children="$children $service_pid"
wait_for http://127.0.0.1:18090/health
echo "QA_PIDS:$children"
echo 'QA_STACK_READY'
wait "$service_pid"
