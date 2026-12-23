#!/usr/bin/env python3
"""Contact sheets of the pictures that mobile/ios/walks.sh leaves (needs Pillow).

usage: dev/ios_sheet.py DIR

Every folder below DIR that holds PNGs becomes one DIR/sheet-<folder>.png: each picture scaled to
400 points width, four in a row, by name, the name under it. PNGs in DIR itself become
DIR/sheet.png. Sheets of an earlier run are replaced. Prints the path of each sheet; a picture
that cannot be read leaves an empty place with its name and makes the exit code 1.
"""

import os
import sys

from PIL import Image, ImageDraw, ImageFont

WIDTH = 400
COLUMNS = 4
GAP = 24
LINE = 24
BACKGROUND = (128, 128, 128)  # both the light and the dark pictures stand out
FONT = ImageFont.load_default(18)


def wrap(name):
    """The lines of a name; cut anywhere, since a file's name has no blanks."""
    lines, line = [], ""
    for letter in name:
        if line and FONT.getlength(line + letter) > WIDTH:
            lines.append(line)
            line = ""
        line += letter
    return lines + [line]


def load(path):
    """The scaled picture, or None when the file is damaged (a walk killed while it wrote)."""
    try:
        with Image.open(path) as picture:
            picture = picture.convert("RGB")
            height = max(1, round(picture.height * WIDTH / picture.width))
            return picture.resize((WIDTH, height), Image.Resampling.LANCZOS)
    except (OSError, SyntaxError, ValueError) as error:
        print(f"ios_sheet.py: {path}: {error}", file=sys.stderr)
        return None


def sheet(folder, names, target):
    """Writes one sheet; returns how many pictures could not be read."""
    cells = [(load(os.path.join(folder, name)), wrap(name[: -len(".png")])) for name in names]
    rows = [cells[at : at + COLUMNS] for at in range(0, len(cells), COLUMNS)]
    heights = [
        (max(picture.height if picture else WIDTH // 2 for picture, _ in row), max(len(text) for _, text in row))
        for row in rows
    ]
    columns = min(COLUMNS, len(cells))
    size = (
        GAP + columns * (WIDTH + GAP),
        GAP + sum(height + lines * LINE + GAP for height, lines in heights),
    )
    image = Image.new("RGB", size, BACKGROUND)
    draw = ImageDraw.Draw(image)
    y = GAP
    for row, (height, lines) in zip(rows, heights):
        for column, (picture, text) in enumerate(row):
            x = GAP + column * (WIDTH + GAP)
            if picture:
                image.paste(picture, (x, y))
            else:
                draw.rectangle((x, y, x + WIDTH - 1, y + WIDTH // 2 - 1), outline=(255, 0, 0), width=3)
            # Directly under its own picture, also beside a taller one.
            below = y + (picture.height if picture else WIDTH // 2)
            for number, line in enumerate(text):
                draw.text((x, below + number * LINE + 2), line, font=FONT, fill=(255, 255, 255))
        y += height + lines * LINE + GAP
    image.save(target)
    print(target)
    return sum(1 for picture, _ in cells if picture is None)


def main():
    if len(sys.argv) != 2 or not os.path.isdir(sys.argv[1]):
        sys.exit(__doc__.split("\n\n")[1])
    top = os.path.abspath(sys.argv[1])
    unreadable = found = 0
    for folder, folders, files in os.walk(top):
        folders.sort()
        part = "" if folder == top else os.path.relpath(folder, top).replace(os.sep, "-")
        # By the name without ".png": "03-form" stands before "03-form-end".
        names = sorted((name for name in files if name.lower().endswith(".png")), key=lambda name: name[:-4])
        if not part:
            names = [name for name in names if not name.startswith(("sheet-", "sheet."))]
        if names:
            found += len(names)
            target = os.path.join(top, f"sheet-{part}.png" if part else "sheet.png")
            unreadable += sheet(folder, names, target)
    if not found:
        sys.exit(f"ios_sheet.py: no PNG below {top}")
    sys.exit(1 if unreadable else 0)


main()
