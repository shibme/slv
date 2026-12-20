# Static Compatibility Fixture Corpus

Fixtures in `corpus/` are static test inputs used by the Rust core, CLI, TUI,
shared-library, and Kubernetes tests.

**These contain test-only private keys and passwords. Never use them for real data.**

Coverage:

- `keys/keys.json` — ECC/PQ environment and vault keys, password-derived key, restricted key serialization.
- `vaults/*.slv.yaml` — ECC vault (plaintext + encrypted + large multi-chunk secret, shared with second accessor), PQ hashed vault with namespace, ref/deref source vault + file.
- `vaults/vaults.json` — expected plaintexts, hashes/lengths, raw sealed/wrapped secret strings.
- `environments/environments.json` — environment defs (`SLV_EDS_*`) and password binding (`SLV_ESB_*`) + recovered secret key.
- `keystore/keystore.json` — local keystore fallback payload/encrypted bytes derived from `SHA-512(id)` seed.
