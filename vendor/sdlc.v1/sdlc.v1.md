# SDLC dictionary v1

The namespace is `sdlc.v1` on **both entity references and the relation**.
The [machine-readable rows and rejection cases](sdlc.v1.json) are the contract.
Each tool vendors that file and checks the same cases without a cross-repository
build. Update the copies and the tests together, not at runtime.

An Occurrence records a transition. It does not assert a SemanticFact.
For a claim, first validate the FALSE v0.2.1 shape, including local IDs, source
and evidence references. Then check the ordered row and the asserting product
below. The product also checks its own authority and the actual evidence.
An allowed row is permission to assert a supported fact, never evidence for it.
No tool gains permission by naming another producer. This check is not
authentication or platform admission.

## Ordered rows

`work` is one operation, `check` one attempt (including a review when
identified as such), `land` one target-branch integration, `knowledge` a scoped
item or version, and `trace` one session pointer to one commit. A retry is a
new check. IDs and evidence are local to the domain. Do not copy prompts,
decision bodies, review text, paths or credentials into the dictionary.

| Subject | Relation | Object | Producer | Evidence needed |
| --- | --- | --- | --- | --- |
| work | bound_to | knowledge | toimija | The launch actually included that knowledge version. |
| check | verifies | work | sykli | Full passing proof for the work's exact tree, not partial feedback. |
| check | supports | land | sykli | Full passing proof for the candidate's exact tree; no failed, partial or unknown check. |
| land | requires | check | sykli | The applicable gate requires the named check. |
| check | invalidates | check | sykli | Explicit evidence superseding a prior result, not just a later run. |
| land | sealed_by | check | sykli | Confirmed landing and full proof of its exact tree. |
| trace | caused_by | check | vessa | The selected run and its work start are unambiguous. |
| trace | supports | work | vessa | A validated trace path for that work, not a proof verdict. |
| knowledge | supports | work | ohjaa | A current decision explicitly applied to that operation. |
| knowledge | invalidates | knowledge | ohjaa | A committed supersession naming the previous item. |

All other rows are denied. For example, a proven check may verify work;
work cannot verify a check. A trace may support work, but Sykli cannot
assert that row merely because it may use `supports` elsewhere. For
same-kind endpoints, reversing the IDs still requires separate directional
evidence. A cycle or shared key is not such evidence.

## Events

The event producer/type pairs are listed in the JSON file. They are raw
facts, including negative verdicts. Do not infer proof, policy or admission
from them. Review evidence is recorded only after the note is persisted;
a reused note is not a new verdict. Landing requires both a merged GitHub
PR and confirmation that its resulting commit is in the target history.
An attempted push is neither. Knowledge acceptance is effective only
after the home's history records it. A missing parent stays missing.
