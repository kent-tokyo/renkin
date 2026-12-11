<!--
Issue #296 item 5. Every piece of this path existed before this guide
(`scripts/extract_templates.py` since the template work, `renkin doctor
templates` since issue #100, `--templates`/`templates_path` since the
first release, `retro_generator` from PR #311), but nothing documented
them as one path, so the only discoverable way to change RENKIN's
chemistry knowledge was to edit the crate. Keep the commands here
runnable: CI's "Docs facts & examples" job checks this directory.
-->

# Bringing your own rules and your own model

RENKIN's chemistry knowledge has two independent layers, and you can
replace either one without touching the crate:

| Layer | What it is | How you supply it |
| --- | --- | --- |
| Rules | SMIRKS templates applied retrosynthetically | A template file, via `--templates` or `templates_path` |
| Single-step model | A function proposing disconnections for one target | A Python callable, via `retro_generator` |

They compose. The rules run first; the model is asked only about targets
the rules leave unsolved. So adding a model cannot change a route the
rules already found, and adding rules cannot invalidate a model's
proposal — each is validated as chemistry on the same terms.

## 1. Extract rules from a reaction dataset

`scripts/extract_templates.py` turns a reaction corpus into a template
file. It reads USPTO-50k from HuggingFace by default, or any local file
of `reactants>>products` lines:

```bash
python3 scripts/extract_templates.py \
    --reactions my_reactions.smiles \
    --top 50000 \
    --output data/templates_mine.smi \
    --manifest data/templates_mine.manifest.json
```

The output is one template per line, tab-separated with its occurrence
count, and a header line recording where the corpus came from:

```
# Source: USPTO-50k@1a2b3c4
[C:1][O:2]>>[C:1].[O:2]	4213
```

That `@revision` matters. It is the only thing that lets a later audit
say which corpus a route's rules came from, and the validation step
below warns when it is missing.

## 2. Validate the rule set before planning with it

A planning run will happily load a template file that drops half its
lines. Check it first:

```bash
renkin doctor templates --templates data/templates_mine.smi
```

```
renkin doctor templates: PASS (data/templates_mine.smi)
  [PASS] sha256: data/templates_mine.smi content hash is sha256:...
  [PASS] source_header: revision-pinned source header found: # Source: USPTO-50k@1a2b3c4
  [PASS] load_success: all 50000 raw template lines loaded
  [PASS] concrete_application: all 50000 loaded templates are concretely applicable (49912 direct, 88 via hash-atom variant expansion)
```

The same report is available from Python, so an extraction or training
pipeline can gate on it rather than on a planning run's side effects:

```python
import json, renkin

report = json.loads(renkin.validate_templates("data/templates_mine.smi"))
if report["overall"] == "fail":
    raise SystemExit(report["checks"])
```

The four checks answer what a planning run cannot:

- **`sha256`** — the file's content hash, for you to record alongside
  whatever you plan with it.
- **`source_header`** — whether generation provenance is recorded, and
  whether it pins a revision. A missing or unpinned header is a warning,
  not a failure: an unpinned rule set still plans, it just cannot be
  traced back to a dataset revision.
- **`load_success`** — how many raw lines became usable rules. Rejected
  lines are counted rather than silently dropped.
- **`concrete_application`** — how many loaded rules can actually be
  applied to a concrete molecule, with the unsupported ones broken down
  by reason.

`fail` means the file is unusable as a rule set (no lines, or no line
loaded). `warn` means it will plan but something about it is worth
knowing. The exit code follows: `renkin doctor templates` exits 1 only
on `fail`.

Then plan with it:

```bash
renkin --target "CCOC(=O)c1ccccc1" --templates data/templates_mine.smi --depth 3
```

```python
renkin.find_routes("CCOC(=O)c1ccccc1", depth=3,
                   templates_path="data/templates_mine.smi")
```

Rules loaded this way are added to the built-in corpus rather than
replacing it. Use `top_templates` (`--top-templates` on the CLI) to cap how
many of the extracted ones enter the candidate set, ordered by weight.

Extracted templates carry no ring-membership information, so a template
can break a ring and drop part of the target without anything noticing.
The CLI (`--ring-context-policy`) and Python (`ring_context_policy`) guard
against this the same way. For the template corpus that ships with RENKIN
(`data/templates_extracted.smi`) the guard runs as `conservative` by default,
because its metadata sidecar is built in. Your own file has no such sidecar,
so it is applied unguarded with a warning (stderr on the CLI, a `UserWarning`
in Python). To guard it, generate a sidecar for that exact file with
`scripts/generate_ring_context_metadata.py` and pass
`--ring-context-policy conservative --ring-context-sidecar <path>` (Python:
`ring_context_policy="conservative", ring_context_sidecar_path=<path>`).

## 3. Supply a single-step model

A trained model needs no Rust build. Any Python callable will do:

```python
import hashlib, json, renkin

def model(target, depth, max_proposals):
    """Propose up to max_proposals disconnections of target."""
    precursors = my_trained_model.predict(target, k=max_proposals)
    return [{"precursors": p, "confidence": c} for p, c in precursors]

result = json.loads(
    renkin.find_routes(
        "c1ccc2c(c1)oc1ccccc12",
        depth=2,
        retro_generator=model,
        retro_generator_id="my-gnn",
        retro_generator_version="2.1.0",
        retro_generator_sha256=hashlib.sha256(weights_bytes).hexdigest(),
    )
)
```

A bare sequence of SMILES is accepted in place of a dict when you have no
confidence to report.

Each accepted proposal becomes a step with `rule: "direct_generator"` and
a `template_id` of `generator:<id>:<rank>:<target>`, so a route says which
model produced which step. Declare `retro_generator_sha256` if you want
the audit trail to pin the weights; without it the recorded value is
`unpinned:python-callable`, which states plainly that the trail cannot
prove which weights ran.

The boundary is fail-closed by design. A callable that raises, returns
something that is not a sequence of precursor sequences, returns a bare
string, or returns blank precursors is treated as an abstention: a
warning goes to stderr and the search proceeds on the rules alone. A
broken model degrades the result; it never corrupts one. Proposals are
validated as chemistry, atom accounting included, before they can become
steps, so a confident wrong proposal is rejected the same way a
rule-derived candidate would be.

`retro_generator` requires `search_mode="standard"`. Coverage mode runs a
different engine and refuses the argument rather than ignoring it.

## What this does not do

- There is no training loop in RENKIN. `scripts/train_template_scorer.py`
  trains the optional *ranking* model (`reranker_model_path`), which
  reorders candidates and never replaces the candidate set. Training a
  single-step model is yours to do, in whatever framework you use; RENKIN
  takes the result.
- `confidence` on a proposal is a ranking signal. It is not a calibrated
  probability and not a yield prediction, and RENKIN does not treat it as
  one.
- Validation checks that a rule set is *loadable and applicable*, not
  that it is chemically sensible. A template that applies cleanly and
  proposes nonsense passes every check here; that is what
  `renkin audit-route` and the forward checks are for.
