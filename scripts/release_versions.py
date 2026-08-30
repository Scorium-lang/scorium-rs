#!/usr/bin/env python3
"""Select workspace crates whose version is newer than crates.io."""

from __future__ import annotations

import json
import re
import sys
import tomllib
import urllib.error
import urllib.request
from dataclasses import dataclass
from functools import total_ordering
from pathlib import Path


CRATES = (
    "scorium-core",
    "scorium-format",
    "scorium-lua",
    "scorium-schema",
    "scorium-cli",
)
SEMVER = re.compile(
    r"^(0|[1-9][0-9]*)\."
    r"(0|[1-9][0-9]*)\."
    r"(0|[1-9][0-9]*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)


@total_ordering
@dataclass(frozen=True)
class Version:
    """A SemVer value whose ordering ignores build metadata."""

    major: int
    minor: int
    patch: int
    prerelease: tuple[str, ...] = ()

    @classmethod
    def parse(cls, text: str) -> Version:
        match = SEMVER.fullmatch(text)
        if match is None:
            raise ValueError(f"invalid semantic version: {text!r}")

        prerelease = tuple((match.group(4) or "").split("."))
        if prerelease == ("",):
            prerelease = ()
        for identifier in prerelease:
            if identifier.isdigit() and len(identifier) > 1 and identifier[0] == "0":
                raise ValueError(
                    f"numeric prerelease identifier has a leading zero: {text!r}"
                )

        return cls(
            int(match.group(1)),
            int(match.group(2)),
            int(match.group(3)),
            prerelease,
        )

    def __lt__(self, other: object) -> bool:
        if not isinstance(other, Version):
            return NotImplemented

        release = (self.major, self.minor, self.patch)
        other_release = (other.major, other.minor, other.patch)
        if release != other_release:
            return release < other_release
        if not self.prerelease:
            return False
        if not other.prerelease:
            return True

        for left, right in zip(self.prerelease, other.prerelease):
            if left == right:
                continue
            left_numeric = left.isdigit()
            right_numeric = right.isdigit()
            if left_numeric and right_numeric:
                return int(left) < int(right)
            if left_numeric != right_numeric:
                return left_numeric
            return left < right
        return len(self.prerelease) < len(other.prerelease)

    def __str__(self) -> str:
        base = f"{self.major}.{self.minor}.{self.patch}"
        if self.prerelease:
            return f"{base}-{'.'.join(self.prerelease)}"
        return base


def workspace_version() -> Version:
    root = Path(__file__).resolve().parents[1]
    with (root / "Cargo.toml").open("rb") as manifest:
        data = tomllib.load(manifest)
    return Version.parse(data["workspace"]["package"]["version"])


def published_versions(crate: str) -> list[Version]:
    request = urllib.request.Request(
        f"https://crates.io/api/v1/crates/{crate}",
        headers={"User-Agent": "scorium-rs-release-check/1"},
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return []
        raise
    return [Version.parse(item["num"]) for item in payload["versions"]]


def main() -> None:
    local = workspace_version()
    pending: list[str] = []

    for crate in CRATES:
        published = published_versions(crate)
        if not published:
            print(f"{crate}: no published version; will publish {local}", file=sys.stderr)
            pending.append(crate)
            continue

        newest = max(published)
        if local > newest:
            print(f"{crate}: {local} is newer than {newest}; will publish", file=sys.stderr)
            pending.append(crate)
        elif local == newest:
            print(f"{crate}: {local} is already published; skipping", file=sys.stderr)
        else:
            raise SystemExit(
                f"refusing to publish {crate}: workspace version {local} is older "
                f"than crates.io version {newest}"
            )

    print(f"publish={'true' if pending else 'false'}")
    print(f"crates={' '.join(pending)}")
    print(f"version={local}")


if __name__ == "__main__":
    main()
