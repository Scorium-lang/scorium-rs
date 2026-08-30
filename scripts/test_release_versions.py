"""Tests for the crates.io release version comparison."""

import unittest

from scripts.release_versions import Version


class VersionTests(unittest.TestCase):
    def test_release_components_are_numeric(self) -> None:
        self.assertLess(Version.parse("0.9.10"), Version.parse("0.10.0"))
        self.assertLess(Version.parse("1.9.0"), Version.parse("2.0.0"))

    def test_prerelease_precedence_matches_semver(self) -> None:
        ordered = (
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        )
        parsed = [Version.parse(version) for version in ordered]
        self.assertEqual(parsed, sorted(reversed(parsed)))

    def test_build_metadata_does_not_affect_precedence(self) -> None:
        self.assertEqual(Version.parse("1.2.3+one"), Version.parse("1.2.3+two"))

    def test_invalid_versions_are_rejected(self) -> None:
        for version in ("1", "1.2", "01.2.3", "1.2.3-01"):
            with self.subTest(version=version):
                with self.assertRaises(ValueError):
                    Version.parse(version)


if __name__ == "__main__":
    unittest.main()
