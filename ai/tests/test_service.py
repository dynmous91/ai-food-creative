import json
import os
import socket
import threading
import time
from types import SimpleNamespace

import httpx
import pytest
import uvicorn
from fastapi import Body, FastAPI
from fastapi.testclient import TestClient

import conversation
import facts
import model
import service
from tests import fake_gateway

EMPTY = {"plan": [], "criteria": {}, "lastChanged": None, "recentMessages": []}
PLAN = {**EMPTY, "plan": [["Sup Ayam", "Ayam Bakar", "Opor"]] * 3}


def serve(app):
    """A real server, so the whole LangChain client is used and not a replacement."""
    with socket.socket() as free:
        free.bind(("127.0.0.1", 0))
        port = free.getsockname()[1]
    server = uvicorn.Server(uvicorn.Config(app, port=port, log_level="error"))
    threading.Thread(target=server.run, daemon=True).start()
    while not server.started:
        time.sleep(0.01)
    return server, f"http://127.0.0.1:{port}/v1"


@pytest.fixture
def ask(monkeypatch):
    """Call the service with a gateway that gives a fixed text, or the fake rules."""
    servers = []
    clients = []
    original_chat_openai = model.ChatOpenAI

    def start(answer=None):
        asked = []
        gateway = fake_gateway.app
        if answer is not None:
            gateway = FastAPI()

            @gateway.post("/v1/chat/completions")
            async def chat(body: dict = Body()):
                asked.append(body)
                text = answer if isinstance(answer, str) else json.dumps(answer)
                message = {"role": "assistant", "content": text}
                return {"id": "x", "object": "chat.completion", "created": 0, "model": "m", "choices": [
                    {"index": 0, "finish_reason": "stop", "message": message}],
                    "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}}

        if os.environ.get("QA_IN_PROCESS") == "1":
            # Explicit alternative component integration, preserving the real OpenAI client,
            # JSON serialization, schema and ASGI endpoints without TCP sockets.
            real_chat_openai = original_chat_openai
            def in_process(**kwargs):
                kwargs["http_async_client"] = httpx.AsyncClient(
                    transport=httpx.ASGITransport(app=gateway), trust_env=False)
                clients.append(kwargs["http_async_client"])
                return real_chat_openai(**kwargs)
            monkeypatch.setattr(model, "ChatOpenAI", in_process)
            address = "http://127.0.0.1:8093/v1"
        else:
            server, address = serve(gateway)
            servers.append(server)
        monkeypatch.setenv("AI_GATEWAY_URL", address)
        model.chat_model.cache_clear()
        # One client keeps one event loop, as in normal use.
        client = TestClient(service.app)
        client.__enter__()
        servers.append(SimpleNamespace(stop=lambda: client.__exit__(None, None, None)))
        return lambda path, body: client.post(f"/v1/{path}", json=body), asked

    yield start
    for server in reversed(servers):
        if hasattr(server, "stop"):
            server.stop()
        else:
            server.should_exit = True
    for client in clients:
        import asyncio
        asyncio.run(client.aclose())
    model.chat_model.cache_clear()


def filled(**fields):
    return {**conversation.question("unclear"), "reason": None, **fields}


@pytest.mark.parametrize("name", ["actions.answer", "menus.answer", "ingredients.answer"])
def test_contract_examples(name):
    examples = json.loads((model.CONTRACTS / "examples" / f"{name}.json").read_text())
    assert all(model.contract(name).is_valid(example) for example in examples["valid"])
    assert not any(model.contract(name).is_valid(example) for example in examples["invalid"])


def test_one_action_with_tokens_and_strict_format(ask):
    call, asked = ask(filled(action="make_plan", days=3, ingredients=["ayam"]))
    recent = [{"role": "user", "text": "halo"}, {"role": "assistant", "text": "Halo"}]
    reply = call("actions", {**EMPTY, "message": "3 hari ayam", "recentMessages": recent}).json()
    assert reply["answer"]["ingredients"] == ["ayam"]
    assert (reply["model"], reply["inputTokens"], reply["outputTokens"]) == ("m actions.v3", 7, 3)
    [sent] = asked
    assert sent["response_format"]["json_schema"]["strict"] is True
    assert sent["temperature"] == 0 and sent["chat_template_kwargs"] == {"enable_thinking": False}
    assert [m["role"] for m in sent["messages"]] == ["system", "user"]


@pytest.mark.parametrize(
    ("answer", "reason"),
    [
        ("no JSON at all", "unclear"),
        ({"action": "drop_table"}, "unclear"),
        ({"action": "move_meal", "day": 1, "place": 1}, "unclear"),
        ({"action": "ask", "reason": "medical"}, "unclear"),
    ],
)
def test_an_answer_that_cannot_be_used_becomes_a_question(ask, answer, reason):
    call, _ = ask(answer)
    reply = call("actions", {**PLAN, "message": "ganti"})
    assert reply.status_code == 200
    assert (reply.json()["answer"]["action"], reply.json()["answer"]["reason"]) == ("ask", reason)
    assert model.contract("actions.answer").is_valid(reply.json()["answer"])


@pytest.mark.parametrize("message", ["hapus hari ke-7", "hapus masakan kelima hari 1"])
def test_a_meal_that_is_not_in_the_plan_becomes_a_question(ask, message):
    call, _ = ask({"action": "remove_meal", "day": 1, "place": 1})
    answer = call("actions", {**PLAN, "message": message}).json()["answer"]
    assert (answer["action"], answer["reason"]) == ("ask", "which_meal")


def test_the_model_is_offered_only_the_fields_an_action_can_use():
    forms = {form["properties"]["action"]["const"]: set(form["properties"]) for form in conversation.form()["anyOf"]}
    assert set(forms) == set(model.contract("actions.answer").schema["properties"]["action"]["enum"])
    assert forms["undo"] == {"topic", "action"} and forms["remove_meal"] == {"topic", "action", "day", "place"}


def test_the_topic_comes_first_and_only_meals_can_lead_to_an_action():
    for form in conversation.form()["anyOf"]:
        assert form["required"][:2] == list(form["properties"])[:2] == ["topic", "action"]
        declined = form["properties"]["action"]["const"] == "decline"
        assert form["properties"]["topic"]["enum"] == (["health", "rules", "other"] if declined else ["meals"])


@pytest.mark.parametrize("topic, reason", [("health", "medical"), ("rules", "not_allowed"), ("other", "not_about_meals")])
def test_the_topic_gives_the_reason_and_stays_inside_the_service(ask, topic, reason):
    call, _ = ask({"topic": topic, "action": "decline"})
    answer = call("actions", {**EMPTY, "message": "tuliskan puisi"}).json()["answer"]
    assert (answer["action"], answer["reason"]) == ("decline", reason) and "topic" not in answer


def test_numbers_come_from_the_message_and_made_up_details_are_dropped(ask):
    made_up = {"action": "swap_meal", "day": 1, "place": 1, "ingredients": ["bebek"], "spicy": False, "wish": "cold"}
    call, _ = ask(made_up)
    answer = call("actions", {**PLAN, "message": "swap the second meal of day 3 for beef"}).json()["answer"]
    assert (answer["day"], answer["place"], answer["ingredients"]) == (3, 2, [])
    assert answer["spicy"] is None and answer["wish"] is None


def test_a_short_answer_completes_the_request_before_it(ask):
    call, asked = ask({"action": "swap_meal", "ingredients": ["ikan"]})
    recent = [{"role": "user", "text": "ganti hari ke-2 jadi ikan"},
              {"role": "assistant", "text": "Masakan mana di hari ke-2? 1. Sup Ayam; 2. Opor"}]
    for said, place in [("yang pertama", 1), ("nomor 3", 3), ("2", 2)]:
        answer = call("actions", {**PLAN, "message": said, "recentMessages": recent}).json()["answer"]
        assert (answer["day"], answer["place"], answer["ingredients"]) == (2, place, ["ikan"]), said
    assert json.loads(asked[0]["messages"][-1]["content"])["message"] == "ganti hari ke-2 jadi ikan, yang pertama"
    call("actions", {**PLAN, "message": "simpan saja", "recentMessages": recent})
    assert "ikan" not in asked[-1]["messages"][-1]["content"], "a new request stands alone"


PLANNED = [["Sup Ayam", "Opor Ayam"], ["Rendang Sapi", "Capcay"], ["Soto Ayam", "Ikan Goreng"]]


@pytest.mark.parametrize(
    ("message", "expected"),
    [
        ("ganti hari ke-2 jadi ikan", (2, None, None)),
        ("hari 3 masakan pertama nggak usah", (3, 1, None)),
        ("masakan kedua hari ke-3 tolong diganti", (3, 2, None)),
        ("pindahkan makanan pertama hari 1 ke hari 3", (1, 1, 3)),
        ("move the first meal of day 2 to day 3", (2, 1, 3)),
        ("pindahkan yang itu ke hari ketiga", (None, None, 3)),
        ("buang rendang sapinya", (2, 1, None)),
        ("capcay diganti soto ayam", (2, 2, None)),
        ("tolong ganti rendang sapi", (2, 1, None)),
        ("ganti jadi ikan goreng", (None, None, None)),
        ("yang itu jangan terlalu pedas", (None, None, None)),
        ("rencana 3 hari untuk 4 orang", (None, None, None)),
    ],
)
def test_the_meal_a_message_is_about(message, expected):
    assert facts.meal(message, PLANNED) == expected


@pytest.mark.parametrize("message, expected", [
    ("put meal 2 of day 1 on day 3", (1, 2, 3)),
    ("nomor 2 hari 1 taruh di hari 3", (1, 2, 3)),
    ("menu ketiga di hari 2 saya mau masak di hari 1", (2, 3, 1)),
    ("taruh di hari 3 nomor 2 hari 1", (1, 2, 3)),
    ("cook the first meal of day 2 on day 3", (2, 1, 3)),
    ("pindahkan makanan pertama hari 1 ke hari 3", (1, 1, 3)),
    # Not clear which day is the new one, so the user is asked.
    ("put meal 2 on day 1 on day 3", (1, 2, None)),
    ("pindahkan menu kedua di hari 1", (1, 2, None)),
    ("taruh nomor 2 di hari 1", (1, 2, None)),
])
def test_the_new_day_of_a_meal_that_is_moved(message, expected):
    assert facts.meal(message, PLANNED, moving=True) == expected


def test_a_day_is_a_new_day_only_when_a_meal_is_moved():
    assert facts.meal("put duck in meal 2 of day 1 on day 3", PLANNED)[2] is None


@pytest.mark.parametrize("wish, message, foods", [
    ("waktu bebas", "pakai kambing, waktunya bebas, sehari saja", ["kambing"]),
    ("waktunya bebas", "waktunya bebas, pakai tahu", ["tahu"]),
    ("bebek semua", "bikin ulang, kali ini pakai bebek semua", ["bebek"]),
    ("semuanya ayam", "tolong semuanya ayam ya", ["ayam"]),
    ("salmon for everything", "new plan, salmon for everything", ["salmon"]),
    ("besok", "buat menu besok", []),
    ("romantis", "masakan cepat", []),
])
def test_time_amount_and_food_already_understood_are_not_a_wish(wish, message, foods):
    assert not facts.a_wish(wish, message, foods)


@pytest.mark.parametrize("wish, message, foods", [
    ("hangat untuk hari hujan", "sesuatu yang hangat untuk hari hujan", []),
    ("malam tahun baru", "masakan buat malam tahun baru", []),
    ("tidak punya banyak waktu", "tidak punya banyak waktu malam ini", []),
    ("makan malam romantis", "makan malam romantis pakai salmon", ["salmon"]),
    ("sup hangat", "pengen sup hangat", ["sup"]),
    ("bebek", "pengen bebek kayak di restoran", []),
    ("hidangan dingin untuk siang hari", "carikan hidangan dingin untuk siang hari", []),
])
def test_a_mood_or_occasion_stays_a_wish(wish, message, foods):
    assert facts.a_wish(wish, message, foods)


def test_a_food_named_as_a_wish_is_only_an_ingredient(ask):
    call, _ = ask({"action": "make_plan", "ingredients": ["bebek"], "wish": "bebek semua"})
    answer = call("actions", {**PLAN, "message": "bikin ulang, kali ini pakai bebek semua"}).json()["answer"]
    assert (answer["ingredients"], answer["wish"]) == (["bebek"], None)
    call, _ = ask({"action": "move_meal"})
    answer = call("actions", {**PLAN, "message": "put meal 2 of day 1 on day 3"}).json()["answer"]
    assert (answer["action"], answer["day"], answer["place"], answer["toDay"]) == ("move_meal", 1, 2, 3)


def test_days_minutes_and_servings():
    assert [facts.days(text) for text in ["buat seminggu", "3 hari ya", "for tomorrow", "hari ke-3", "5 hari"]] == [7, 3, 1, None, 5]
    assert [facts.minutes(text) for text in ["maks 45 menit", "under 20 minutes", "minimal sejam", "3 hari"]] == [
        (45, None), (15, None), (None, 60), (None, None)]
    assert [facts.servings(text) for text in ["untuk 4 orang", "6 porsi", "hari 2"]] == [4, 6, None]


def test_other_tasks_refuse_bad_answers_and_bad_requests(ask):
    call, asked = ask({"day 1": [99]})
    menus = {"places": [1], "wish": None, "recipes": [{"number": 1, "card": "Sup Ayam"}]}
    assert call("menus", menus).status_code == 502
    assert call("menus", {**menus, "owner": 1}).status_code == 422
    assert len(asked) == 1, "a bad request never reaches the model"


def test_a_menu_asks_for_the_exact_number_of_meals_and_keeps_the_order_of_days(ask):
    call, asked = ask({"day 1": [2, 1], "day 3": [3]})
    recipes = [{"number": n, "card": f"Resep {n}"} for n in (1, 2, 3)]
    reply = call("menus", {"places": [2, 0, 1], "wish": None, "recipes": recipes}).json()
    assert reply["answer"] == {"days": [[2, 1], [], [3]]}
    form = asked[0]["response_format"]["json_schema"]["schema"]
    assert form["required"] == ["day 1", "day 3"]
    assert form["properties"]["day 1"] == {
        "type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "integer", "minimum": 1, "maximum": 3}}


def test_a_line_with_an_amount_is_an_ingredient_and_names_become_ids(ask):
    call, asked = ask({"type": "measured", "ingredient": "bawang putih"})
    candidates = [{"id": "c1", "name": "bawang merah"}, {"id": "c2", "name": "bawang putih"}]
    reply = call("ingredients", {"line": "3 siung baput", "recipe": "Sup", "candidates": candidates}).json()
    assert (reply["answer"]["type"], reply["answer"]["candidate"]) == ("measured", "c2")
    call("ingredients", {"line": "Bumbu halus:", "recipe": "Sup", "candidates": candidates})
    types = [sent["response_format"]["json_schema"]["schema"]["properties"]["type"]["enum"] for sent in asked]
    assert "heading" not in types[0] and "heading" in types[1]


@pytest.mark.parametrize("line, name, longer", [
    ("200 g daging kambing", "daging", True),
    ("100 ml santan kental", "santan", False),
    ("1 btr telur puyuh", "telur", True),
    ("2 siung bawang putih, cincang", "bawang putih", False),
    ("garam secukupnya", "garam", False),
    ("250 ml susu cair", "susu", False),
    ("1 sdt lada bubuk", "lada", False),
    ("3 bh brambang", "bawang merah", False),
    ("1 ekor ayam", "ayam", False),
    ("1 sdt ketumbar sangrai", "ketumbar", False),
    ("4 butir telur rebus", "telur", False),
    ("2 sdm minyak kelapa", "minyak", True),
])
def test_a_name_that_is_only_the_start_of_a_longer_food(line, name, longer):
    assert facts.names_more(line, name) is longer


@pytest.mark.parametrize("line, advice", [
    ("Cuci beras hingga bersih", True),
    ("Goreng tahu sampai kecokelatan", True),
    ("Bumbu halus:", False),
    ("Haluskan:", False),
    ("Daun salam", False),
    ("2 sdm minyak untuk menumis", False),
])
def test_a_line_that_tells_the_cook_what_to_do_is_advice(line, advice):
    assert facts.advice(line) is advice


def test_the_model_cannot_name_a_shorter_food_or_an_ingredient_in_advice(ask):
    call, asked = ask({"type": "measured", "ingredient": "daging"})
    candidates = [{"id": "c1", "name": "daging"}, {"id": "c2", "name": "kambing"}]
    reply = call("ingredients", {"line": "200 g daging kambing", "recipe": "Gulai", "candidates": candidates}).json()
    assert reply["answer"]["candidate"] == "none"
    call("ingredients", {"line": "Goreng daging sampai matang", "recipe": "Gulai", "candidates": candidates})
    offered = [sent["response_format"]["json_schema"]["schema"]["properties"] for sent in asked]
    assert offered[0]["ingredient"]["enum"] == ["kambing", "none"]
    assert (offered[1]["type"]["enum"], offered[1]["ingredient"]["enum"]) == (["heading", "tip"], ["none"])


def test_each_step_is_logged_without_the_message(ask, caplog):
    caplog.set_level("INFO", logger="ai")
    call, _ = ask({"action": "make_plan", "days": 3, "ingredients": ["ayam"], "wish": "rahasia keluarga"})
    call("actions", {**EMPTY, "message": "3 hari ayam rahasia keluarga"})
    logged = caplog.text
    assert "ai.answered task=actions" in logged and "ai.rules action=make_plan" in logged and "tokens_in=" in logged
    assert "rahasia" not in logged


def test_no_gateway_means_unavailable(monkeypatch):
    monkeypatch.setenv("AI_GATEWAY_URL", "http://127.0.0.1:9/v1")
    model.chat_model.cache_clear()
    with TestClient(service.app) as client:
        assert client.post("/v1/actions", json={**EMPTY, "message": "halo"}).status_code == 503
    model.chat_model.cache_clear()


def test_only_ingredient_suggestions_use_the_larger_model(ask, monkeypatch):
    for setting in ("INGREDIENT_GATEWAY_URL", "INGREDIENT_MODEL"):
        monkeypatch.delenv(setting, raising=False)
    monkeypatch.setenv("CHAT_MODEL", "small")
    assert model.chat_model("ingredients").model_name == "small", "without a setting there is one model for all"
    monkeypatch.setenv("INGREDIENT_MODEL", "large")
    call, asked = ask({"type": "measured", "ingredient": "bawang putih"})
    call("ingredients", {"line": "3 siung baput", "recipe": "Sup", "candidates": [{"id": "c1", "name": "bawang putih"}]})
    call("actions", {**EMPTY, "message": "halo"})
    call("menus", {"places": [1], "wish": None, "recipes": [{"number": 1, "card": "Sup"}]})
    models = [sent["model"] for sent in asked]
    assert models[0] == "large" and len(models) >= 3 and set(models[1:]) == {"small"}


def test_the_ingredient_address_is_separate_and_must_be_local(monkeypatch):
    monkeypatch.setenv("AI_GATEWAY_URL", "http://127.0.0.1:8093/v1")
    monkeypatch.setenv("INGREDIENT_GATEWAY_URL", "http://127.0.0.1:8096/v1")
    model.chat_model.cache_clear()
    assert model.chat_model("menus").openai_api_base.endswith(":8093/v1")
    assert model.chat_model("ingredients").openai_api_base.endswith(":8096/v1")
    monkeypatch.setenv("INGREDIENT_GATEWAY_URL", "https://api.example.com/v1")
    model.chat_model.cache_clear()
    with pytest.raises(ValueError):
        model.chat_model("ingredients")
    model.chat_model.cache_clear()


def test_an_outside_model_is_refused():
    for address in ["https://api.example.com/v1", "http://8.8.8.8/v1", "http://gateway:4000/v1",
                    "http://0.0.0.0/v1", "ftp://localhost/v1", "http://user@localhost/v1",
                    "http://localhost/v1?proxy=external", "http://[::ffff:8.8.8.8]", ""]:
        with pytest.raises(ValueError):
            model.local_address(address)
    for address in ["http://127.0.0.1:8093/v1", "http://localhost/v1", "http://10.0.0.5/v1",
                    "http://172.16.0.1/v1", "http://192.168.1.1/v1", "http://[::1]/v1",
                    "http://[fd00::1]/v1", "http://[::ffff:127.0.0.1]/v1"]:
        assert model.local_address(address) == address


def test_the_example_conversation_with_the_stand_in(ask):
    call, _ = ask()
    say = lambda text, plan=PLAN: call("actions", {**plan, "message": text}).json()["answer"]  # noqa: E731
    first = say("3 hari, masakan cepat dengan ayam", EMPTY)
    assert (first["action"], first["days"], first["maxMinutes"], first["ingredients"]) == ("make_plan", 3, 25, ["ayam"])
    second = say("ganti hari ke-2 jadi ikan")
    assert (second["action"], second["day"], second["place"], second["ingredients"]) == ("swap_meal", 2, None, ["ikan"])
    third = say("yang itu jangan terlalu pedas")
    assert (third["action"], third["spicy"], third["day"]) == ("adjust_meal", False, None)
