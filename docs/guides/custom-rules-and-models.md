---
description: "Use your own reaction templates and single-step model with the RENKIN retrosynthesis planner."
---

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
| Rules | SMIRKS templates applied retrosynthetically | A template file, via `--templates` or `templates_path`; or a rule set, via `--rule-set` or `rule_set_path` |
| Single-step model | A function proposing disconnections for one target | A Python callable, via `retro_generator` |

They compose. The rules run first; the model is asked only about targets
the rules leave unsolved. So adding a model cannot change a route the
rules already found, and adding rules cannot invalidate a model's
proposal — each is validated as chemistry on the same terms.

The whole path, from a raw corpus to a rule set you can plan with:

```
raw reactions
  │  1. curate_reactions.py        normalize, atom-map, filter, deduplicate
  ▼
curated.smi  (+ rejects.jsonl, curation manifest)
  │  2. extract_templates.py       rdchiral extraction
  ▼
templates.smi  (+ extraction manifest)
  │  3. generate_ring_context_metadata.py --reactions curated.smi
  ▼
ring_context.json
  │  4. build_rule_set_manifest.py
  ▼
rule_set.json  →  renkin doctor rule-set  →  renkin --rule-set
```

Steps 1, 3 and 4 are optional. Extract from an already-curated,
atom-mapped corpus and `--templates` alone still works exactly as before.
What the full path adds is that the rule set carries its own
ring-context sidecar — which is what lets your rules run with the
ring-breaking guard on, as the shipped corpus does — and a manifest that
pins every file by hash.

## 1. Curate the reaction corpus

Extraction needs atom-mapped reactions, and it needs them deduplicated:
rdchiral reads a reaction's map numbering to find what changed, and two
rows that differ only in numbering inflate one template's count. A raw
corpus is usually neither.

```bash
python3 scripts/curate_reactions.py \
    --input raw_reactions.smi \
    --output data/curated.smi \
    --reject-ledger data/curated.rejects.jsonl \
    --manifest data/curated.manifest.json
```

```
Curated 38104/50016 reactions -> data/curated.smi
  stripped 12044 unmapped reactant fragment(s)
  rejected    8112  unmapped
  rejected    3140  duplicate
  rejected     660  unbalanced
```

Every rejected row is in the ledger with its line number and reason, so a
corpus that mostly disappears tells you why rather than leaving you to
guess:

```json
{"line_number": 5, "reason": "unmapped", "detail": "product carries no atom-map numbers and no --mapper was given; rdchiral extraction needs a mapped reaction", "reaction": "CCO>>CC=O"}
```

The stages, in order: parse, atom-map, strip reactant fragments that
contribute no mapped atom (solvents, catalysts, spectator reagents),
check balance both by atom map and by element count, apply the size and
element limits, then deduplicate on the map-independent canonical
reaction. Curation is deterministic — input order is preserved and
nothing consults a random source — so the same corpus always produces the
same file.

Rows with no atom map are rejected by default rather than silently
extracted from. If your corpus is unmapped, map it first, or pass
`--mapper rxnmapper` to map those rows here (an optional dependency:
`pip install rxnmapper`). A missing mapper package is a named error, never
a quiet downgrade to "every unmapped row disappeared".

## 2. Extract rules from a reaction dataset

`scripts/extract_templates.py` turns a reaction corpus into a template
file. It reads USPTO-50k from HuggingFace by default, or any local file
of `reactants>>products` lines (such as the curated one above):

```bash
python3 scripts/extract_templates.py \
    --reactions data/curated.smi \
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

That `@...` matters. It is the only thing that lets a later audit say
which corpus a route's rules came from, and the validation step below
warns when it is missing. A HuggingFace corpus pins a dataset revision;
a local corpus pins its content hash instead
(`# Source: data/curated.smi@sha256:3b9518...`), which is the same
guarantee by a different route.

## 3. Generate the ring-context sidecar for your corpus

Extracted templates carry no ring-membership information — rdchiral does
not emit it — so a template whose training occurrences were all non-ring
can still match a ring bond in an unrelated target and silently produce a
structurally wrong precursor (issue #72). The guard that catches this
needs a sidecar: per template, whether the historical reactions that
produced it broke that bond inside a ring or outside one.

Generate one for your exact template file, from the same corpus you
extracted it from:

```bash
python3 scripts/generate_ring_context_metadata.py \
    --templates data/templates_mine.smi \
    --reactions data/curated.smi \
    --output data/templates_mine.ring_context.json
```

The sidecar records the template file's SHA-256, and the guard refuses to
load one generated from any other file. That is why this step comes after
extraction and before the manifest: regenerate the sidecar whenever the
template file changes, even by a comment.

## 4. Validate the rule set before planning with it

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

A template file loaded on its own has no sidecar, so the ring-context
guard stays off and both surfaces say so — the CLI warns on stderr, the
Python binding raises a `UserWarning`. To guard it, pass the sidecar
explicitly (`--ring-context-policy conservative --ring-context-sidecar
data/templates_mine.ring_context.json`, or the same two keyword
arguments), or ship the pair as a rule set, which turns the guard on for
you.

## 5. Ship the pair as a rule set

A template file and its sidecar have to travel together: the guard
refuses a sidecar generated from a different file, and nothing else
records which belongs to which. One manifest does:

```bash
python3 scripts/build_rule_set_manifest.py \
    --rule-set-id my-corpus-v3 \
    --templates data/templates_mine.smi \
    --ring-context-sidecar data/templates_mine.ring_context.json \
    --extraction-manifest data/templates_mine.manifest.json \
    --curation-manifest data/curated.manifest.json \
    --output data/my_rules.rule_set.json
```

Check the whole thing at once. Every hash in the manifest is recomputed
from the files on disk:

```bash
renkin doctor rule-set --manifest data/my_rules.rule_set.json
```

```
renkin doctor rule-set: PASS (data/my_rules.rule_set.json, rule_set_id my-corpus-v3)
  [PASS] schema_version: manifest schema_version is 1
  [PASS] templates_sha256: data/templates_mine.smi matches the manifest's sha256 b9edf3...
  [PASS] ring_context_sidecar: data/templates_mine.ring_context.json is generated from this exact template file (sha256 b9edf3...) and covers 50000 templates
  [PASS] corpus_provenance: corpus data/curated.smi is pinned (sha256 3b9518...)
  [PASS] curation: curation kept 38104/50016 rows (76.2%), largest reject reason: unmapped (8112)
  templates (data/templates_mine.smi):
    [PASS] sha256: ...
    [PASS] source_header: ...
    [PASS] load_success: all 50000 raw template lines loaded
    [PASS] concrete_application: all 50000 loaded templates are concretely applicable
```

The same report from Python, for a pipeline to gate on:

```python
import json, renkin

report = json.loads(renkin.validate_rule_set("data/my_rules.rule_set.json"))
if report["overall"] == "fail":
    raise SystemExit(report["checks"])
```

Then plan with the rule set in one argument:

```bash
renkin --target "CCOC(=O)c1ccccc1" --rule-set data/my_rules.rule_set.json --depth 3
```

```python
renkin.find_routes("CCOC(=O)c1ccccc1", depth=3,
                   rule_set_path="data/my_rules.rule_set.json")
```

Three things change compared with `--templates`:

- **The ring-context guard is on by default**, at `conservative`, because
  the rule set brought its own sidecar — the same default the shipped
  corpus gets. `--ring-context-policy disabled` is still the explicit
  opt-out.
- **It is fail-closed.** A manifest with any failing check refuses to
  plan rather than planning with whatever is on disk. Edit a template file
  after building the manifest and the next run stops, naming the check.
- **It is one argument.** `--rule-set` is mutually exclusive with
  `--templates`/`--ring-context-sidecar`; passing both is an error rather
  than a silent precedence rule.

A manifest's paths are resolved relative to the manifest itself, so a rule
set stays loadable when its directory is copied elsewhere. Its `reranker`
entry is provenance only — a reranker also needs its frequency table, so
pass `--reranker-model`/`--reranker-freq-table` yourself.

## 6. Supply a single-step model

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
- Curation does not standardize chemistry beyond what is listed above. It
  does not canonicalize tautomers, resolve charges or repair a reaction
  whose mapping is wrong rather than missing; such a row either fails a
  balance check or passes through as given.
- A rule set is rules plus their ring-context metadata. It does not carry
  a stock file, a reranker's frequency table, or a single-step model; each
  of those is still its own argument.
