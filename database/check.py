"""Load synthetic data into a temporary PostgreSQL and measure the schema.

Needs Docker, the postgres:18 image and numpy. The database is deleted afterwards
and opens no network port. The vectors are random, so this measures the speed and
size of ranking, not its quality. Ingredient lines come from the expected answers,
so this does not test the ingredient parser.
"""

import csv
import hashlib
import io
import json
import subprocess
import sys
import time
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
DATA = ROOT / "synthetic" / "data"
NAME = "mealplan-schema-check"
MEMORY = "256m"
failures = []


def sql(text, data=None):
    command = ["docker", "exec", "-i", NAME, "psql", "-U", "postgres", "-qAt", "-v", "ON_ERROR_STOP=1"]
    if data is None:
        result = subprocess.run(command, input=text, capture_output=True, text=True)
    else:
        result = subprocess.run([*command, "-c", text], input=data, capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(result.stderr.strip())
    return result.stdout.strip()


def check(label, passed, detail=""):
    print(f"{'PASS' if passed else 'FAIL'}  {label}{'  ' + str(detail) if detail != '' else ''}")
    if not passed:
        failures.append(label)


def rejected(label, statement):
    try:
        sql(f"BEGIN; {statement}; ROLLBACK;")
        check(label, False, "the database accepted it")
    except RuntimeError as error:
        check(label, "violates" in str(error) or "duplicate" in str(error))


def copy(table, columns, rows):
    buffer = io.StringIO()
    writer = csv.writer(buffer, lineterminator="\n")
    writer.writerows([["\\N" if value is None else value for value in row] for row in rows])
    sql(f"COPY mealplan.{table} ({columns}) FROM STDIN (FORMAT csv, NULL '\\N')", buffer.getvalue())


def read_csv(path):
    csv.field_size_limit(10**9)
    with path.open(encoding="utf-8", newline="") as file:
        return list(csv.DictReader(file, delimiter=";"))


def short_hash(*parts):
    return "\\x" + hashlib.sha256("\x1f".join(map(str, parts)).encode()).hexdigest()[:32]


def timing(query):
    """Median of 20 executions inside one connection, in milliseconds."""
    explain = f"EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {query};\n"
    output = sql("SET search_path = mealplan;\n" + explain * 20)
    plans, decoder, rest = [], json.JSONDecoder(), output
    while rest:
        value, end = decoder.raw_decode(rest)
        plans.append(value[0])
        rest = rest[end:].lstrip()
    pages = plans[-1]["Plan"]["Shared Hit Blocks"] + plans[-1]["Plan"]["Shared Read Blocks"]
    return float(np.median([plan["Execution Time"] for plan in plans])), pages * 8


def load():
    summary = json.loads((DATA / "expected/summary.json").read_text())
    concepts = json.loads((DATA / "expected/concepts.json").read_text())
    expected = read_csv(DATA / "expected/recipes.csv")
    source = {row["id"]: row for row in read_csv(DATA / "source/recipes.csv")}
    lines = {}
    for line in read_csv(DATA / "expected/lines.csv"):
        lines.setdefault(line["recipe_id"], []).append(line)

    names = {}  # (kind, name) -> concept_id, in insertion order
    for kind, values in (("group", sorted({c["group"] for c in concepts.values()})),
                         ("category", sorted({c for r in expected for c in r["categories"].split("|")})),
                         ("ingredient", [*concepts, "garam", "merica"]),
                         ("product", ["product_1", "product_2", "product_3"])):
        for value in values:
            names[kind, value] = len(names) + 1
    copy("concept", "kind, name, parent_id, approved",
         [[kind, value, names["group", concepts[value]["group"]] if value in concepts else None, True]
          for kind, value in names])
    copy("concept_name", "name, concept_id, source, approved_by",
         [[name, names["ingredient", key], "client", "test"] for key, c in concepts.items() for name in c["names"]])
    sql("INSERT INTO mealplan.catalog_version VALUES (1, 'ready', 'rules-1')")

    recipes, details, line_rows, card_sizes, full_sizes = [], [], [], [], []
    for recipe in expected:
        row, own = source[recipe["recipe_id"]], lines.get(recipe["recipe_id"], [])
        used = {line["ingredient"] for line in own if line["ingredient"] in concepts}
        ids = {names["ingredient", key] for key in used} | {names["group", concepts[key]["group"]] for key in used}
        ids |= {names["category", category] for category in recipe["categories"].split("|")}
        card = f"{recipe['name']}; {recipe['main']}; {recipe['categories']}; {recipe['minutes'] or '?'} min"
        texts = [line["text"] for line in own]
        content = short_hash("rules-1", recipe["name"], row["recipe_time"], row["recipe_descr"],
                             row["recipe_portion"], row["steps_new"], *texts)
        text_hash = short_hash(recipe["name"], row["recipe_descr"], recipe["categories"], recipe["main"])
        recipes.append([recipe["recipe_id"], 1, recipe["minutes"] or None, int(recipe["servings"]) or None,
                        recipe["ready"], recipe["spicy"], names["ingredient", recipe["main"]],
                        "{" + ",".join(map(str, sorted(ids))) + "}", recipe["name"], card, content, text_hash])
        details.append([content, row["recipe_descr"], row["steps_new"], row["recipe_image"]])
        card_sizes.append(len(card))
        full_sizes.append(len(recipe["name"] + row["recipe_descr"] + row["steps_new"] + "\n".join(texts)))
        for number, line in enumerate(own, 1):
            kind = "product" if line["kind"] == "product" else "ingredient"
            top, _, under = line["amount"].partition("/")
            line_rows.append([content, number, line["kind"], names.get((kind, line["ingredient"])),
                              top or None, (under or 1) if top else None, line["unit"] or None, line["text"]])
    copy("recipe", "recipe_id, valid_from, minutes, servings, ready, spicy, main_concept, concepts, name, card, "
         "content_hash, text_hash", recipes)
    copy("recipe_detail", "content_hash, description, steps, image_url", details)
    copy("recipe_line", "content_hash, line_number, kind, concept_id, amount_top, amount_under, unit, original",
         line_rows)
    vectors = np.random.default_rng(1).normal(size=(len(recipes), 384)).astype(np.float32)
    vectors = (vectors / np.linalg.norm(vectors, axis=1, keepdims=True)).astype(np.float16)
    unique = {row[-1]: "\\x" + vector.tobytes().hex() for row, vector in zip(recipes, vectors)}
    copy("text_vector", "text_hash, model, vector", [[key, "test", value] for key, value in unique.items()])
    sql("INSERT INTO mealplan.active_catalog (version) VALUES (1); VACUUM ANALYZE;")
    return summary, expected, names, vectors, card_sizes, full_sizes


def apply_changes(summary):
    """Follow the sync rules: filter page views, ignore repeats, add rows only for real changes."""
    answers = summary["changes"]
    events = [json.loads(line) for line in (DATA / "source/changes.jsonl").read_text().splitlines()]
    seen, latest, views, repeats = set(), {}, 0, 0
    for event in events:
        if event["position"] in seen:
            repeats += 1
            continue
        seen.add(event["position"])
        if event["op"] == "update" and not set(event["row"]) - {"updated_at", "last_visited_at"}:
            views += 1
            continue
        if event["position"] > latest.get(event["id"], {"position": 0})["position"]:
            latest[event["id"]] = event
    removed = sorted(i for i, event in latest.items() if event["op"] == "delete")
    changed = sorted(i for i, event in latest.items() if event["op"] == "update")
    new_text = sorted(i for i in changed if "recipe_descr" in latest[i]["row"])
    check("page views are filtered out", views > 400, f"{views} of {len(events)} events")
    check("repeated events are ignored", repeats == answers["repeated_events"], repeats)
    check("real changes found", changed == answers["recipes_really_changed"], len(changed))
    check("removed recipes found", removed == answers["recipes_deleted"], len(removed))
    check("recipes needing a new vector", new_text == answers["recipes_needing_a_new_vector"], len(new_text))

    before = int(sql("SELECT count(*) FROM mealplan.recipe"))
    live_before = sql("SELECT count(*), md5(string_agg(r::text, '' ORDER BY recipe_id)) FROM mealplan.live_recipe r")
    touched, text_ids = ",".join(map(str, changed + removed)), ",".join(map(str, new_text))
    change = ",".join(map(str, changed))
    sql(f"""SET search_path = mealplan; BEGIN;
        INSERT INTO catalog_version VALUES (2, 'preparing', 'rules-1');
        CREATE TEMP TABLE next_row ON COMMIT DROP AS
            SELECT * FROM recipe WHERE valid_to IS NULL AND recipe_id IN ({change});
        UPDATE recipe SET valid_to = 2 WHERE valid_to IS NULL AND recipe_id IN ({touched});
        INSERT INTO recipe SELECT recipe_id, 2, NULL, minutes + 5, servings, ready, spicy, main_concept, concepts,
            name, card, decode(md5(content_hash::text || '2'), 'hex'),
            CASE WHEN recipe_id IN ({text_ids}) THEN decode(md5(text_hash::text || '2'), 'hex') ELSE text_hash END
            FROM next_row;
        COMMIT;""")
    check("a prepared version is invisible to users", live_before == sql(
        "SELECT count(*), md5(string_agg(r::text, '' ORDER BY recipe_id)) FROM mealplan.live_recipe r"))
    sql("UPDATE mealplan.catalog_version SET status = 'ready' WHERE version = 2;"
        "UPDATE mealplan.active_catalog SET version = 2, activated_at = now()")
    added = int(sql("SELECT count(*) FROM mealplan.recipe")) - before
    check("a new version stores only changed recipes", added == len(changed), f"{added} rows added")
    check("removed recipes are no longer offered",
          sql(f"SELECT count(*) FROM mealplan.live_recipe WHERE recipe_id IN ({','.join(map(str, removed))})") == "0")
    missing = sql("SELECT count(*) FROM mealplan.live_recipe r LEFT JOIN mealplan.text_vector v "
                  "ON v.text_hash = r.text_hash AND v.model = 'test' WHERE v.text_hash IS NULL")
    check("only recipes with new text need the AI model", int(missing) == len(new_text), missing)
    sql("UPDATE mealplan.active_catalog SET version = 1")
    check("rollback restores the earlier version exactly", live_before == sql(
        "SELECT count(*), md5(string_agg(r::text, '' ORDER BY recipe_id)) FROM mealplan.live_recipe r"))


def main():
    if not (DATA / "expected/summary.json").exists():
        sys.exit("Run synthetic/generate.py first.")
    subprocess.run(["docker", "run", "-d", "--rm", "--name", NAME, "--memory", MEMORY, "--network", "none",
                    "-e", "POSTGRES_HOST_AUTH_METHOD=trust", "postgres:18", "-c", "shared_buffers=32MB",
                    "-c", "max_connections=20", "-c", "work_mem=4MB", "-c", "jit=off"],
                   check=True, stdout=subprocess.DEVNULL)
    try:
        for _ in range(60):  # The image restarts once while setting up, so check the final server.
            ready = subprocess.run(["docker", "exec", NAME, "pg_isready", "-h", "127.0.0.1"], capture_output=True)
            if not ready.returncode:
                break
            time.sleep(0.5)
        sql((ROOT / "database/schema.sql").read_text())
        started = time.perf_counter()
        summary, expected, names, vectors, cards, full = load()
        print(f"loaded in {time.perf_counter() - started:.1f} s\n")

        check("recipe count", sql("SELECT count(*) FROM mealplan.live_recipe") == str(summary["recipes_eligible"]))
        check("ready recipes", sql("SELECT count(*) FROM mealplan.live_recipe WHERE ready")
              == str(summary["recipes_ready"]))
        fish = names["group", "fish"]
        search = (f"SELECT recipe_id, card FROM live_recipe WHERE ready AND minutes <= 45 "
                  f"AND NOT spicy AND concepts @> '{{{fish}}}'::smallint[]")
        found = set(sql(f"SET search_path = mealplan; {search.replace(', card', '')};").split())
        answer = {r["recipe_id"] for r in expected if r["ready"] == "1" and r["group"] == "fish"
                  and r["spicy"] == "0" and r["minutes"] and int(r["minutes"]) <= 45}
        check("search returns exactly the right recipes", found == answer, f"{len(found)} recipes")
        chilli = names["ingredient", "cabai"]
        check("untagged chilli recipes are treated as spicy", sql(
            f"SELECT count(*) FROM mealplan.live_recipe WHERE NOT spicy AND concepts @> '{{{chilli}}}'::smallint[]") == "0")
        rejected("a recipe cannot have two current rows", "INSERT INTO mealplan.recipe SELECT recipe_id, 1, NULL, "
                 "minutes, servings, ready, spicy, main_concept, concepts, name, card, content_hash, text_hash "
                 "FROM mealplan.recipe LIMIT 1")
        rejected("a conversation cannot grow without limit", "WITH p AS (INSERT INTO mealplan.proposal (owner_id, "
                 "start_date, days, catalog_version, criteria, meals) VALUES (gen_random_uuid(), '2026-02-01', 3, 1, "
                 "'{}', '[]') RETURNING proposal_id) INSERT INTO mealplan.conversation (proposal_id, messages) "
                 "SELECT proposal_id, '[1,2,3,4,5,6,7]' FROM p")
        meal = ("INSERT INTO mealplan.planned_meal (owner_id, planned_on, place, recipe_id, servings) "
                "SELECT '00000000-0000-0000-0000-000000000001', date '2026-02-01' + {day}, {place}, {recipe}, 4 "
                "FROM generate_series(1, {count}) n")
        five = meal.format(day=0, place="n", recipe="n", count=5)
        rejected("a sixth recipe on one date is refused", meal.format(day=0, place="n", recipe="n", count=6))
        rejected("the same recipe twice on one date is refused",
                 meal.format(day=0, place="n", recipe="1", count=2))
        sql(f"BEGIN; {five}; {meal.format(day=1, place='n', recipe='n', count=5)}; ROLLBACK;")
        check("the same recipes on another date are accepted", True)
        rejected("a run cannot be published if rows are unaccounted for", "INSERT INTO mealplan.pipeline_run "
                 "(kind, result, rows_read, rows_loaded) VALUES ('changes', 'published', 10, 9)")
        apply_changes(summary)

        milliseconds, kilobytes = timing(search)
        base = vectors.astype(np.float32)
        wish, times = base[0], []
        for _ in range(200):
            start = time.perf_counter()
            with np.errstate(all="ignore"):  # numpy on Apple chips gives false warnings here
                scores = base @ wish
            best = np.argsort(-scores)[:40]
            times.append((time.perf_counter() - start) * 1000)
        check("vector scores are correct", best[0] == 0 and np.allclose(scores, (base * wish).sum(axis=1), atol=1e-5))
        print(f"\nsearch, database time          {milliseconds:.2f} ms, reading {kilobytes} KB")
        print(f"ranking every recipe by vector {np.median(times):.2f} ms")
        print(f"vectors in memory              {base.nbytes / 1e6:.1f} MB")
        print(f"AI text per recipe, median     card {np.median(cards):.0f} characters, full recipe {np.median(full):.0f}")
        print("table sizes (with indexes)     " + ", ".join(sql(
            "SELECT relname || ' ' || pg_size_pretty(pg_total_relation_size(oid)) FROM pg_class "
            "WHERE relnamespace = 'mealplan'::regnamespace AND relkind = 'r' "
            "ORDER BY pg_total_relation_size(oid) DESC LIMIT 5").splitlines()))
        memory = subprocess.run(["docker", "stats", "--no-stream", "--format", "{{.MemUsage}}", NAME],
                                capture_output=True, text=True).stdout.strip()
        print(f"database memory                {memory}")
    finally:
        subprocess.run(["docker", "stop", NAME], stdout=subprocess.DEVNULL)
    if failures:
        sys.exit(f"\n{len(failures)} check(s) failed")
    print("\nall checks passed")


if __name__ == "__main__":
    main()
