"""NOT AI. A stand-in for the local model, for tests and `scripts/dev.sh --fake-ai` only.

It speaks the same protocol as llama.cpp and LiteLLM, and answers with a few fixed word rules.
It shows that the parts work together. It says nothing about the quality or speed of a real model.
"""

import hashlib
import json
import math
import re

from fastapi import Body, FastAPI

app = FastAPI()
MODEL = "fake-rules"
FOODS = ["ayam", "ikan", "udang", "daging sapi", "telur", "tahu", "tempe", "salmon", "cumi", "bebek", "sayur",
         "chicken", "fish", "beef", "egg", "vegetables"]
DISHES = ["sup", "tumis", "soto"]
WARM = {"hangat", "hujan", "warm", "rainy", "kuahnya", "sup", "soto"}


def empty() -> dict:
    lists = {"ingredients": [], "categories": [], "products": []}
    names = ["days", "nutrition", "maxMinutes", "minMinutes", "spicy", "wish", "day", "place", "toDay", "servings", "reason"]
    return lists | dict.fromkeys(names)


def number(pattern: str, text: str) -> int | None:
    found = re.search(pattern, text)
    return int(found[1]) if found else None


def action(request: dict) -> dict:
    text, answer = request["message"].lower(), empty()
    has = lambda *words: any(re.search(rf"\b{word}", text) for word in words)  # noqa: E731
    answer["ingredients"] = [food for food in FOODS if has(food)][:6]
    answer["categories"] = [dish for dish in DISHES if re.search(rf"\b{dish}\b", text)]
    answer["day"] = number(r"(?:hari ke-?\s?|day )(\d)", text)
    answer["toDay"] = number(r"(?:ke hari|to day) (?:ke-?)?(\d)", text)
    order = [("pertama", "first"), ("kedua", "second"), ("ketiga", "third")]
    answer["place"] = next((at for at, words in enumerate(order, 1) if has(*words)), None) or number(r"^(\d)$", text)
    if (days := number(r"(\d) (?:hari|days?)\b", text)) in (1, 3, 7):
        answer["days"] = days
    if has("cepat", "quick"):
        answer["maxMinutes"] = 25
    if has("pedas", "spicy"):
        answer["spicy"] = not has("jangan", "tidak", "kurang", "less", "not", "no ")
    if has("hangat", "hujan", "warm", "rainy"):
        answer["wish"] = request["message"][:200]
    rules = [
        ("decline", has("diabetes", "alergi", "allerg", "obat", "medicine")),
        ("decline", has("politik", "presiden", "president", "cuaca", "weather", "code", "puisi", "poem")),
        ("undo", has("undo", "batalkan", "kembalikan")),
        ("make_grocery_list", has("belanja", "grocery", "shopping")),
        ("save_plan", has("simpan", "save")),
        ("explain", has("kenapa", "mengapa", "why")),
        ("move_meal", has("pindah", "move")),
        ("remove_meal", has("hapus", "lewati", "remove", "skip")),
        ("adjust_meal", has("yang itu", "that one") or (answer["spicy"] is False and bool(request["plan"]))),
        ("swap_meal", has("ganti", "change", "swap") or answer["place"] is not None),
        ("make_plan", any(answer[name] for name in ("days", "ingredients", "categories", "maxMinutes", "wish"))),
    ]
    chosen = next((index for index, (_, applies) in enumerate(rules) if applies), None)
    answer["action"] = "ask" if chosen is None else rules[chosen][0]
    answer["reason"] = {None: "unclear", 0: "medical", 1: "not_about_meals"}.get(chosen)
    return answer


def menu(request: dict) -> dict:
    numbers = iter(range(1, len(request["recipes"]) + 1))
    return {day: [n for _, n in zip(range(meals), numbers)] for day, meals in request["meals needed"].items()}


def ingredient(request: dict) -> dict:
    fits = [name for name in request["known ingredients"] if name in request["line"].lower()]
    return {"type": "unspecified", "ingredient": max(fits, key=len, default="none")}


@app.post("/v1/chat/completions")
async def chat(body: dict = Body()):
    task = body["response_format"]["json_schema"]["name"]
    request = json.loads(body["messages"][-1]["content"])
    answer = {"actions": action, "menus": menu, "ingredients": ingredient}[task](request)
    content = json.dumps(answer)
    return {
        "id": "fake", "object": "chat.completion", "created": 0, "model": MODEL,
        "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": content}}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
    }


@app.post("/v1/embeddings")
async def embeddings(body: dict = Body()):
    def vector(text: str) -> list[float]:
        words = re.findall(r"\w+", text.lower())[1:]  # Without "query" or "passage".
        values = [0.0] * 384
        for word in words:
            values[int(hashlib.sha256(word.encode()).hexdigest(), 16) % 383 + 1] += 1
        values[0] = 20.0 * bool(WARM & set(words))
        length = math.sqrt(sum(value * value for value in values)) or 1
        return [value / length for value in values]

    data = [{"object": "embedding", "index": at, "embedding": vector(text)} for at, text in enumerate(body["input"])]
    return {"object": "list", "model": MODEL, "data": data, "usage": {"prompt_tokens": 1, "total_tokens": 1}}
