# Relationship extraction

`claims.extract(config, documents)` returns explicitly supported relationships.
Each document has a citation dictionary, title, text, and weight. Each result
contains subject, predicate, object, citation, field, quote, method, and start/end
UTF-8 byte offsets into that field. The end offset is exclusive. Weight is
accepted but does not affect extraction or ordering.

When configured, the existing life AI completion endpoint proposes claims;
each proposal must quote a single supplied field containing both endpoints.
Local pattern matching also recognizes pipe-delimited triples, selected English
and Korean prose, and owner labels. This is extraction, not verification: a
quoted relationship can itself be false, and model predicates may be incorrect.
No relationships are inferred across documents. Processing is bounded to the
first 20 documents, 16,000 characters per field, and 200 returned claims; the
completion request is also subject to life AI's request and timeout limits.
