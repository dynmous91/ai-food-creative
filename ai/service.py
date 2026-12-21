"""The AI service. It suggests; the Rust service decides. It has no database and keeps nothing."""

import time

import openai
from fastapi import Body, FastAPI
from fastapi.responses import JSONResponse

import facts
from conversation import read_message
from model import BadAnswer, Reply, ask, chat_model, contract, log

app = FastAPI(title="Meal plan AI service", docs_url=None, redoc_url=None, openapi_url=None)
for task in ("actions", "ingredients"):
    chat_model(task)  # A wrong gateway address stops the program at the start, not at the first message.


def refusal(status: int, code: str, message: str) -> JSONResponse:
    return JSONResponse({"error": {"code": code, "message": message}}, status)


async def answer(task: str, request, work) -> JSONResponse:
    if error := next(contract(f"{task}.request").iter_errors(request), None):
        return refusal(422, "BAD_REQUEST", f"The request does not follow the contract at {error.json_path}")
    began = time.perf_counter()
    try:
        reply: Reply = await work(request)
    except BadAnswer as problem:
        log.warning("ai.bad_answer task=%s problem=%s", task, problem)
        return refusal(502, "BAD_ANSWER", "The model did not answer in the agreed form")
    except openai.OpenAIError as problem:  # Only the kind is logged: the text can hold a user's message.
        log.warning("ai.unavailable task=%s problem=%s", task, type(problem).__name__)
        return refusal(503, "MODEL_UNAVAILABLE", "The local model did not answer")
    # Names, counts and times only: the request holds a user's message.
    log.info("ai.answered task=%s model=%r action=%s ms=%d tokens_in=%d tokens_out=%d", task, reply.model,
             reply.answer.get("action") or reply.answer.get("type") or "-", (time.perf_counter() - began) * 1000,
             reply.input_tokens, reply.output_tokens)
    return JSONResponse({
        "answer": reply.answer,
        "model": reply.model,
        "inputTokens": reply.input_tokens,
        "outputTokens": reply.output_tokens,
    })


@app.get("/health")
async def health():
    return {"status": "ok"}


@app.post("/v1/actions")
async def actions(request=Body()):
    return await answer("actions", request, read_message)


async def choose_menu(request: dict) -> Reply:
    """Asks for every day by name with its exact number of meals: offered less, a small model returns nothing."""
    number = {"type": "integer", "minimum": 1, "maximum": len(request["recipes"])}
    days = {f"day {n}": {"type": "array", "minItems": free, "maxItems": free, "items": number}
            for n, free in enumerate(request["places"], 1) if free}
    form = {"type": "object", "additionalProperties": False, "required": list(days), "properties": days}
    shown = {
        "recipes": {str(recipe["number"]): recipe["card"] for recipe in request["recipes"]},
        "meals needed": {f"day {n}": free for n, free in enumerate(request["places"], 1) if free},
        "wish": request["wish"],
    }
    every_day = [f"day {n}" for n, _ in enumerate(request["places"], 1)]
    return await ask("menus", shown, form, lambda chosen: {"days": [chosen.get(day, []) for day in every_day]})


@app.post("/v1/menus")
async def menus(request=Body()):
    return await answer("menus", request, choose_menu)


async def name_ingredient(request: dict) -> Reply:
    """Offers the names themselves, and no heading or tip for a line with an amount. Advice can only be a heading or a tip.
    A name that is only the start of a longer food in the line ("susu" in "susu kedelai") is left to the person."""
    line = request["line"]
    ids = {candidate["name"]: candidate["id"] for candidate in request["candidates"]}
    if facts.advice(line):
        types, offered = ["heading", "tip"], {}
    else:
        types = ["measured", "unspecified", "alternative"] + ([] if facts.has_amount(line) else ["heading", "tip"])
        offered = {name: id for name, id in ids.items() if not facts.names_more(line, name)}
    fields = {"type": {"enum": types}, "ingredient": {"enum": [*offered, "none"]}}
    form = {"type": "object", "additionalProperties": False, "required": list(fields), "properties": fields}
    shown = {"line": request["line"], "recipe": request["recipe"], "known ingredients": list(offered)}
    empty = {"amount": None, "unit": None, "preparation": None}  # The rules read these from the line.
    return await ask("ingredients", shown, form, lambda chosen: {
        "type": chosen["type"], "candidate": offered.get(chosen["ingredient"], "none"), **empty})


@app.post("/v1/ingredients")
async def ingredients(request=Body()):
    return await answer("ingredients", request, name_ingredient)
