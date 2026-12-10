"""Tests for `renkin.find_routes`'s ring-context guard defaults (Issue #72),
against the actual **installed** `renkin` Python package.

The Python binding resolves the guard the same way the `renkin` CLI does:
the shipped template corpus gets `conservative` from the built-in sidecar,
a template file it does not cover runs unguarded with a `UserWarning`, and
`ring_context_policy="disabled"` opts out silently. Skips entirely if
`renkin` isn't importable; CI's "Python smoke" job runs it from the repo
root so `data/templates_extracted.smi` resolves.
"""

import json
import os
import tempfile
import unittest
import warnings
from pathlib import Path

try:
    import renkin

    RENKIN_IMPORTABLE = True
except ImportError:
    RENKIN_IMPORTABLE = False

requires_renkin_module = unittest.skipUnless(
    RENKIN_IMPORTABLE,
    "requires an installed renkin Python package (maturin develop / pip install a built wheel)",
)

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SHIPPED_TEMPLATES = REPO_ROOT / "data" / "templates_extracted.smi"
ASPIRIN = "CC(=O)Oc1ccccc1C(=O)O"


@requires_renkin_module
class TestPythonRingContextGuard(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # A user's own template file: the shipped corpus minus its last
        # line, so the content hash no longer matches the built-in sidecar.
        lines = SHIPPED_TEMPLATES.read_text().splitlines(keepends=True)
        handle = tempfile.NamedTemporaryFile(
            "w", suffix=".smi", delete=False, encoding="utf-8"
        )
        handle.writelines(lines[:-1])
        handle.close()
        cls.custom_templates = handle.name

    @classmethod
    def tearDownClass(cls):
        os.unlink(cls.custom_templates)

    def _run(self, **kwargs):
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            result = json.loads(
                renkin.find_routes(
                    ASPIRIN, depth=1, max_routes=1, beam_width=10, search_stats=True, **kwargs
                )
            )
        ring_warnings = [w for w in caught if "ring-context guard" in str(w.message)]
        guard = result["search_stats"]["ring_context_diagnostics"]
        return result, guard, ring_warnings

    def test_shipped_corpus_is_guarded_by_default(self):
        _, guard, ring_warnings = self._run(templates_path=str(SHIPPED_TEMPLATES))
        self.assertGreater(guard["matches_enumerated"], 0)
        self.assertEqual(ring_warnings, [])

    def test_disabled_is_the_silent_opt_out(self):
        _, guard, ring_warnings = self._run(
            templates_path=str(SHIPPED_TEMPLATES), ring_context_policy="disabled"
        )
        self.assertEqual(guard["matches_enumerated"], 0)
        self.assertEqual(ring_warnings, [])

    def test_custom_templates_run_unguarded_with_a_warning(self):
        _, guard, ring_warnings = self._run(templates_path=self.custom_templates)
        self.assertEqual(guard["matches_enumerated"], 0)
        self.assertEqual(len(ring_warnings), 1)
        self.assertTrue(issubclass(ring_warnings[0].category, UserWarning))

    def test_explicit_policy_accepts_both_spellings(self):
        for policy in ("audit_only", "audit-only"):
            _, guard, _ = self._run(
                templates_path=str(SHIPPED_TEMPLATES), ring_context_policy=policy
            )
            self.assertGreater(guard["matches_enumerated"], 0, policy)

    def test_explicit_policy_on_custom_templates_needs_a_sidecar(self):
        with self.assertRaisesRegex(ValueError, "ring_context_sidecar_path"):
            renkin.find_routes(
                ASPIRIN,
                depth=1,
                templates_path=self.custom_templates,
                ring_context_policy="conservative",
            )

    def test_invalid_arguments_raise(self):
        with self.assertRaisesRegex(ValueError, "invalid ring_context_policy"):
            renkin.find_routes(ASPIRIN, depth=1, ring_context_policy="strict")
        with self.assertRaisesRegex(ValueError, "requires an active ring_context_policy"):
            renkin.find_routes(
                ASPIRIN,
                depth=1,
                templates_path=str(SHIPPED_TEMPLATES),
                ring_context_sidecar_path="/nonexistent.json",
            )

    def test_search_stats_reports_the_strategy(self):
        result, _, _ = self._run()
        self.assertEqual(result["search_stats"]["strategy"], "beam")
        result = json.loads(
            renkin.find_routes(ASPIRIN, depth=1, max_routes=1, search_stats=True)
        )
        self.assertEqual(result["search_stats"]["strategy"], "a_star")


if __name__ == "__main__":
    unittest.main()
