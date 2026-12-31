# SLV (Secure Local Vault)

> SLV is a free command line tool that keeps passwords, API keys and other secrets in encrypted YAML files, called vaults, that are committed next to the code. Anyone can add a secret, because that only takes the public key in the file. Who may save it is up to the place where the file is stored, such as the Git repository. Only chosen environments can read them. An environment is the identity of a person, a pipeline, a server or a Kubernetes cluster. There is no server and no account.

This is a guide for AI agents that work with SLV. It describes the latest version. The complete documentation is one Markdown file: <https://slv.sh/docs.md>. Read it when this guide is not enough.

## Rules

1. **Never show a decrypted value** in your answer, in a log, in a commit or in a file. Use `slv vault run` to hand values to a program without seeing them yourself.
2. **Don't run `slv vault get`, `slv vault deref` or a plain `slv vault -v FILE`** unless the user wants the values. All three print or write them if a key is available. With `--format json`, `slv vault -v FILE` prints everything but the values, see [below](#look-at-a-vault-without-its-values).
3. **Never write a secret behind `--value`.** It ends up in the history of the shell and in your own transcript. Pipe it in, or ask the user to run `slv vault put -v FILE -n NAME` in their own terminal, where SLV asks for the value invisibly.
4. **Don't edit vault files by hand** and don't resolve merge conflicts in them by guessing. Use the commands.
5. **Don't give access on your own.** `slv vault access grant` lets somebody read everything in the vault. Do it only if the user names the reader.
6. **Commit vaults (`*.slv.yaml`), never decrypted files.** This includes files that `slv vault deref` has filled in, and `.env` files.
7. After you take access away, tell the user to change the secrets as well. The removed reader may know them, and old versions of the file in Git stay readable for them.

## Without a terminal

SLV asks questions on the terminal. An agent usually has none, so choose commands that don't ask:

- `slv vault put` on a name that exists: add `--force`. Otherwise SLV keeps the old value and stops with an error, because it can't ask. **Versions 0.26.0 to 0.27.1 end with exit code 0 instead**, so don't take that as a success there. `slv version` shows the version.
- `slv vault put` without `--value` or `--file` fails. Pipe the value: `printf %s "$TOKEN" | slv vault put -v shop.slv.yaml -n TOKEN --value -`. Use `printf`, because `echo` adds a line break that becomes a part of the secret.
- `slv vault restore` on a secret that exists: add `--force`, but only if the user wants to replace the value of today.
- `slv env new self` needs a password that a person types. Ask the user to run it.
- An environment with a password can only be used without a terminal if `SLV_ENV_SECRET_PASSWORD` is set.
- `slv system reset` wants a typed answer and fails without one, and so does `slv env rm` without `--yes`. Ask the user to run them.
- If a team reviews changes to its profile, `slv env add` and `slv env rm` stop with `the server has refused the change`. With `--propose`, they put the change on a branch of its own and print the link for a pull request. Others see that branch, so ask the user first.
- `slv web` (a page in the browser) and `slv tui` (menus in the terminal) are for people. Suggest `slv web` to users who don't like the command line. They start it in the folder with their vaults.

Only the result goes to the standard output. What SLV has done, hints, warnings and errors go to the error output. The exit code says what kind of problem there is:

- `0`: done, or there was nothing to do.
- `1`: something went wrong, and the message says what. Also if the answer to a question was no, or if nobody could answer it. Then nothing has changed.
- `2`: the command isn't right, such as an unknown option.
- `3`: something that the command names doesn't exist. `slv vault rm` removes nothing then, not even the other names.
- `4`: there is no key, it doesn't open the vault, or the password is wrong or missing.

`slv vault run` ends with the exit code of the program, or with 125 to 127 if SLV can't start it. The program takes the place of SLV, so whoever stops this process stops the program. Up to version 0.33.0, that can end SLV and leave the program running with the secrets. Up to version 0.32.0, every problem has the code 1, and `slv vault rm` reports success even if the name doesn't exist.

If SLV warns that a vault contains the values of a Kubernetes secret in plain text, tell the user to change these secrets. Everyone who has the file knows them.

## Look at a vault without its values

Names of secrets are not encrypted. Encrypted values are single lines of several thousand characters, so don't read the whole file into your context. These commands take no key and print no value:

```bash
slv vault -v shop.slv.yaml --format json | jq -r '.secrets[].name'            # names of the secrets
slv vault -v shop.slv.yaml --format json | jq -r '.readers[] | .name // .publicKey[:30]'   # who can read it
slv vault list --recursive --details        # all vaults below this folder, with numbers of secrets and readers
yq '.spec.slvData | keys' shop.slv.yaml     # names of the secrets, for version 0.32.0 and before
```

Names can have letters, digits, `_`, `-` and `.`. For environment variables, use only `A-Z`, digits and `_`.

## Everyday commands

```bash
# Create a vault. At least one reader is needed: the user of this computer, names from the profile, or a public key
slv vault new -v shop.slv.yaml --env-self -s ci -k SLV_EPK_...

# Add or replace a secret (takes no key)
printf %s "$TOKEN" | slv vault put -v shop.slv.yaml -n TOKEN --value - --force
openssl rand -hex 32 | tr -d '\n' | slv vault put -v shop.slv.yaml -n SESSION_KEY --value -
slv vault put -v shop.slv.yaml --file .env             # import YAML, JSON or .env, one level of names, values as they are written

# Use secrets without seeing them: each one becomes an environment variable of the program
slv vault run -v shop.slv.yaml -- npm test
slv vault run -v infra.slv.yaml --prefix TF_VAR_ -- terraform plan
slv vault run -v shop.slv.yaml -- sh -c 'curl -fsS -H "Authorization: Bearer $TOKEN" https://api.example.com/me'

# Remove a secret
slv vault rm -v shop.slv.yaml -n OLD_KEY

# Who has changed what, and when, from the Git repository. Takes no key, and only shows values that are plain text anyway
slv vault history -v shop.slv.yaml
slv vault history -v shop.slv.yaml -n API_KEY --format json

# Bring back an old value without seeing it. `~1` stands for the commit before, which still has a secret that was removed
slv vault restore -v shop.slv.yaml -n API_KEY --commit 7d1df9b --force

# Move the texts of a config file into the vault, leave {{SLV.shop.db__password}} behind, and fill them in later.
# Comments, numbers and the order stay. --preview shows the result, which has no secrets in it for `ref`, but all of them for `deref`
slv vault ref -v shop.slv.yaml --file config.yaml
slv vault deref -v shop.slv.yaml --file config.yaml

# Readers
slv vault access grant -v shop.slv.yaml -s prod
slv vault access rm -v shop.slv.yaml -s bob@example.com

# Environments of the team
slv env ls
slv env new service direct --name ci --tags build      # prints a new secret key: let the user run it
```

`-s` finds parts of words in names, emails, tags and types: `-s prod` also matches `non-prod`. Check with `slv env ls -s prod` first.

## Which key SLV uses

The first one that is set: `SLV_ENV_SECRET_KEY` (starts with `SLV_ESK_`), `SLV_ENV_SECRET_BINDING` (starts with `SLV_ESB_`), the environment that is registered on the computer, and in Kubernetes the secret `slv`. Adding secrets, removing secrets and creating vaults takes none of them.

## Prefixes

| Prefix | What it is | May be shown or committed? |
|---|---|---|
| `SLV_ESK_` | Secret key of an environment | **Never** |
| `SLV_ESB_` | Secret key, locked with a password or a cloud key | Not if a password locks it |
| `SLV_EPK_` | Public key of an environment | Yes |
| `SLV_EDS_` | Definition of an environment: name, email, tags, public key | Yes, within the team |
| `SLV_VPK_`, `SLV_EWK_`, `SLV_VSS_` | Public key, wrapped keys and encrypted values in a vault | Yes |

## Common messages

- `SLV has no key on this computer` (before: `environment access not configured`): set one of the variables above, or let the user create an environment.
- `this environment can't read the vault` (before: `vault is not accessible by the environment`): this key is not a reader. Somebody with access has to run `slv vault access grant`.
- `the environment is locked with a password, and nobody is there to type it` (before: `password not set`): set `SLV_ENV_SECRET_PASSWORD`, or use a plain or cloud key.
- `... is already in ...`: SLV would replace a secret. Add `--force` if the user wants that.
- `..., because nobody has confirmed it`: the command needs a typed answer. Ask the user to run it.
- `older changes are missing`: the repository was cloned without its past. The message names the command that gets it.
- `there is no active profile`: `-s` needs a profile. Use `-k` with a public key, or let the user create a profile.
- `no environment of the profile ... fits ...`: run `slv profile sync` and look with `slv env ls`.
- `... is not in the profile ..., and only its environments get access`: a rule of the team. Don't get around it, and don't add the environment to the profile yourself: only a person can find out whose key it is.

## Pipelines and Kubernetes

GitHub Actions, for all steps that follow:

```yaml
- uses: amagioss/slv@v0
  with:
    vault: deploy.slv.yaml
    env-secret-key: ${{ secrets.SLV_ENV_SECRET_KEY }}
```

A vault file is also a Kubernetes resource (`apiVersion: slv.sh/v1`, `kind: SLV`). The operator turns it into a `Secret` with the same name in the same namespace:

```bash
slv vault access grant -v shop.slv.yaml --env-k8s
slv vault update -v shop.slv.yaml --name shop --k8s-namespace web
kubectl apply -f shop.slv.yaml
```

## Links

- [Complete documentation](https://slv.sh/docs.md): ideas, every command and option, security, Kubernetes, messages
- [The same as a web page](https://slv.sh/docs/): with a search and interactive examples
- [Source code](https://github.com/amagioss/slv): Rust, MIT license
- [Releases](https://github.com/amagioss/slv/releases): programs, packages, the C library and checksums
