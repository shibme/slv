# Backlog

This feature was begun in the first version of SLV, which was written in Go, and never finished. Its code
is gone, but not the idea. It can be built in Rust.

The old code is still in the history. `7bdf15a` is the last commit with it, for example:

```bash
git show 7bdf15a:internal/core/settings/settings.go
```

## Rules for a team: `settings.yaml` in a profile

**The goal:** a team decides in its profile what people may do, for example create environments or share
vaults.

**What there was:** SLV downloaded `settings.yaml` together with `environments.yaml`, and could read it
(`internal/core/settings`). No command ever looked at it. The fields were `allowChanges`,
`allowCreateEnv`, `allowCreateGroup`, `allowGroups`, `allowVaultSharing` and `syncInterval`.

**To decide first:**

- What does each rule allow? There are no groups yet, for example.
- What applies without the file, or without one of the fields? A missing field meant "not allowed".
  That would lock out every team that exists today.
- Do the rules guide or protect? Everyone who can write to the repository can also change the file, and
  older versions of SLV ignore it. So it can prevent mistakes, but it can't stop anybody.
- Which one wins, `syncInterval` or `--sync-interval`?

**Watch out:** the file is optional. If it can't be fetched, the environments still have to be updated.
