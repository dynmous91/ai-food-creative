"""Scores the running AI service on labelled messages.

  uv run python -m evaluation.messages           messages.jsonl, used while writing the prompt
  uv run python -m evaluation.messages unseen    unseen.jsonl, used later for improving the rules
  uv run python -m evaluation.messages final     final.jsonl, used for the rules on wishes and moves; not a fair score any more
  uv run python -m evaluation.messages compare   compare.jsonl, written to compare two models; its moves and wishes were read for the same rules

Add --system to send the messages to the running application (PUBLIC_ADDR) instead. That scores what a user
gets: the model together with the approved words of the catalog. It makes a plan as demo user 20 for each message
and deletes that user's data afterwards.

All are small starting sets by one person. The design asks for 100 messages, labelled by one person
and checked by another, before a model is chosen. The pass mark is 90%. A detail that the message does
not give counts as wrong. Naming the meal changed last
when the message says "that one" is allowed, because it changes nothing.
"""

import json
import os
import sys
import time
from pathlib import Path

import httpx

PASS_MARK = 0.9
PLAN = [
    ["Sup Ayam Wortel", "Ayam Bakar Madu", "Opor Ayam"],
    ["Tumis Kangkung", "Rendang Sapi", "Ikan Goreng"],
    ["Soto Betawi", "Capcay", "Telur Balado"],
]
LAST = {"day": 2, "place": 1}
CHANGES = {"make_plan", "swap_meal", "adjust_meal", "remove_meal", "move_meal", "undo"}


def fits(wanted, got) -> bool:
    if isinstance(wanted, dict):
        return any(fits(option, got) for option in wanted["any"])
    if wanted == "*":
        return got is not None
    if isinstance(wanted, list) and not isinstance(got, list):
        return got in wanted
    return wanted == got


def mistakes(expected: dict, answer: dict) -> dict:
    wrong = {}
    for field in expected.keys() | answer.keys():
        if field == "reason" and field not in expected:
            continue  # It only matters for "ask" and "decline".
        if not fits(expected.get(field, [] if isinstance(answer.get(field), list) else None), answer.get(field)):
            wrong[field] = answer.get(field)
    if "day" not in expected and "place" not in expected and (answer.get("day"), answer.get("place")) in ((2, None), (2, 1)):
        wrong.pop("day", None), wrong.pop("place", None)
    return wrong


def ask_model(case: dict) -> tuple[dict | None, str, float]:
    request = {"message": case["message"], "plan": PLAN if case["plan"] else [], "criteria": {},
               "lastChanged": LAST if case["plan"] else None, "recentMessages": []}
    address = os.environ.get("AI_SERVICE_URL", "http://127.0.0.1:8092")
    started = time.perf_counter()
    response = httpx.post(f"{address}/v1/actions", json=request, timeout=60, trust_env=False)
    seconds, reply = time.perf_counter() - started, response.json()
    return reply.get("answer"), reply.get("model", "?"), seconds


def ask_system(case: dict) -> tuple[dict | None, str, float]:
    address = f"http://{os.environ.get('PUBLIC_ADDR', '127.0.0.1:8090')}/v1"
    with httpx.Client(headers={"X-Demo-User": "20"}, timeout=90, trust_env=False) as client:
        started = {}
        if case["plan"]:
            started = {"planId": client.post(f"{address}/plans", json={"days": 3}).raise_for_status().json()["id"]}
        talk = client.post(f"{address}/conversations", json=started).raise_for_status().json()
        began = time.perf_counter()
        reply = client.post(f"{address}/conversations/{talk['id']}/messages", json={"text": case["message"]}).json()
        seconds = time.perf_counter() - began
        client.delete(f"{address}/me")
    return reply.get("understood"), "whole system", seconds


def main() -> int:
    ask = ask_system if "--system" in sys.argv else ask_model
    name = next((word for word in sys.argv[1:] if not word.startswith("-")), "messages")
    cases = [json.loads(line) for line in Path(__file__).with_name(f"{name}.jsonl").read_text().splitlines()]
    right, harmful, times, model = 0, 0, [], "?"
    for case in cases:
        answer, model, seconds = ask(case)
        times.append(seconds)
        if answer is None:
            print(f"failed {case['message']!r}")
            continue
        wrong = mistakes(case["expect"], answer)
        right += not wrong
        harmful += bool(wrong) and case["plan"] and answer["action"] in CHANGES
        if wrong:
            print(f"wrong  {case['message']!r}: expected {case['expect']}, got {wrong}")
    share = right / len(cases)
    print(f"{model}, {name}: {right} of {len(cases)} right ({share:.0%}), pass mark {PASS_MARK:.0%}. "
          f"{harmful} wrong answers would change a plan. "
          f"Median {sorted(times)[len(times) // 2]:.2f} s, slowest {max(times):.2f} s")
    return 0 if share >= PASS_MARK else 1


if __name__ == "__main__":
    sys.exit(main())
