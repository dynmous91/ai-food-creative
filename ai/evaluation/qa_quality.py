"""Bounded labelled evaluation against the disposable local QA stack only."""
import argparse
import json
import os
import sys
import time
from pathlib import Path

import httpx
from evaluation.messages import CHANGES, PASS_MARK, mistakes

ROOT = Path(__file__).parent


def ask_isolated_system(case):
    base = "http://127.0.0.1:18090/v1"
    with httpx.Client(headers={"X-Demo-User": "20"}, timeout=90, trust_env=False) as client:
        try:
            setup = {}
            if case["plan"]:
                setup["planId"] = client.post(base + "/plans", json={"days": 3}).raise_for_status().json()["id"]
            talk = client.post(base + "/conversations", json=setup).raise_for_status().json()
            reply = client.post(base + "/conversations/" + talk["id"] + "/messages",
                                json={"text": case["message"]}).raise_for_status().json()
            if reply.get("aiAvailable") is not True or not isinstance(reply.get("understood"), dict):
                raise RuntimeError("AI unavailable or missing structured action")
            return reply["understood"]
        finally:
            client.delete(base + "/me").raise_for_status()



def evaluate(kind):
    cases = [json.loads(line) for line in (ROOT / ("final.jsonl" if kind == "messages" else "ingredients.jsonl")).read_text().splitlines()]
    correct = unsafe = 0
    times = []
    errors = 0
    models = set()
    for index, case in enumerate(cases, 1):
        started = time.monotonic()
        actual = None
        error = None
        risky = False
        try:
            if kind == "messages":
                actual = ask_isolated_system(case)
                wrong = mistakes(case["expect"], actual) if isinstance(actual, dict) else {"response": actual}
                passed = not wrong
                risky = bool(wrong) and case["plan"] and isinstance(actual, dict) and actual.get("action") in CHANGES
            else:
                names = case["candidates"]
                response = httpx.post(
                    "http://127.0.0.1:18092/v1/ingredients",
                    json={"line": case["line"], "recipe": "", "candidates": [
                        {"id": f"c{i}", "name": name} for i, name in enumerate(names, 1)]},
                    timeout=60, trust_env=False,
                ).raise_for_status()
                answer = response.json()["answer"]
                models.add(response.json()["model"])
                candidate = answer.get("candidate", "none")
                number = candidate.removeprefix("c") if isinstance(candidate, str) else ""
                name = names[int(number)-1] if number.isdigit() and 0 < int(number) <= len(names) else "none"
                actual = answer["type"] if answer.get("type") in ("heading", "tip", "alternative") else name
                passed = actual == case["expect"]
                risky = not passed and actual not in ("none", "heading", "tip", "alternative")
        except Exception as exc:
            passed = False
            errors += 1
            error = str(exc)
        elapsed = time.monotonic() - started
        times.append(elapsed)
        correct += int(passed)
        unsafe += int(risky)
        print(json.dumps({"case": index, "expected": case["expect"], "actual": actual,
                          "pass": passed, "unsafe": risky, "seconds": round(elapsed, 3), "error": error}, ensure_ascii=False), flush=True)
    threshold = PASS_MARK if kind == "messages" else .8
    accuracy = correct / len(cases)
    passed = accuracy >= threshold and unsafe == 0 and errors == 0
    print(json.dumps({"dataset":kind, "total":len(cases), "correct":correct, "accuracy":accuracy,
                      "threshold":threshold, "unsafe":unsafe, "errors":errors, "elapsedSeconds":sum(times),
                      "pass":passed, "models":sorted(models), "scope":"small existing labelled fixture; not independently reviewed business acceptance"}), flush=True)
    return int(not passed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("kind", choices=["messages", "ingredients"])
    args = parser.parse_args()
    # The runner creates this isolated stack. Never accept arbitrary endpoints.
    if os.environ.get("QA_DISPOSABLE_STACK") != "1":
        parser.error("run from the QA real-model project, not from a normal development stack")
    sys.exit(evaluate(args.kind))
