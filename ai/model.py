"""One question to the local model, with an answer that must follow a contract."""

import ipaddress
import json
import logging
import os
import time
from dataclasses import dataclass
from functools import cache
from pathlib import Path
from urllib.parse import urlsplit

# LangChain's online logging must stay off, whatever the environment says.
os.environ["LANGSMITH_TRACING"] = os.environ["LANGCHAIN_TRACING_V2"] = "false"

import httpx  # noqa: E402
from jsonschema import Draft202012Validator  # noqa: E402
from langchain_openai import ChatOpenAI  # noqa: E402

HERE = Path(__file__).parent
CONTRACTS = Path(os.environ.get("CONTRACTS_DIR") or HERE.parent / "contracts/ai")
# Changing a prompt means adding a file and changing its number here, so results stay comparable.
# One logger for the service: a time, a level and an event with its fields. Never what a user wrote.
log = logging.getLogger("ai")
if not log.handlers:
    _lines = logging.StreamHandler()
    _form = logging.Formatter("%(asctime)s.%(msecs)03dZ %(levelname)s %(message)s", "%Y-%m-%dT%H:%M:%S")
    _form.converter = time.gmtime  # UTC, as the Rust service writes it, so the lines of both line up.
    _lines.setFormatter(_form)
    log.addHandler(_lines)
    log.setLevel(os.environ.get("LOG_LEVEL", "INFO").upper())

PROMPTS = {"actions": "v3", "menus": "v2", "ingredients": "v2"}
LONGEST_ANSWER = {"actions": 300, "menus": 200, "ingredients": 120}


class BadAnswer(Exception):
    """The model answered, but not in the agreed form."""


@dataclass(frozen=True)
class Reply:
    answer: dict
    model: str
    input_tokens: int
    output_tokens: int


@cache
def contract(name: str) -> Draft202012Validator:
    return Draft202012Validator(json.loads((CONTRACTS / f"{name}.json").read_text()))


@cache
def instructions(task: str) -> str:
    return (HERE / "prompts" / f"{task}.{PROMPTS[task]}.md").read_text()


def local_address(address: str) -> str:
    """Allow only explicit loopback/private IPs, not externally resolvable names."""
    url = urlsplit(address)
    host = url.hostname or ""
    try:
        ip = ipaddress.ip_address(host)
        if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped:
            ip = ip.ipv4_mapped
        networks = (
            "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7",
        )
        local = ip.is_loopback or any(ip in ipaddress.ip_network(net) for net in networks)
    except ValueError:
        local = host == "localhost"
    if not (local and url.scheme in ("http", "https") and url.username is None
            and url.password is None and not url.query and not url.fragment):
        raise ValueError("AI_GATEWAY_URL must use HTTP(S) on an explicit loopback or private IP address")
    return address


@cache
def chat_model(task: str = "actions") -> ChatOpenAI:
    """Ingredient suggestions run in the background, so they can use a larger, slower model of their own."""
    address = os.environ.get("AI_GATEWAY_URL") or "http://127.0.0.1:8093/v1"
    name = os.environ.get("CHAT_MODEL") or "qwen3.5-2b"
    if task == "ingredients":
        address = os.environ.get("INGREDIENT_GATEWAY_URL") or address
        name = os.environ.get("INGREDIENT_MODEL") or name
    seconds = float(os.environ.get("AI_MODEL_SECONDS", "30"))
    return ChatOpenAI(
        base_url=local_address(address),
        api_key=os.environ.get("AI_GATEWAY_KEY", "local"),
        model=name,
        temperature=0,
        timeout=seconds,
        max_retries=0,  # The Rust service has a time limit and a fallback.
        http_async_client=httpx.AsyncClient(trust_env=False, timeout=seconds),
        extra_body={"chat_template_kwargs": {"enable_thinking": False}},
    )


def as_schema(value):
    """The contract without notes for people, which would cost tokens or confuse a gateway."""
    if isinstance(value, dict):
        return {
            key: as_schema(part)
            for key, part in value.items()
            if not (key in ("$schema", "title", "description") and isinstance(part, str))
        }
    return [as_schema(part) for part in value] if isinstance(value, list) else value


async def ask(task: str, request: dict, form: dict | None = None, complete=dict) -> Reply:
    """`form` replaces the contract as the form the model fills in; `complete` turns its answer into the contract's."""
    checker = contract(f"{task}.answer")
    form = {"name": task, "strict": True, "schema": form or as_schema(checker.schema)}
    model = chat_model(task).bind(
        response_format={"type": "json_schema", "json_schema": form}, max_tokens=LONGEST_ANSWER[task]
    )
    message = await model.ainvoke([
        ("system", instructions(task)),
        ("user", json.dumps(request, ensure_ascii=False)),
    ])
    try:
        answer = complete(json.loads(message.text))
    except (ValueError, TypeError, AttributeError, KeyError):
        raise BadAnswer("not JSON") from None
    if error := next(checker.iter_errors(answer), None):
        raise BadAnswer(f"does not follow the contract at {error.json_path}")
    usage = message.usage_metadata or {}
    return Reply(
        answer,
        f"{message.response_metadata.get('model_name') or chat_model(task).model_name} {task}.{PROMPTS[task]}",
        usage.get("input_tokens", 0),
        usage.get("output_tokens", 0),
    )
