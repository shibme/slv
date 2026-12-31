# Backlog

Ideas that somebody has thought about, but not built yet.

## More rules for a team: `settings.yaml` in a profile

**What there is:** `accessOnlyForTeam`, with `block` or `warn`. The names and values are in
`crates/slv-core/src/settings.rs`, and everything that gives access to a vault asks
`profiles::check_new_readers` first.

**What could follow,** one after another:

- **`updateIntervalMinutes`:** how old the copy of a profile may get on every computer. The shorter time
  wins, this one or `--sync-interval`. With `accessOnlyForTeam`, SLV already gets the newest list before
  somebody gets access. So this is only about the rest, such as `slv env ls`.
- **A minimum version of SLV:** whoever has an older one is told to update. Versions from before that rule
  don't know it.
- **Changes to the profile only with a review:** a Git server can enforce that itself with a protected branch.
  SLV then offers to put a change on a branch of its own. A rule could make SLV do that in any case, for teams
  whose server can't protect a branch. Until then, everybody has to think of `--propose` there.

**What applies to all of them:**

- Without the file, or without a certain rule in it, everything is allowed. Otherwise, an update of SLV would
  lock out teams that exist today.
- The rules prevent mistakes, but they can't stop anybody. Everyone who can write to the repository can also
  change the file, and older versions of SLV ignore it.
- Nobody should believe in a rule that doesn't work. So a wrong value is an error, and an unknown name leads
  to a warning.
- The file is optional. If it can't be fetched, the environments still have to be updated.

The first version of SLV, which was written in Go, had a file with this name too, but no command ever looked at
it. Its fields were `allowChanges`, `allowCreateEnv`, `allowCreateGroup`, `allowGroups`, `allowVaultSharing` and
`syncInterval`:

```bash
git show 7bdf15a:internal/core/settings/settings.go
```
