#!/usr/bin/env python3
"""Verify the Rigel Store catalogue against the real Arch repos, AUR and Flathub.

Usage:
  python3 scripts/verify_store_catalogue.py             # schema + online checks
  python3 scripts/verify_store_catalogue.py --offline   # schema checks only
  python3 scripts/verify_store_catalogue.py --tsv PATH  # alternate catalogue

Online checks:
  arch      exact package name in an official core/extra/multilib repo,
            x86_64 or any architecture, plus licence cross-check
  aur       exact package name in the AUR RPC, plus licence cross-check
  flatpak   exact app id on Flathub, plus licence cross-check
  setup     schema only (installed by the Rigel Setup wizard)
  coming-soon  schema only (listed for information, not installable)

Exit status is 0 only when every row passes every requested check.
Python 3 standard library only.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_TSV = ROOT / "linux" / "desktop" / "data" / "store.tsv"

COLUMNS = [
    "id", "name", "description", "category", "section", "source", "package",
    "command", "rust", "open_source", "license",
]
CATEGORIES = ["Coding", "Browsers", "Privacy", "Media", "Office", "Utilities"]
CODING_SECTIONS = [
    "Editors", "Terminals", "Git", "Tools", "Languages", "Databases",
    "Containers", "Agents",
]
OTHER_SECTIONS = ["Apps", "Coming soon"]
SOURCES = ["arch", "aur", "flatpak", "setup", "coming-soon"]
OFFICIAL_REPOS = {"core", "extra", "multilib"}

ARCH_API = "https://archlinux.org/packages/search/json/?name={}"
AUR_API = "https://aur.archlinux.org/rpc/?v=5&type=info&arg[]={}"
FLATHUB_API = "https://flathub.org/api/v2/appstream/{}"

# Arch metadata describes Code - OSS, but the branded `code` build Microsoft
# ships is under a proprietary licence. The catalogue records the real one.
LICENSE_OVERRIDES = {
    "code": (
        "Proprietary",
        "Arch metadata lists MIT for Code - OSS; the Microsoft-branded build is proprietary",
    ),
}

USER_AGENT = "RigelStoreCatalogueVerifier/1.0 (+https://github.com/Ventqe/rigel)"


class RowError(Exception):
    pass


def fetch_json(url: str, timeout: float = 25.0, attempts: int = 3):
    last = None
    for attempt in range(attempts):
        try:
            request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
            with urllib.request.urlopen(request, timeout=timeout) as response:
                return json.loads(response.read().decode("utf-8"))
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as err:
            last = err
            if attempt + 1 < attempts:
                time.sleep(1.0 + attempt)
    raise RowError(f"request failed: {url}: {last}")


def license_tokens(text: str) -> set[str]:
    """Normalise an SPDX-like licence string or list into comparable tokens."""
    lowered = text.lower().replace("+", "-or-later")
    lowered = lowered.replace("licenseref-", "")
    parts = re.split(r"\s+(?:or|and)\s+|[,/]", lowered)
    return {re.sub(r"[^a-z0-9.+-]+", "", part) for part in parts if part.strip()}


def parse_catalogue(path: Path) -> list[dict[str, str]]:
    rows: list[dict[str, str]] = []
    errors: list[str] = []
    seen: set[str] = set()
    for line_no, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.rstrip("\r")
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) != len(COLUMNS):
            errors.append(
                f"line {line_no}: expected {len(COLUMNS)} tab-separated columns, got {len(fields)}"
            )
            continue
        row = dict(zip(COLUMNS, fields))
        row["_line"] = str(line_no)
        prefix = f"line {line_no} ({row.get('id', '?')})"

        for key, value in row.items():
            if key == "_line":
                continue
            if not value.strip():
                errors.append(f"{prefix}: column {key} is empty")
            if "\t" in value or "\n" in value or "\r" in value:
                errors.append(f"{prefix}: column {key} contains a tab or newline")

        app_id = row.get("id", "")
        if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", app_id):
            errors.append(f"{prefix}: id must be a lowercase slug")
        if app_id in seen:
            errors.append(f"{prefix}: duplicate id")
        seen.add(app_id)
        if len(row.get("description", "")) > 82:
            errors.append(f"{prefix}: description is longer than 82 characters")
        if row.get("category") not in CATEGORIES:
            errors.append(f"{prefix}: unknown category {row.get('category')!r}")
        source = row.get("source")
        if source not in SOURCES:
            errors.append(f"{prefix}: unknown source {source!r}")
        section = row.get("section")
        if row.get("category") == "Coding":
            if section not in CODING_SECTIONS:
                errors.append(f"{prefix}: Coding section must be one of {CODING_SECTIONS}")
        elif section not in OTHER_SECTIONS:
            errors.append(f"{prefix}: non-Coding section must be one of {OTHER_SECTIONS}")
        if row.get("rust") not in ("yes", "no"):
            errors.append(f"{prefix}: rust must be yes or no")
        if row.get("open_source") not in ("yes", "no"):
            errors.append(f"{prefix}: open_source must be yes or no")

        package = row.get("package", "")
        command = row.get("command", "")
        if source in ("arch", "aur", "flatpak", "setup") and package in ("", "-"):
            errors.append(f"{prefix}: source {source} needs a real package name")
        if source == "coming-soon":
            if package != "-":
                errors.append(f"{prefix}: coming-soon rows must use '-' as package")
            if section != "Coming soon":
                errors.append(f"{prefix}: coming-soon rows must be in section 'Coming soon'")
        if source == "setup" and section != "Agents":
            errors.append(f"{prefix}: setup rows belong in Coding / Agents")
        if source == "flatpak" and not command.startswith("flatpak run "):
            errors.append(f"{prefix}: flatpak command must start with 'flatpak run '")
        rows.append(row)

    if errors:
        for error in errors:
            print(f"SCHEMA FAIL: {error}", file=sys.stderr)
        raise RowError(f"{len(errors)} schema error(s)")
    return rows


def verify_arch(row: dict[str, str]) -> tuple[str, str]:
    package = row["package"]
    data = fetch_json(ARCH_API.format(urllib.parse.quote(package, safe="")))
    matches = [
        result for result in data.get("results", [])
        if result.get("pkgname") == package
        and result.get("arch") in ("x86_64", "any")
        and result.get("repo") in OFFICIAL_REPOS
    ]
    if not matches:
        found = [
            f"{r.get('pkgname')}/{r.get('repo')}/{r.get('arch')}"
            for r in data.get("results", [])[:4]
        ]
        raise RowError(
            f"not in official Arch repos as x86_64/any (got: {found or 'no results'})"
        )
    result = matches[0]
    repo, version = result["repo"], result["pkgver"]
    arch_licenses = result.get("licenses") or []
    detail = f"{repo} {version}"
    override = LICENSE_OVERRIDES.get(package)
    if override and row["license"] == override[0]:
        detail += f", licence override ({override[1]})"
    elif arch_licenses:
        expected = license_tokens(" AND ".join(arch_licenses))
        actual = license_tokens(row["license"])
        if expected != actual:
            raise RowError(
                f"licence mismatch: catalogue {row['license']!r}, Arch {arch_licenses!r}"
            )
        detail += f", licence matches ({', '.join(arch_licenses)})"
    else:
        detail += ", Arch lists no licence"
    return f"{repo}", detail


def verify_aur(row: dict[str, str]) -> tuple[str, str]:
    package = row["package"]
    data = fetch_json(AUR_API.format(urllib.parse.quote(package, safe="")))
    matches = [r for r in data.get("results", []) if r.get("Name") == package]
    if not matches:
        raise RowError("AUR package not found")
    result = matches[0]
    licenses = result.get("License") or []
    if licenses:
        expected = license_tokens(" AND ".join(licenses))
        actual = license_tokens(row["license"])
        if expected != actual:
            raise RowError(
                f"licence mismatch: catalogue {row['license']!r}, AUR {licenses!r}"
            )
    return "aur", f"AUR {result.get('Version', '?')}, licence matches ({', '.join(licenses)})"


def verify_flatpak(row: dict[str, str]) -> tuple[str, str]:
    app_id = row["package"]
    data = fetch_json(FLATHUB_API.format(urllib.parse.quote(app_id, safe="")))
    if data.get("id") != app_id:
        raise RowError(f"Flathub returned id {data.get('id')!r}")
    if data.get("is_eol"):
        raise RowError("Flathub marks this app as end-of-life")
    upstream_license = data.get("project_license") or ""
    if upstream_license:
        expected = license_tokens(upstream_license)
        actual = license_tokens(row["license"])
        if expected != actual:
            raise RowError(
                f"licence mismatch: catalogue {row['license']!r}, Flathub {upstream_license!r}"
            )
    return "flatpak", f"Flathub {app_id}, licence matches ({upstream_license or 'not listed'})"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tsv", type=Path, default=DEFAULT_TSV, help="catalogue TSV path")
    parser.add_argument("--offline", action="store_true", help="schema checks only; no network")
    args = parser.parse_args()

    try:
        rows = parse_catalogue(args.tsv)
    except (OSError, RowError) as err:
        print(f"FAIL: {err}", file=sys.stderr)
        return 1

    failures = 0
    checked = Counter()
    categories = Counter()
    sources = Counter()
    for row in rows:
        categories[row["category"]] += 1
        sources[row["source"]] += 1
        label = f"{row['category']}/{row['section']}"
        try:
            if args.offline or row["source"] in ("setup", "coming-soon"):
                detail = "schema only" if row["source"] in ("setup", "coming-soon") else "schema only (offline)"
                where = row["source"]
            elif row["source"] == "arch":
                where, detail = verify_arch(row)
            elif row["source"] == "aur":
                where, detail = verify_aur(row)
            elif row["source"] == "flatpak":
                where, detail = verify_flatpak(row)
            else:
                raise RowError(f"unhandled source {row['source']!r}")
            checked[row["source"]] += 1
            print(f"OK   {row['id']:<14} {row['source']:<12} {detail}  [{label}]")
        except RowError as err:
            failures += 1
            print(f"FAIL {row['id']:<14} {row['source']:<12} {err}  [{label}]")

    print()
    print(
        f"Checked {len(rows)} entries: "
        + ", ".join(f"{source}={checked[source]}" for source in SOURCES)
    )
    print("Categories: " + ", ".join(f"{cat}={categories[cat]}" for cat in CATEGORIES))
    print("Sources: " + ", ".join(f"{source}={sources[source]}" for source in SOURCES))
    if failures:
        print(f"RESULT: FAIL ({failures} of {len(rows)} entries failed)")
        return 1
    mode = "schema-only (offline)" if args.offline else "schema + online verification"
    print(f"RESULT: PASS ({len(rows)}/{len(rows)} entries, {mode})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
