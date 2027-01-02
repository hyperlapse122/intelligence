# Claim reasoning

`reason(config, claims, query, *, hops=4, weights=None)` follows directed
subject-to-object links from subjects named in the query. `hops` is an integer
from 1 through 6. `weights` optionally maps entity names to numeric priorities;
it affects traversal order, not factual truth. Traversal stops after 1,000 paths.

The result contains `answer`, `evidence`, `evidence_ids`, `conflicts`, `abstained`, and `paths`.
Claim IDs are decimal strings of the input list indices. Each path is a list of
claim IDs in traversal order, and each conflict is a pair of claim IDs. Evidence
contains the original selected claim objects; `evidence_ids` maps them to IDs in the same order. Invalid claims are ignored.
Contradictions between explicit positive and negative predicates, and differing
positive values of the limited single-valued predicates in the module, cause
abstention; other differences are not assumed contradictory.

The optional model receives triples, paths and the question. A generated
answer must cite a complete selected path and reproduce its final positive
object or the final triple as a sentence. Otherwise the fallback lists the
edges. The engine abstains at the traversal cap, on conflicts or with no
evidence. These checks do not establish that a predicate correctly interprets
its source or that a selected path answers the question.
