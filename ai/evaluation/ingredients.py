"""Scores suggestions for unusual ingredient wording: uv run python -m evaluation.ingredients

A small starting set by one person. "none" means that no candidate is the same ingredient. A wrong name is the
costly mistake, because a reviewer may approve it without noticing; a missing suggestion only leaves work to do.
"""

import json
import os
import time
from pathlib import Path

import httpx

NOT_FOOD = ("heading", "tip", "alternative")


def main() -> None:
    address = os.environ.get("AI_SERVICE_URL", "http://127.0.0.1:8092")
    cases = [json.loads(line) for line in Path(__file__).with_suffix(".jsonl").read_text().splitlines()]
    right = wrong_name = 0
    times = []
    for case in cases:
        names = case["candidates"]
        request = {"line": case["line"], "recipe": "",
                   "candidates": [{"id": f"c{n}", "name": name} for n, name in enumerate(names, 1)]}
        started = time.perf_counter()
        response = httpx.post(f"{address}/v1/ingredients", json=request, timeout=60, trust_env=False)
        times.append(time.perf_counter() - started)
        answer = response.json().get("answer") or {}
        number = answer.get("candidate", "none").removeprefix("c")
        name = names[int(number) - 1] if number.isdigit() and 0 < int(number) <= len(names) else "none"
        got = answer.get("type") if answer.get("type") in NOT_FOOD else name
        right += got == case["expect"]
        if got != case["expect"]:
            wrong_name += got not in ("none", None, *NOT_FOOD)
            print(f"wrong  {case['line']!r}: expected {case['expect']}, got {got}")
    print(f"{right} of {len(cases)} right, {wrong_name} with a wrong ingredient. "
          f"Median {sorted(times)[len(times) // 2]:.2f} s")


if __name__ == "__main__":
    main()
