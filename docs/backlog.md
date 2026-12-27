# Backlog

Two features were begun in the first version of SLV, which was written in Go, and never finished. Their
code is gone, but not the ideas. Each one can be built on its own, in Rust.

The old code is still in the history. `7bdf15a` is the last commit with it, for example:

```bash
git show 7bdf15a:internal/api/api.go
```

## A web interface: `slv web`

**The goal:** people manage vaults, environments and profiles in the browser, on their own computer.

**What there was:** a hidden command that started a server on port 47474, or on the next free one. It
printed an address with an access key in it. Behind it was an API with 14 endpoints (`internal/api`) to
list, open and create vaults, add secrets, create environments, register your own, and create and
activate profiles.

**What was missing:** the page itself, and everything else that `slv tui` can do, such as deleting
secrets or changing who can read a vault.

**What to do differently:**

- The server listened on all networks. It must only be reachable from the same computer, so it has to
  listen on `127.0.0.1`.
- It opened vaults in any folder that a request named. It should stay in the folder where it was
  started.
- The address was `local.slv.sh`. That only works as long as this name leads to `127.0.0.1`, so whoever
  controls the name controls where the access key goes.
- Values have to stay hidden until somebody asks for one, as in `slv tui`.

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
