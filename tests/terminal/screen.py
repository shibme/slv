"""Puts the output of a program together to what a person sees in the terminal."""
from __future__ import annotations

import unicodedata


class Screen:
    def __init__(self, width: int, height: int) -> None:
        self.width = width
        self.height = height
        self.rows = [[" "] * width for _ in range(height)]
        self.row = 0
        self.col = 0

    def clear(self) -> None:
        self.rows = [[" "] * self.width for _ in range(self.height)]

    def text(self) -> str:
        return "\n".join("".join(row).rstrip() for row in self.rows)


def _width(ch: str) -> int:
    """How many columns it takes. Most emojis, flags, and the characters of some languages take two."""
    if unicodedata.category(ch) in ("Mn", "Me", "Cf"):
        return 0
    is_part_of_flag = "\U0001f1e6" <= ch <= "\U0001f1ff"
    return 2 if is_part_of_flag or unicodedata.east_asian_width(ch) in ("W", "F") else 1


def _put(screen: Screen, ch: str) -> None:
    width = _width(ch)
    row = screen.rows[screen.row]
    if not width:
        # It only changes the character before. This one makes an emoji of it, which takes two columns.
        if screen.col and ch == "\ufe0f" and row[screen.col - 1]:
            before = row[screen.col - 1]
            screen.col -= 1
            _take(screen, before + ch, 2)
        elif screen.col:
            row[screen.col - 1] += ch
        return
    # The cursor stays at the end of a full line until something else comes, so a new line after that is only one.
    if screen.col + width > screen.width:
        screen.col = 0
        screen.row = min(screen.row + 1, screen.height - 1)
    _take(screen, ch, width)


def _take(screen: Screen, text: str, width: int) -> None:
    """Puts a character at the cursor. Its second column is empty here."""
    row = screen.rows[screen.row]
    end = min(screen.col + width, screen.width)
    # Nothing is left of another character if this one takes half of it.
    if not row[screen.col]:
        row[screen.col - 1] = " "
    if end < screen.width and not row[end]:
        row[end] = " "
    row[screen.col : end] = [text, ""][: end - screen.col]
    screen.col = end


def _params(values: str) -> list[int]:
    if not values:
        return []
    out: list[int] = []
    for part in values.split(";"):
        try:
            out.append(int(part.replace("?", "").replace(">", "")) if part else 0)
        except ValueError:
            out.append(0)
    return out


def feed(screen: Screen, raw: bytes) -> None:
    text = raw.decode("utf-8", "replace")
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch == "\x1b":
            if i + 1 >= n:
                break
            nxt = text[i + 1]
            if nxt == "[":
                j = i + 2
                while j < n and not ("@" <= text[j] <= "~"):
                    j += 1
                if j >= n:
                    break
                params = _params(text[i + 2 : j])
                final = text[j]
                p = lambda idx, default=1: params[idx] if idx < len(params) and params[idx] else default
                if final in ("H", "f"):
                    screen.row = max(0, min(screen.height - 1, p(0) - 1))
                    screen.col = max(0, min(screen.width - 1, p(1) - 1))
                elif final == "A":
                    screen.row = max(0, screen.row - p(0))
                elif final == "B":
                    screen.row = min(screen.height - 1, screen.row + p(0))
                elif final == "C":
                    screen.col = min(screen.width - 1, screen.col + p(0))
                elif final == "D":
                    screen.col = max(0, screen.col - p(0))
                elif final == "G":
                    screen.col = max(0, min(screen.width - 1, p(0) - 1))
                elif final == "d":
                    screen.row = max(0, min(screen.height - 1, p(0) - 1))
                elif final == "J":
                    mode = params[0] if params else 0
                    if mode in (2, 3):
                        screen.clear()
                        if mode == 2:
                            screen.row = 0
                            screen.col = 0
                    else:
                        for c in range(screen.col, screen.width):
                            screen.rows[screen.row][c] = " "
                elif final == "K":
                    mode = params[0] if params else 0
                    if mode == 2:
                        start, end = 0, screen.width
                    elif mode == 1:
                        start, end = 0, screen.col + 1
                    else:
                        start, end = screen.col, screen.width
                    for c in range(start, min(end, screen.width)):
                        screen.rows[screen.row][c] = " "
                elif final == "X":
                    for c in range(screen.col, min(screen.col + p(0), screen.width)):
                        screen.rows[screen.row][c] = " "
                elif final in ("m", "h", "l", "r", "s", "u", "n", "c", "q", "t", "i", "g"):
                    pass
                i = j + 1
                continue
            if nxt == "]":
                # OSC sequence terminated by BEL or ST.
                j = i + 2
                while j < n:
                    if text[j] == "\x07":
                        j += 1
                        break
                    if text[j] == "\x1b" and j + 1 < n and text[j + 1] == "\\":
                        j += 2
                        break
                    j += 1
                i = j
                continue
            if nxt in "()":
                i += 3
                continue
            i += 2
            continue
        if ch == "\r":
            screen.col = 0
        elif ch == "\n":
            screen.row = min(screen.height - 1, screen.row + 1)
        elif ch == "\b":
            screen.col = max(0, screen.col - 1)
        elif ch == "\t":
            screen.col = min(screen.width - 1, (screen.col // 8 + 1) * 8)
        elif ord(ch) >= 32:
            _put(screen, ch)
        i += 1
