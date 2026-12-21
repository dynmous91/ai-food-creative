"""Print SQL that fills the practice MySQL with the invented recipes. Standard library only.

  python3 synthetic/load_practice_mysql.py | docker compose --profile practice exec -T mysql mysql -uroot -pdev mobile
  python3 synthetic/load_practice_mysql.py --changes | ...   replays the invented changes: edits, deletions, page views

The table layout is an assumption: the client has not yet shown the real tables. The names match
app/src/pipeline/mysql.rs, so both change together.
"""

import argparse
import csv
import json
import sys
from pathlib import Path

SOURCE = Path(__file__).parent / "data/source"
NUMBERS = {"id", "user_id", "recipe_time", "recipe_portion"}
FLAGS = {"is_approved", "is_publish"}
TIMES = {"created_at", "updated_at", "last_visited_at", "deleted_at"}
READ = ("id, slug, recipe_name, recipe_descr, recipe_time, recipe_portion, recipe_image, steps_new, steps, "
        "ingredients_new, ingredients, is_approved, is_publish, deleted_at")


def sql(value):
    if value is None or value == "":
        return "NULL"
    if isinstance(value, int):
        return str(value)
    return "'" + value.replace("\\", "\\\\").replace("'", "''") + "'"


def rows(name):
    with (SOURCE / name).open(encoding="utf-8", newline="") as file:
        yield from csv.reader(file, delimiter=";")


def insert(table, columns, values):
    values = list(values)
    for start in range(0, len(values), 200):
        part = ",\n".join("(" + ", ".join(map(sql, row)) + ")" for row in values[start:start + 200])
        print(f"INSERT INTO {table} ({', '.join(columns)}) VALUES\n{part};")


def column_type(name):
    if name == "id":
        return "int NOT NULL PRIMARY KEY"
    if name in NUMBERS:
        return "int"
    if name in FLAGS:
        return "tinyint"
    return "datetime(3)" if name in TIMES else "mediumtext"


def load():
    header, *recipes = rows("recipes.csv")
    print("SET NAMES utf8mb4;")
    for table in ["category_recipe", "product_recipe", "categories", "products", "recipes"]:
        print(f"DROP TABLE IF EXISTS {table};")
    print(f"CREATE TABLE recipes ({', '.join(f'{name} {column_type(name)}' for name in header)});")
    print("CREATE TABLE categories (id int PRIMARY KEY, category_name varchar(200), deleted_at datetime(3));")
    print("CREATE TABLE category_recipe (id int AUTO_INCREMENT PRIMARY KEY, category_id int, recipe_id int);")
    print("CREATE TABLE products (id int PRIMARY KEY, name varchar(200), is_active tinyint, deleted_at datetime(3));")
    print("CREATE TABLE product_recipe (id int AUTO_INCREMENT PRIMARY KEY, product_id int, recipe_id int);")
    insert("recipes", header, recipes)

    slug = header.index("slug")
    by_slug = {row[slug]: row[0] for row in recipes}
    _, *links = rows("categories.csv")
    insert("categories", ["id", "category_name"], sorted({(row[0], row[2]) for row in links}))
    insert("category_recipe", ["category_id", "recipe_id"], [(row[0], by_slug[row[-1]]) for row in links if row[-1] in by_slug])
    head, *links = rows("recipes_products.csv")
    at = head.index
    insert("products", ["id", "name", "is_active"], sorted({(row[0], row[1], row[at("is_active")]) for row in links}))
    insert("product_recipe", ["product_id", "recipe_id"], [(row[0], row[at("recipe_id")]) for row in links])

    # The account may read only the columns that are used, and may follow the change log.
    print("CREATE USER IF NOT EXISTS mealplan_reader IDENTIFIED BY 'dev';")
    print("GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO mealplan_reader;")
    print(f"GRANT SELECT ({READ}) ON mobile.recipes TO mealplan_reader;")
    for table in ["categories", "category_recipe", "products", "product_recipe"]:
        print(f"GRANT SELECT ON mobile.{table} TO mealplan_reader;")


def change():
    print("SET NAMES utf8mb4;")
    for line in (SOURCE / "changes.jsonl").open(encoding="utf-8"):
        event = json.loads(line)
        if event["op"] == "delete":
            print(f"DELETE FROM recipes WHERE id = {event['id']};")
        else:
            fields = ", ".join(f"{name} = {sql(value)}" for name, value in event["row"].items())
            print(f"UPDATE recipes SET {fields} WHERE id = {event['id']};")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--changes", action="store_true", help="print the changes instead of the first load")
    change() if parser.parse_args().changes else load()
    sys.stdout.flush()
