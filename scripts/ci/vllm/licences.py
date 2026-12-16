"""Validate reviewed redistribution entries and map their installed notices."""

from pathlib import PurePosixPath
import re
from urllib.parse import urlsplit


ALLOWED = frozenset({
    "0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause",
    "BSD-3-Clause", "BSL-1.0", "CC0-1.0", "CNRI-Python", "FTL",
    "GPL-3.0-or-later WITH GCC-exception-3.1",
    "ISC", "LGPL-2.1-only", "LGPL-2.1-or-later", "LGPL-3.0-only", "LGPL-3.0-or-later",
    "LicenseRef-RCCL", "LicenseRef-Repoze", "MIT", "MIT-0", "MIT-CMU", "MPL-2.0", "NCSA", "PSF-2.0",
    "Python-2.0", "Sleepycat", "TCL", "Unlicense", "X11", "Zlib", "blessing", "bzip2-1.0.6",
})
TOKEN = re.compile(r"\s*([()]|[a-zA-Z0-9][a-zA-Z0-9.-]*)")
SOURCE_REQUIRED = re.compile(r"\b(?:LGPL-|MPL-|GCC-exception-3\.1\b|Sleepycat\b)")
GPL_ALTERNATIVES = frozenset(
    f"GPL-{version}-{qualifier}"
    for version in ("2.0", "3.0")
    for qualifier in ("only", "or-later")
)


def allowed_expression(expression):
    """Evaluate AND/OR with SPDX precedence and an allowlist of exact terms."""
    if not isinstance(expression, str):
        return False
    expression = expression.strip()
    tokens = []
    position = 0
    while position < len(expression):
        match = TOKEN.match(expression, position)
        if match is None:
            return False
        tokens.append(match[1])
        position = match.end()
    tokens.append(None)
    position = 0

    def consume():
        nonlocal position
        token = tokens[position]
        position += 1
        return token

    def term():
        token = consume()
        if token == "(":
            allowed = group()
            if consume() != ")":
                raise ValueError("Unclosed SPDX group")
            return allowed
        if token in (None, ")", "AND", "OR", "WITH"):
            raise ValueError("Missing SPDX license identifier")
        if tokens[position] == "WITH":
            consume()
            exception = consume()
            if exception is None or exception in ("(", ")", "AND", "OR", "WITH"):
                raise ValueError("Missing SPDX exception identifier")
            token += f" WITH {exception}"
        if token in ALLOWED:
            return True
        if token in GPL_ALTERNATIVES:
            return False
        raise ValueError("Unknown or forbidden SPDX identifier")

    def conjunction():
        allowed = term()
        while tokens[position] == "AND":
            consume()
            allowed &= term()
        return allowed

    def group():
        allowed = conjunction()
        while tokens[position] == "OR":
            consume()
            allowed |= conjunction()
        return allowed

    try:
        return group() and tokens[position] is None
    except ValueError:
        return False


def notice_path(path):
    member = PurePosixPath(path)
    if member.is_absolute() or not member.parts or ".." in member.parts:
        raise ValueError(f"Invalid notice path {path}")
    if len(member.parts) > 2 and member.parts[0].endswith(".data"):
        scheme = member.parts[1]
        if scheme not in ("data", "platlib", "purelib"):
            raise ValueError(f"Unsupported wheel notice install scheme {scheme}")
        return PurePosixPath(*member.parts[2:])
    return member


def require_review(entry):
    name = entry["name"]
    expression = entry.get("reviewed_license")
    if not allowed_expression(expression):
        raise ValueError(f"Missing or unsupported redistributable licence for {name}")
    paths = entry["notice_paths"]
    supplemental = entry.get("supplemental_notices", [])
    if not paths and not supplemental:
        raise ValueError(f"No licence notices reviewed for {name}")
    for path in paths:
        notice_path(path)
    for notice in supplemental:
        if not re.fullmatch(r"[0-9a-f]{64}", notice["sha256"]):
            raise ValueError(f"Unpinned supplemental notice for {name}")
    sources = entry.get("source_urls", [])
    if SOURCE_REQUIRED.search(expression) and not sources:
        raise ValueError(f"Missing corresponding source for {name}")
    for url in sources:
        parsed = urlsplit(url)
        if parsed.scheme != "https" or not parsed.hostname or parsed.username or parsed.password:
            raise ValueError(f"Invalid corresponding source for {name}")


def validate_bundled(entry):
    components = entry.get("bundled_components", [])
    names = [component["name"] for component in components]
    if len(set(names)) != len(names):
        raise ValueError(f"Duplicate bundled component for {entry['name']}")
    covered = [path for component in components for path in component.get("files", [])]
    if len(set(covered)) != len(covered) or set(covered) != set(entry.get("bundled_libraries", [])):
        raise ValueError(f"Incomplete bundled library inventory for {entry['name']}")
