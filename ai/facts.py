"""Exact details that can be read from a message without AI: days, meals, minutes and servings.

A small model often understands what the user wants and still gets a number wrong, or adds one.
So the model chooses the action, and these rules decide the numbers.
"""

import re

ORDER = {word: n for n, words in enumerate([
    ("pertama", "kesatu", "satu", "first", "one"), ("kedua", "dua", "second", "two"), ("ketiga", "tiga", "third", "three"),
    ("keempat", "empat", "fourth", "four"), ("kelima", "lima", "fifth", "five"),
    ("keenam", "enam", "sixth", "six"), ("ketujuh", "tujuh", "seventh", "seven"),
], 1) for word in words}
NUMBER = rf"(\d+|{'|'.join(ORDER)})"
ORDINAL = "|".join(word for word in ORDER if word.startswith("ke") or word.endswith(("th", "st", "nd", "ird")) or word == "pertama")
DAY = re.compile(rf"\b(?:hari|day)\s+(?:yang\s+)?(?:ke\s*)?{NUMBER}\b|\b({ORDINAL})\s+day\b")
TO_DAY = re.compile(rf"\b(?:ke|jadi|to|onto)\s+(?:hari|day)\s+(?:yang\s+)?(?:ke\s*)?{NUMBER}\b")
# "put meal 2 of day 1 on day 3", "nomor 2 hari 1 taruh di hari 3". "pindahkan menu di hari 1" names the old day, so
# only words for putting or cooking count.
PUT = re.compile(r"\b(?:put|place|cook|serve|eat|have|taruh|letakkan|masak|makan|sajikan)\b")
AT_DAY = re.compile(rf"\b(?:di|on|for|untuk|buat)\s+(?:hari|day)\s+(?:yang\s+)?(?:ke\s*)?{NUMBER}\b")
PLACE = re.compile(
    rf"\b(?:masakan|makanan|menu|resep|hidangan|nomor|no|meal|dish|recipe|number)\s+(?:yang\s+)?(?:ke\s*)?{NUMBER}\b"
    rf"|\b({ORDINAL})\b|^\s*(\d)\s*$"
)
AMOUNT = re.compile(rf"\b{NUMBER}\s+(?:hari|days?|minggu|weeks?|menit|minutes?|jam|hours?|orang|porsi|people|servings?)\b")
SERVINGS = re.compile(rf"\b{NUMBER}\s+(?:orang|porsi|people|persons?|servings?)\b|\b(?:for|untuk|buat)\s+{NUMBER}\s*$")
# What follows these words is the new meal, not the one to change.
NEW_MEAL = re.compile(r"\b(?:jadi|menjadi|dengan|pakai|with|for|to|into)\b")
NOT_FOOD = {"masakan", "makanan", "makan", "menu", "resep", "hidangan", "sarapan", "sahur", "food", "meal", "dish", "dinner"}
# Words about time and amount. The rules read those themselves, so alone they are no mood or occasion.
NOT_A_WISH = NOT_FOOD | {"waktu", "bebas", "semua", "seluruh", "saja", "hari", "sehari", "besok", "malam", "siang", "pagi",
                         "today", "tomorrow", "tonight", "everything", "every", "only", "with", "pakai", "untuk", "buat"}
ENDINGS = re.compile(r"(?:nya|ku|mu|lah|kah)$")


def plain(text: str) -> str:
    return " ".join(re.sub(r"[^\w]+", " ", text.lower()).split())


def words(text: str) -> set[str]:
    found = plain(text).split()
    return {*found, *(ENDINGS.sub("", word) for word in found)}


def number(match: re.Match | None) -> int | None:
    if not match:
        return None
    found = next(part for part in match.groups() if part)
    return int(found) if found.isdigit() else ORDER[found]


def has_amount(line: str) -> bool:
    return bool(re.match(r"\s*[\d½¼¾⅓⅔]", line) or re.search(r"\bsecukupnya\b", line.lower()))


# Words after a known name that make it another food, because they name where it comes from: "susu kedelai" is not
# "susu", "telur puyuh" is not "telur". Preparation words ("cincang", "sangrai") never do, so they are not listed.
OTHER_SOURCE = {
    "kedelai", "almond", "oat", "kambing", "domba", "bebek", "puyuh", "kelapa", "beras", "ketan", "tapioka", "sagu",
    "jagung", "kacang", "wijen", "ikan", "tiram", "udang", "soy", "goat", "duck", "coconut", "rice",
}
# A line that starts by telling the cook what to do is advice, not an ingredient: "Aduk sampai rata".
DOES = re.compile(
    r"\s*(?:aduk|rendam|cuci|tumis|goreng|rebus|kukus|masak|panaskan|sajikan|campur|campurkan|haluskan|tambahkan|"
    r"masukkan|angkat|tiriskan|diamkan|simpan|bakar|panggang|lumuri|kocok|saring|tuang|tuangkan|sisihkan|biarkan)\b",
    re.IGNORECASE,
)


def advice(line: str) -> bool:
    return not has_amount(line) and bool(DOES.match(line)) and not line.rstrip().endswith(":")


def names_more(line: str, name: str) -> bool:
    """The line names a longer food that starts with the known name, such as "susu kedelai" for "susu"."""
    text, known = plain(line), plain(name)
    found = re.search(rf"(?:^| ){re.escape(known)}(?: (\w+))?", text)
    return bool(found and found.group(1) in OTHER_SOURCE)


def days(message: str) -> int | None:
    text = plain(message)
    if re.search(r"\b(?:seminggu|sepekan|(?:satu|1) minggu|(?:a|one|1) week)\b", text):
        return 7
    if found := re.search(rf"\b{NUMBER}\s+(?:hari|days?)\b", text):
        return number(found)
    return 1 if re.search(r"\b(?:besok|hari ini|malam ini|nanti malam|sehari|tomorrow|today|tonight)\b", text) else None


def minutes(message: str) -> tuple[int | None, int | None]:
    """The longest and the shortest cooking time, as one of the choices on the page."""
    text = plain(message)
    hour = re.search(r"\b(?:sejam|satu jam|1 jam|(?:an|one|1) hour|60 (?:menit|minutes?))\b", text)
    if hour and re.search(r"\b(?:minimal|paling cepat|lebih dari|di atas|at least|more than|over)\b", text):
        return None, 60
    found = re.search(r"\b(\d+)\s+(?:menit|minutes?|mins?)\b", text)
    asked = int(found[1]) if found else 0
    return (max((choice for choice in (15, 25, 45) if choice <= asked), default=None), None)


def servings(message: str) -> int | None:
    return number(SERVINGS.search(plain(message)))


def new_day(text: str) -> re.Match | None:
    """The day a meal is put on, when the message names two days and only one of them can be the new one."""
    put = PUT.search(text)
    if not put or len(DAY.findall(text)) != 2:
        return None
    found = list(AT_DAY.finditer(text, put.end()))
    return found[0] if len(found) == 1 else None


def meal(message: str, plan: list[list[str]], moving: bool = False) -> tuple[int | None, int | None, int | None]:
    """The day and place of the meal a message is about, and the day to move it to."""
    text = plain(message)
    target = TO_DAY.search(text) or (new_day(text) if moving else None)
    to_day = number(target)
    rest = TO_DAY.sub(" ", text)
    if target and target.re is AT_DAY:
        rest = text[:target.start()] + text[target.end():]
    day = number(DAY.search(rest))
    place = number(PLACE.search(AMOUNT.sub(" ", DAY.sub(" ", rest))))
    if place is None:
        before = NEW_MEAL.split(text, maxsplit=1)[0]
        # "capcay diganti soto" is about the capcay, and "tolong ganti opor ayam" about the opor.
        for part in (re.split(r"\b(?:di)?ganti\b", before)[0], before):
            named = [(d, p) for d, names in enumerate(plan, 1) for p, name in enumerate(names, 1)
                     if words(name) <= words(part) and day in (None, d)]
            if len(named) == 1:
                [(day, place)] = named
                break
    return day, place, to_day


FILLER = {"yang", "itu", "ini", "saja", "aja", "ya", "dong", "deh", "nomor", "no", "di", "untuk", "the", "one", "on", "of",
          "number", "please"} | NOT_FOOD


def with_question(message: str, recent: list[dict], plan: list[list[str]]) -> tuple[str, str]:
    """Joins a short answer such as "yang pertama" to the request that it completes.

    Returns the text for these rules and the text for the model. The rules use the first day and place they find,
    so there the answer comes first; the model reads both in the order they were written.
    """
    if len(recent) < 2 or recent[-1]["role"] != "assistant" or "?" not in recent[-1]["text"] or recent[-2]["role"] != "user":
        return message, message
    day, place, _ = meal(message, plan)
    rest = set(plain(PLACE.sub(" ", DAY.sub(" ", plain(message)))).split())
    if day and place and day <= len(plan) and place <= len(plan[day - 1]):
        rest -= words(plan[day - 1][place - 1])
    if not (day or place) or rest - FILLER:
        return message, message
    if message.strip().isdigit():
        message = f"nomor {message.strip()}"
    request = recent[-2]["text"]
    return f"{message}, {request}", f"{request}, {message}"


def said(name: str, message: str) -> bool:
    """Whether the user really wrote this food or kind of dish."""
    return bool(plain(name)) and plain(name) not in NOT_FOOD and set(plain(name).split()) <= words(message)


def new_meal(message: str) -> str:
    """The part of a swap that describes the new meal: "ganti opor ayam jadi ikan" asks for fish, not chicken."""
    return re.split(r"\b(?:di)?ganti\b|" + NEW_MEAL.pattern, plain(message), maxsplit=1)[-1]


def about_spice(message: str) -> bool:
    return bool(re.search(r"pedas|cabai|cabe|sambal|rawit|spic|chil|\bhot\b", plain(message)))


def about_speed(message: str) -> bool:
    return bool(re.search(r"cepat|kilat|singkat|praktis|sibuk|buru|\blama\b|quick|fast|busy", plain(message)))


def a_wish(wish: str, message: str, understood: list[str]) -> bool:
    """Whether this is a mood or occasion from the message, and not a made-up one or the message itself.

    `understood` are the foods and kinds of dish already taken from the message.
    """
    known = NOT_A_WISH | {word for name in understood for word in plain(name).split()}
    own = {word for word in plain(wish).split() if len(word) > 3 and not {word, ENDINGS.sub("", word)} & known}
    return bool(own & words(message)) and plain(wish) != plain(message)


def about_nutrition(message: str) -> bool:
    return bool(re.search(r"protein|serat|lemak|fib(?:er|re)|\bfat\b|diet", plain(message)))
