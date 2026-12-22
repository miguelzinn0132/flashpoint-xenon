#!/usr/bin/env python3
"""Writes player/src/collections.txt: Flashpoint's curated playlists, as its launcher has them, with only their Flash
games, which the launcher finds by id. Playlists that are of other platforms, or of animations, are left out.
    tools/playlists.py"""
import io, json, os, re, sys, urllib.request, zipfile
from concurrent.futures import ThreadPoolExecutor

NEXUS = "https://nexus-dev.unstable.life/repository/stable/"
SEARCH = ("https://flashpointarchive.org/search?advanced=true&field=platforms&filter=exactWhitelist&value=Flash"
          "&field=library&filter=exactWhitelist&value=arcade")
# Java, Pico-8, Shockwave and animations, which Ruffle doesn't play; a playlist with almost no Flash games; and the
# empty one that is each player's own favorites, which the launcher keeps itself.
LEFT_OUT = {"java", "pico8", "shockwave", "animhalloffame", "firstgames", "favorites"}
FEWEST = 5
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "player", "src", "collections.txt")


def get(url):
    return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"}), timeout=60).read()


def flash(ids):
    found = set()
    for i in range(0, len(ids), 100):
        page = get(SEARCH + "".join("&field=id&filter=exactWhitelist&value=" + x for x in ids[i:i + 100]))
        found |= set(re.findall(r"view\?id=([0-9a-f-]{36})", page.decode("utf-8", "replace")))
    return found


def playlist(component):
    with zipfile.ZipFile(io.BytesIO(get(f"{NEXUS}playlist-{component}.zip"))) as z:
        name = next(n for n in z.namelist() if n.endswith(".json"))
        data = json.loads(z.read(name).decode("utf-8-sig"))
    ids = [g["gameId"] for g in data["games"]]
    keep = flash(ids)
    return data["title"], [i for i in ids if i in keep]


def main():
    listing = get(NEXUS + "components.xml").decode()
    components = re.findall(r'<component id="([^"]+)"[^>]*path="Data/Playlists"', listing)
    wanted = [c for c in components if c not in LEFT_OUT]
    with ThreadPoolExecutor(4) as pool:
        lists = list(pool.map(playlist, wanted))
    # By title, as Flashpoint's launcher has them: the Hall of Fame's starts with a space, which puts it first.
    lists = sorted((l for l in lists if len(l[1]) >= FEWEST), key=lambda l: l[0])
    text = "# Flashpoint's playlists, their Flash games only: written by tools/playlists.py.\n"
    for title, ids in lists:
        text += f"= {title.strip()}\n" + "".join(i + "\n" for i in ids)
        print(f"{len(ids):4}  {title.strip()}")
    with open(OUT, "w") as f:
        f.write(text)


if __name__ == "__main__":
    sys.exit(main())
