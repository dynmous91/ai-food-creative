#!/usr/bin/env bash
# Starts every local model the application uses, on this machine only. Run it in its own terminal; stop it
# with Ctrl+C. Each model leaves memory after ten minutes without use, and loads again at the next request.
#   scripts/models.sh [2b|4b]       all models; the chat model is Qwen3.5 2B unless 4b is given
#   scripts/models.sh ingredients   only the ingredient model; scripts/suggest.sh uses this when it is not running
#   chat model       http://127.0.0.1:8093/v1   chat and menus
#   search model     http://127.0.0.1:8095/v1   recipe search by meaning
#   ingredient model http://127.0.0.1:8096/v1   unknown recipe lines, for grocery lists and the reviewer
set -euo pipefail
cd "$(dirname "$0")/.."

size=${1:-2b}
case "$size" in
  2b) chat=models/Qwen3.5-2B-Q4_K_M.gguf ;;
  4b) chat=models/Qwen3.5-4B-Q4_K_M.gguf ;;
  ingredients) chat= ;;
  *) echo "usage: scripts/models.sh [2b|4b|ingredients]" >&2; exit 2 ;;
esac
search=models/multilingual-e5-small-f16.gguf
command -v llama-server >/dev/null || { echo "Please install llama.cpp first. See README.md" >&2; exit 1; }
ingredients=models/Qwen3.5-4B-Q4_K_M.gguf
files=("$chat" "$search" "$ingredients")
[ "$size" = ingredients ] && files=("$ingredients")
for file in "${files[@]}"; do
  [ -f "$file" ] || { echo "$file is missing. See README.md" >&2; exit 1; }
done

children=()
stop() { trap - EXIT INT TERM; [ ${#children[@]} -eq 0 ] || kill "${children[@]}" 2>/dev/null || true; wait; }
trap stop EXIT
trap 'exit 0' INT TERM

# One request at a time, so memory stays fixed. An unused model leaves memory after ten minutes.
# The cache keeps read instructions, so answers take 1 second and not 4. Without a limit it grew to 2.9 GB in a test.
# --metrics serves queue, speed and cache use at /metrics for Prometheus (deployments-experiments/ai-food-creative).
# Info level shows each request and its timing, never the prompt. MODEL_LOG_VERBOSITY=1 shows only errors.
common=(--host 127.0.0.1 --parallel 1 --offline --no-webui --metrics --sleep-idle-seconds "${MODEL_IDLE_SECONDS:-600}"
  --log-verbosity "${MODEL_LOG_VERBOSITY:-3}" --log-timestamps --log-prefix --log-colors off)
# Each model's lines start with its name, and are also kept in logs/<name>.log for this start.
mkdir -p logs
label() { : > "logs/$1.log"; tee -a "logs/$1.log" | sed -u "s/^/$(printf '%-19s' "[$1]")/"; }
chat_options=(--ctx-size 8192 --jinja --cache-ram 512 --ctx-checkpoints 4)
if [ "$size" = ingredients ]; then
  ports=("${INGREDIENT_PORT:-8096}")
  llama-server -m "$ingredients" --alias qwen3.5-4b --port "${ports[0]}" "${chat_options[@]}" "${common[@]}" \
    > >(label ingredient-model) 2>&1 & children+=($!)
else
  ports=(8093 8095 "${INGREDIENT_PORT:-8096}")
  llama-server -m "$chat" --alias "qwen3.5-$size" --port 8093 "${chat_options[@]}" "${common[@]}" \
    > >(label chat-model) 2>&1 & children+=($!)
  llama-server -m "$search" --alias multilingual-e5-small --port 8095 --embedding --pooling mean \
    --ctx-size 512 --batch-size 512 --ubatch-size 512 "${common[@]}" > >(label search-model) 2>&1 & children+=($!)
  # With it running, the pipeline answers unknown lines after each publish, and lists ask about new ones.
  llama-server -m "$ingredients" --alias qwen3.5-4b --port "${ports[2]}" "${chat_options[@]}" "${common[@]}" \
    > >(label ingredient-model) 2>&1 & children+=($!)
fi

for port in "${ports[@]}"; do
  for _ in $(seq 150); do curl -fs "http://127.0.0.1:$port/health" >/dev/null && break; sleep 0.2; done
  curl -fs "http://127.0.0.1:$port/health" >/dev/null || { echo "The model on port $port did not start" >&2; exit 1; }
done
echo "Local models are ready. Stop with Ctrl+C"
wait
