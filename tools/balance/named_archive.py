"""Content-addressed YML snapshots with stable numeric keys and readable aliases."""

import json

from history import block, runtime_records, version
from reader import read
from validate import fields, integer


def publish(root, domain, current, groups, aliases):
    """Groups map each numeric table to its corresponding dictionary under ids."""
    folder = root / "history" / domain
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / (version(current) + ".yml")
    if not path.exists():
        data = {"ids": {}, **current} if groups else current
        for group, dictionary in groups.items():
            names = {name: i for name, i in aliases[dictionary].items() if str(i) in current[group]}
            if (
                len(names) != len(current[group])
                or {str(i) for i in names.values()} != current[group].keys()
            ):
                raise ValueError(f"{domain}: missing {group} aliases")
            data["ids"][dictionary] = names
            data[group] = {name: current[group][str(i)] for name, i in names.items()}
        with path.open("x", encoding="utf-8") as file:
            print(
                "---",
                "# Generated settlement terms. Never edit a published archive.",
                *block(data),
                sep="\n",
                file=file,
            )
    return path


def archived(root, domain, groups, validate):
    for path in sorted((root / "history" / domain).glob("*.y*ml")):
        row = read(path)
        if groups:
            aliases = row.pop("ids", None)
            fields(aliases, " ".join(groups.values()), str(path))
        for group, dictionary in groups.items():
            names = aliases[dictionary]
            if not isinstance(names, dict) or not names or not isinstance(row.get(group), dict):
                raise ValueError(f"{path}: missing {group} IDs")
            for name, i in names.items():
                integer(i, name, 1)
            if set(names) != set(row[group]) or len(set(names.values())) != len(names):
                raise ValueError(f"{path}: invalid {group} IDs")
            row[group] = {str(i): row[group][name] for name, i in names.items()}
        if path.suffix != ".yml" or version(row) != path.stem:
            raise ValueError(f"{path}: changed published {domain} terms")
        try:
            validate(row)
        except ValueError as exc:
            raise ValueError(f"{path}: {exc}") from exc
        yield path.stem, row


def verify_release(root, current, previous, *, domain, original, reader):
    known = dict(reader(root))
    if original not in known or version(current) not in known:
        raise ValueError(
            f"Missing original or current {domain} terms. Run --archive-{domain} before release"
        )
    if previous and dict(reader(previous)).keys() - known.keys():
        raise ValueError(f"{domain.title()} archives are append-only")


def compile_registry(
    root,
    domain,
    current,
    *,
    original,
    groups,
    aliases,
    validate,
    out,
    save,
    normalize=None,
    filename=None,
):
    """Emit the same archive format for each independently versioned type of receipt."""
    validate(current)
    if save:
        path = publish(root, domain, current, groups, aliases)
        print(domain.title(), "archive", path)
    digest = version(current)
    if out:
        records = runtime_records(
            archived(root, domain, groups, validate), current, original=original, domain=domain
        )
        if normalize is not None:
            # Upgrade the runtime representation only after checking historical IDs.
            records = {key: normalize(row) for key, row in records.items()}
        out.mkdir(parents=True, exist_ok=True)
        (out / (filename or f"{domain}.json")).write_text(
            json.dumps(records, allow_nan=False, sort_keys=True, separators=(",", ":")),
            encoding="utf-8",
        )
    return [
        f'pub const {domain.upper()}_RULESET: &str = "{digest}";',
        f'pub const ORIGINAL_{domain.upper()}_RULESET: &str = "{original}";',
    ]
