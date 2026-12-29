# Specifications

[`properties.json`](properties.json) lists what is proved, what is assumed and
what is not covered. Bump `spec_version` when a claim or an assumption changes.

A verdict here says how recorded check results combine. It does not say that a
reaction will work: correct decision logic and successful chemistry are
separate claims, and only the first is addressed.

## Routes with no steps

The rule depends on the context, on purpose. Do not unify these.

| Context | A route with no reaction steps |
| --- | --- |
| Search result (`search::integrity::route_integrity_defects`) | No defect: the target is already in stock. |
| Step aggregation (`validation::aggregate_route`) | `validated` (VA06). |
| Audit of a RENKIN route (`normalize_renkin_route`) or a Syntheseus document | Rejected as `multiple_or_zero_roots`. |
| Audit of an AiZynthFinder or SynPlanner tree | A single molecule node is accepted as a tree with no steps. Element accounting is then `not_evaluable`, so the verdict is not `pass` (`partial`, or `fail` under strict). |
