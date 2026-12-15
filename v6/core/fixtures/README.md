# V5 archive fixtures

These are synthetic test data produced using the V5 Python envelope writer
and Python's ZIP writer. The key is byte `0x10` repeated 32 times,
the salt is bytes 0–15, and the nonce prefix is bytes 16–23. No live save
file or personal metadata was used.

Both use a Deflate-compressed schema 1 manifest and a stored, opaque
placeholder for the nested archive. `v5-preview.enc` has the normal target
path. `v5-unsafe-archive.enc` uses a parent traversal component in both the
ZIP member name and manifest. Previewing checks that this input is rejected
even though the envelope authenticates.

`v5-unmatched-inner-digest.enc` has a valid outer envelope and a deliberately
incorrect manifest SHA-256 for its stored archive. The metadata preview can
open it, while explicit embedded digest verification fails.

`v5-file-payload.enc` and `v5-unsafe-payload.enc` contain Python-generated
gzip-compressed tar payloads with matching embedded digests. The first
contains a Unicode save name under `payload/`. The second contains a
parent traversal component inside the nested tar. Only the full Windows
layout check distinguishes these cases.
