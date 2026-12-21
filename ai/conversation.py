"""Understanding one message: ask the model, correct the details, and turn anything unusable into a question.

Nothing is kept between messages. Rust sends what is needed and carries out the result.
"""

from dataclasses import replace
from functools import cache
from typing import TypedDict

from langgraph.graph import END, START, StateGraph

import facts
from model import BadAnswer, Reply, ask, as_schema, contract, log

CRITERIA = ("ingredients", "categories", "products", "nutrition", "maxMinutes", "minMinutes", "spicy", "wish")
# The fields each action can use. A small model fills in every field it is offered, so it is offered no others.
FIELDS = {
    "make_plan": ("days", *CRITERIA),
    "swap_meal": ("day", "place", *CRITERIA),
    "adjust_meal": ("day", "place", "nutrition", "maxMinutes", "minMinutes", "spicy"),
    "remove_meal": ("day", "place"),
    "move_meal": ("day", "place", "toDay"),
    "explain": ("day", "place"),
    "save_plan": (),
    "make_grocery_list": ("servings",),
    "undo": (),
    "ask": ("reason",),
    "decline": (),
}
# The model names the topic first. Asked only for an action, a small model makes a meal plan of a request for a poem.
TOPICS = {"health": "medical", "rules": "not_allowed", "other": "not_about_meals"}
NEEDS_A_MEAL = {"swap_meal", "adjust_meal", "remove_meal", "move_meal"}
# Always written, even if empty, so the model does not forget them.
ALWAYS = {"make_plan": ["ingredients"], "swap_meal": ["ingredients"], "ask": ["reason"]}


class State(TypedDict, total=False):
    request: dict
    reply: Reply
    problem: str | None


def complete(answer: dict) -> dict:
    """The full contract, with everything the model left out as empty."""
    fields = contract("actions.answer").schema["required"]
    topic = answer.get("topic")
    answer = {field: value for field, value in answer.items() if field != "topic"}
    if topic in TOPICS:
        answer["reason"] = TOPICS[topic]
    return {field: [] if field in ("ingredients", "categories", "products") else None for field in fields} | answer


def question(reason: str) -> dict:
    return complete({"action": "ask", "reason": reason})


@cache
def form() -> dict:
    """The contract as one small form for each action. Everything but the action may be left out."""
    fields = as_schema(contract("actions.answer").schema)["properties"]

    def wanted(field: str, action: str) -> dict:
        part = dict(fields[field])
        if field == "reason":
            return {"enum": ["unclear", "which_meal"]}
        if "enum" in part:
            return {"enum": [value for value in part["enum"] if value is not None]}
        if isinstance(part["type"], list):
            part["type"] = next(kind for kind in part["type"] if kind != "null")
        return part | ({"minItems": 1} if part["type"] == "array" and field not in ALWAYS.get(action, []) else {})

    return {"anyOf": [
        {
            "type": "object",
            "additionalProperties": False,
            "required": ["topic", "action", *ALWAYS.get(action, [])],
            "properties": {"topic": {"enum": [*TOPICS] if action == "decline" else ["meals"]}, "action": {"const": action}} | {field: wanted(field, action) for field in used},
        }
        for action, used in FIELDS.items()
    ]}


def shown(request: dict) -> dict:
    """What the model needs. The rules know the meal changed last, and a small model would only repeat it."""
    plan = {f"day {n}": {str(i): name for i, name in enumerate(day, 1)} for n, day in enumerate(request["plan"], 1)}
    return {"plan": plan or "no plan yet", "message": request["message"]}


async def understand(state: State) -> State:
    request = dict(state["request"])
    request["message"], text = facts.with_question(request["message"], request["recentMessages"], request["plan"])
    try:
        reply = await ask("actions", shown(request | {"message": text}), form(), complete)
        return {"request": request, "reply": reply, "problem": None}
    except BadAnswer:
        return {"reply": Reply({}, "", 0, 0), "problem": "unclear"}


def correct(state: State) -> State:
    """Numbers come from the message itself, and an ingredient counts only if the user wrote it."""
    if state["problem"]:
        return {}
    reply, request = state["reply"], state["request"]
    answer, used, message = dict(reply.answer), FIELDS[reply.answer["action"]], request["message"]
    if "day" in used:
        answer["day"], answer["place"], to_day = facts.meal(message, request["plan"], answer["action"] == "move_meal")
        if "toDay" in used:
            answer["toDay"] = to_day
    if "days" in used:
        days = facts.days(message)
        answer["days"] = days if days in (1, 3, 7) else answer["days"] if days else None
    if "maxMinutes" in used:
        longest, shortest = facts.minutes(message)
        if not (longest or shortest) and answer["maxMinutes"] == 25 and facts.about_speed(message):
            longest = 25
        answer["maxMinutes"], answer["minMinutes"] = longest, shortest
    if "servings" in used:
        servings = facts.servings(message)
        answer["servings"] = servings if servings and servings <= 100 else None
    wanted = facts.new_meal(message) if answer["action"] == "swap_meal" else message
    for field in ("ingredients", "categories", "products"):
        answer[field] = [name for name in answer[field] if facts.said(name, wanted)]
    if not facts.about_spice(message):
        answer["spicy"] = None
    foods = [*answer["ingredients"], *answer["categories"], *answer["products"]]
    if answer["wish"] and not facts.a_wish(answer["wish"], message, foods):
        answer["wish"] = None
    if not facts.about_nutrition(message):
        answer["nutrition"] = None
    changed = sorted(field for field in answer if answer[field] != reply.answer.get(field))
    log.info("ai.rules action=%s changed=%s", answer["action"], ",".join(changed) or "-")
    return {"reply": replace(reply, answer=answer)}


def check(state: State) -> State:
    """Finds answers that have the right form but cannot be carried out."""
    if state["problem"]:
        return {}
    answer, plan = state["reply"].answer, state["request"]["plan"]
    day, place = answer["day"], answer["place"]
    if answer["action"] == "ask":
        problem = answer["reason"] if answer["reason"] == "which_meal" else "unclear"
    elif answer["action"] == "move_meal" and answer["toDay"] is None:
        problem = "unclear"
    elif answer["action"] in NEEDS_A_MEAL and day and (day > len(plan) or (place or 0) > len(plan[day - 1])):
        problem = "which_meal"
    else:
        problem = None
    if problem:
        log.info("ai.ask_user action=%s problem=%s", answer["action"], problem)
    return {"problem": problem}


def ask_the_user(state: State) -> State:
    return {"reply": replace(state["reply"], answer=question(state["problem"]))}


def build():
    steps = StateGraph(State)
    steps.add_node("understand", understand)
    steps.add_node("correct", correct)
    steps.add_node("check", check)
    steps.add_node("ask_the_user", ask_the_user)
    steps.add_edge(START, "understand")
    steps.add_edge("understand", "correct")
    steps.add_edge("correct", "check")
    steps.add_conditional_edges("check", lambda state: "ask_the_user" if state["problem"] else END)
    steps.add_edge("ask_the_user", END)
    return steps.compile()


conversation = build()


async def read_message(request: dict) -> Reply:
    return (await conversation.ainvoke({"request": request}))["reply"]
