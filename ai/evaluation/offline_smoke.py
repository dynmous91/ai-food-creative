"""Offline CPU smoke of the real GGUF model with the application prompt and schema.

No HTTP, no DB, no external model. Manually framed Qwen chat input, then production
conversation validation. This is NOT the whole-system held-out accuracy evaluation.
Run from ai/: .venv/bin/python -m evaluation.offline_smoke --cases 1,11,24,34
"""
import argparse
import asyncio
import json
import re
import subprocess
import time
from pathlib import Path

import conversation
import model
from evaluation.messages import LAST, PLAN, mistakes

MODEL = Path(__file__).resolve().parents[2] / "models/Qwen3.5-2B-Q4_K_M.gguf"


async def ask(task, request, form, complete):
    prompt = ("<|im_start|>system\n" + model.instructions(task) + "<|im_end|>\n<|im_start|>user\n"
              + json.dumps(request, ensure_ascii=False)
              + "<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n")
    command = ["llama-completion", "--offline", "-m", str(MODEL), "--device", "none", "--fit", "off",
               "--no-op-offload", "--no-kv-offload", "-ngl", "0", "-t", "4", "-c", "4096", "-n", "300",
               "--temp", "0", "--no-conversation", "--no-display-prompt", "--color", "off", "--no-warmup",
               "--json-schema", json.dumps(form), "-p", prompt]
    result = await asyncio.to_thread(subprocess.run, command, capture_output=True, text=True, timeout=90)
    if result.returncode:
        raise RuntimeError("local inference failed: " + result.stderr[-700:])
    try:
        raw, _ = json.JSONDecoder().raw_decode(result.stdout.strip())
        answer = complete(raw)
    except (ValueError, TypeError, KeyError) as error:
        raise model.BadAnswer("not valid JSON") from error
    if not model.contract(f"{task}.answer").is_valid(answer):
        raise model.BadAnswer("contract violation")
    count = re.search(r"prompt eval time\s*=.*?/\s*(\d+) tokens", result.stderr)
    tokens = int(count[1]) if count else 0
    return model.Reply(answer, MODEL.name + " " + task + "." + model.PROMPTS[task], tokens, 0)


async def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cases", default="1,11,24,34", help="1-based row numbers from final.jsonl")
    args = parser.parse_args()
    cases = [json.loads(line) for line in Path(__file__).with_name("final.jsonl").read_text().splitlines()]
    indices = [int(i) for i in args.cases.split(",")]
    if not indices or any(i < 1 or i > len(cases) for i in indices):
        parser.error("case index is outside fixture")
    conversation.ask = ask
    failures = 0
    for n in indices:
        case = cases[n - 1]
        request = {"message": case["message"], "plan": PLAN if case["plan"] else [], "criteria": {},
                   "lastChanged": LAST if case["plan"] else None, "recentMessages": []}
        start = time.monotonic()
        try:
            reply = await conversation.read_message(request)
            wrong = mistakes(case["expect"], reply.answer)
            failure = bool(wrong)
            print(json.dumps({"case": n, "message": case["message"], "expected": case["expect"],
                              "actual": reply.answer, "wrong": wrong, "pass": not failure,
                              "seconds": round(time.monotonic() - start, 2),
                              "input_tokens": reply.input_tokens}, ensure_ascii=False), flush=True)
        except Exception as error:
            failure = True
            print(json.dumps({"case": n, "pass": False, "error": str(error)}, ensure_ascii=False), flush=True)
        failures += failure
    print(f"{len(indices)-failures}/{len(indices)} passed; direct CPU smoke only, not whole-system acceptance", flush=True)
    return int(failures > 0)


if __name__ == "__main__":
    raise SystemExit(asyncio.run(main()))
