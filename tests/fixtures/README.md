# Files from the first versions of SLV

SLV was written in Go up to version 0.25. These files were made with it, and the tests make sure
that every version can still read them. Don't make them anew with a later version, because then
they would prove nothing.

**The private keys and passwords in here are public. Never use them for anything else.**

- `keys/keys.json`: classic and post-quantum keys of environments and vaults, one from a password,
  and one that must not be shown.
- `vaults/`: a classic vault with two readers and a large value, a post-quantum one with hashes and
  a namespace, and one that belongs to the references in `app.yaml`. `vaults.json` has the values
  to expect.
- `environments/environments.json`: definitions (`SLV_EDS_…`) with and without a binding
  (`SLV_ESB_…`), and the secret keys in them.
- `manifests/`: the environments of a profile, and the own environment of a user.
- `providers/offline_rsa.json`: a binding that was made with the public key of a key service.
- `keystore/keystore.json`: a value as it is stored on computers without a keychain.
