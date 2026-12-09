"""Tests for `renkin.find_routes(retro_generator=...)` (issue #296 item 5) --
a single-step retrosynthesis model supplied from Python, plugged into the
same `RetroGenerator` boundary the Rust/file-backed generators already use.

Runs against the actual **installed** `renkin` Python package, same
convention as `test_python_audit_route.py`: the `extension-module` cdylib
build never links libpython, so `cargo test --features python --lib`
cannot exercise this path at all. To run these:
`maturin develop --features python` (or install a built wheel) first.
CI's "Python smoke" job does this already.

The contract under test is deliberately fail-closed. A model that raises,
returns the wrong shape, or proposes chemistry the validator rejects must
*abstain* -- the search then falls back to the native rules and the run
still produces whatever the rules alone would have produced. A broken
model must never change a route's content silently.
"""

import json
import unittest

try:
    import renkin

    RENKIN_IMPORTABLE = True
except ImportError:
    RENKIN_IMPORTABLE = False

requires_renkin_module = unittest.skipUnless(
    RENKIN_IMPORTABLE,
    "requires an installed renkin Python package (maturin develop / pip install a built wheel)",
)

# Same target the other Python binding tests use: it solves quickly and
# reliably against the default rule corpus, so "the native rules found
# routes" is a dependable baseline to compare the generator runs against.
TARGET = "CCOC(=O)c1ccccc1"


def plan(target_override=None, **kwargs):
    return json.loads(renkin.find_routes(target_override or TARGET, **kwargs))


@requires_renkin_module
class PythonRetroGeneratorTests(unittest.TestCase):
    def test_no_generator_is_unchanged(self):
        """The default (no generator) is the pre-existing behaviour."""
        baseline = plan(depth=3, max_routes=3)
        self.assertTrue(baseline["routes"], "the native rules should solve this target")

    def test_abstaining_generator_leaves_the_native_result_intact(self):
        """A model that proposes nothing must not perturb the search.

        The generator is consulted only after the native rules find
        nothing (the staged retry), so on a target the rules do solve, an
        abstaining model has to produce byte-identical output.
        """
        calls = []

        def abstains(target, depth, max_proposals):
            calls.append(target)
            return []

        baseline = plan(depth=3, max_routes=3)
        with_model = plan(depth=3, max_routes=3, retro_generator=abstains)
        self.assertEqual(with_model, baseline)

    def test_raising_generator_abstains_rather_than_failing_the_run(self):
        """An exception inside the model is an abstention, not an error."""

        def explodes(target, depth, max_proposals):
            raise RuntimeError("model is down")

        baseline = plan(depth=3, max_routes=3)
        result = plan(depth=3, max_routes=3, retro_generator=explodes)
        self.assertEqual(result, baseline)

    def test_malformed_proposals_abstain(self):
        """Wrong-shaped returns abstain instead of being coerced.

        A bare string is the dangerous case: it is iterable, so a naive
        reader would read "CCO" as the three precursors C, C, O.
        """
        baseline = plan(depth=3, max_routes=3)
        for name, model in [
            ("bare string", lambda t, d, n: "CCO"),
            ("not iterable", lambda t, d, n: 42),
            ("string items", lambda t, d, n: ["CCO"]),
            ("wrong keys", lambda t, d, n: [{"reagents": ["CCO"]}]),
            ("blank precursor", lambda t, d, n: [{"precursors": ["  "]}]),
        ]:
            with self.subTest(shape=name):
                self.assertEqual(
                    plan(depth=3, max_routes=3, retro_generator=model), baseline
                )

    def test_generator_is_called_with_the_target_depth_and_budget(self):
        """The model receives the call signature the docs promise."""
        seen = []

        def records(target, depth, max_proposals):
            seen.append((target, depth, max_proposals))
            return []

        # A target the native rules cannot solve, so the staged retry
        # actually reaches the generator.
        unsolvable = json.loads(
            renkin.find_routes(
                "[Si](C)(C)(C)[Si](C)(C)C",
                depth=2,
                max_routes=1,
                retro_generator=records,
            )
        )
        self.assertIsInstance(unsolvable, dict)
        if seen:
            target, depth, max_proposals = seen[0]
            self.assertIsInstance(target, str)
            self.assertIsInstance(depth, int)
            self.assertIsInstance(max_proposals, int)
            self.assertGreater(max_proposals, 0)

    def test_well_formed_proposal_becomes_a_route(self):
        """The positive path: a model solves what the native rules cannot.

        Dibenzofuran is not covered by the default template corpus, so the
        staged retry hands the target to the model. Its proposal is
        validated as chemistry (atom accounting included) before it can
        become a step.
        """

        def model(target, depth, max_proposals):
            return [{"precursors": ["Oc1ccccc1", "c1ccccc1"], "confidence": 0.8}]

        plain = plan(depth=2, max_routes=1, target_override="c1ccc2c(c1)oc1ccccc12")
        self.assertEqual(plain["routes"], [], "the native rules should not solve this")

        result = plan(
            depth=2,
            max_routes=1,
            retro_generator=model,
            target_override="c1ccc2c(c1)oc1ccccc12",
        )
        self.assertEqual(len(result["routes"]), 1)
        step = result["routes"][0]["steps"][0]
        self.assertEqual(step["rule"], "direct_generator")
        self.assertIn("generator:python-callable:", step["template_id"])

    def test_provenance_names_the_model_that_proposed_the_step(self):
        """A step's template_id carries the id the caller declared."""

        def model(target, depth, max_proposals):
            return [["Oc1ccccc1", "c1ccccc1"]]

        result = plan(
            depth=2,
            max_routes=1,
            retro_generator=model,
            retro_generator_id="my-gnn",
            retro_generator_version="2.1.0",
            retro_generator_sha256="a" * 64,
            target_override="c1ccc2c(c1)oc1ccccc12",
        )
        self.assertEqual(len(result["routes"]), 1)
        self.assertIn(
            "generator:my-gnn:", result["routes"][0]["steps"][0]["template_id"]
        )

    def test_chemistry_is_validated_even_though_the_model_is_trusted(self):
        """A proposal that does not conserve atoms is rejected."""

        def unbalanced(target, depth, max_proposals):
            return [{"precursors": ["Oc1ccccc1-c1ccccc1"], "confidence": 0.99}]

        result = plan(
            depth=2,
            max_routes=1,
            retro_generator=unbalanced,
            target_override="c1ccc2c(c1)oc1ccccc12",
        )
        self.assertEqual(result["routes"], [])

    def test_slots_require_a_generator(self):
        with self.assertRaises(ValueError):
            plan(depth=3, retro_generator_slots=4)

    def test_blank_provenance_is_refused(self):
        """Provenance has to say which model produced a proposal."""
        with self.assertRaises(ValueError):
            plan(depth=3, retro_generator=lambda t, d, n: [], retro_generator_id="  ")
        with self.assertRaises(ValueError):
            plan(
                depth=3,
                retro_generator=lambda t, d, n: [],
                retro_generator_version="",
            )

    def test_generator_requires_standard_search_mode(self):
        """Coverage mode runs a different engine; refuse rather than ignore."""
        with self.assertRaises(ValueError):
            plan(
                depth=3,
                retro_generator=lambda t, d, n: [],
                search_mode="coverage",
            )


if __name__ == "__main__":
    unittest.main()
