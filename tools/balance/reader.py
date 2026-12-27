"""Read the documented block-style subset of YAML 1.2 with no runtime packages."""

import json
import re

# Explicit strings are JSON-quoted. Identifiers use ASCII letters, digits and underscores.
NAME = r"[A-Za-z][A-Za-z0-9_]*"
KEY = re.compile(rf'({NAME}|"(?:{NAME}|[0-9]+)"):(?: +(.+))?')
PLAIN = re.compile(NAME)
RESERVED = {"false", "true", "null", "yes", "no", "on", "off", "nan", "infinity"}
DECODER = json.JSONDecoder()


def scalar(text):
    if PLAIN.fullmatch(text) and text.lower() not in RESERVED:
        return text
    if text in ("[]", "{}"):
        return json.loads(text)
    if text.startswith(("[", "{")):
        raise ValueError("use a block for a non-empty collection")
    try:
        value = json.loads(text)
    except ValueError as exc:
        raise ValueError("expected a name, quoted string, number, boolean or null") from exc
    if type(value) is float and not (-float("inf") < value < float("inf")):
        raise ValueError("expected a finite number")
    return value


def content(text):
    # A hash inside a quoted label is literal. Escapes use JSON syntax.
    pos = 0
    while pos < len(text):
        if text[pos] == '"':
            _, pos = DECODER.raw_decode(text, pos)
        elif text[pos] == "#" and (pos == 0 or text[pos - 1] == " "):
            return text[:pos].rstrip()
        else:
            pos += 1
    return text.rstrip()


def read(path):
    lines = path.read_text(encoding="utf-8").splitlines()
    if not lines or lines[0] != "---":
        raise ValueError(f"{path}:1: start the file with ---")

    # Expand '- key: value' to a list marker and the first mapping field.
    tokens = []
    for number, line in enumerate(lines[1:], 2):
        try:
            text = content(line)
            if not text:
                continue
            indent = len(text) - len(text.lstrip(" "))
            text = text[indent:]
            if indent % 2 or indent > 48 or "\t" in text:
                raise ValueError("indent with two spaces per level")
            if text == "-" or text.startswith("- "):
                tokens.append((indent, number, "-"))
                if text == "-":
                    continue
                text = text[2:]
                indent += 2
            tokens.append((indent, number, text))
        except ValueError as exc:
            raise ValueError(f"{path}:{number}: {exc}") from exc

    def fail(index, problem):
        line = tokens[min(index, len(tokens) - 1)][1] if tokens else 1
        raise ValueError(f"{path}:{line}: {problem}")

    def block(index, depth):
        if index >= len(tokens) or tokens[index][0] != depth:
            fail(index, "missing value or wrong indentation")
        sequence = tokens[index][2] == "-"
        result = [] if sequence else {}
        while index < len(tokens) and tokens[index][0] >= depth:
            indent, _, text = tokens[index]
            if indent != depth or sequence != (text == "-"):
                fail(index, "mixed list and mapping or wrong indentation")
            if sequence:
                value, index = block(index + 1, depth + 2)
                result.append(value)
                continue
            match = KEY.fullmatch(text)
            if not match:
                if result or depth == 0:
                    fail(index, "expected a mapping key")
                try:
                    return scalar(text), index + 1
                except ValueError as exc:
                    fail(index, exc)
            key, raw = match.groups()
            if key.lower() in RESERVED:
                fail(index, "quote reserved mapping keys")
            key = key.strip('"')
            if key in result:
                fail(index, f"duplicate key {key}")
            if raw is None:
                result[key], index = block(index + 1, depth + 2)
            else:
                try:
                    result[key] = scalar(raw)
                except ValueError as exc:
                    fail(index, exc)
                index += 1
        return result, index

    result, end = block(0, 0)
    if type(result) is not dict or end != len(tokens):
        fail(end, "expected a single document with a mapping at its root")
    return result
