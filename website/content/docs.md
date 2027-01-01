# SLV documentation

SLV (Secure Local Vault) keeps passwords, API keys, certificates and other secrets in encrypted files that live next to your code. Anyone can add a secret. Only the people, pipelines, servers and clusters that you choose can read it. There is no server to run and no account to create.

This is the whole documentation in one document: the ideas behind SLV, every command, and what happens inside. The examples use the same names everywhere: Alice and Bob are people in a team, `ci` is their pipeline, and `prod` is their production cluster.

| You want to | Go to |
|---|---|
| Try SLV on your computer | [Your first vault](#your-first-vault) |
| Click instead of type | [Web interface](#web-interface) |
| Share secrets with your team | [Profiles](#profiles) |
| Let people add secrets that they can't read | [Write without access](#write-without-access) |
| See who has changed a secret, or get an old value back | [See what has changed](#see-what-has-changed) |
| Use secrets in a pipeline or a container | [Pipelines and containers](#pipelines-and-containers) |
| Get secrets into a cluster | [Kubernetes](#kubernetes) |
| Know how safe it is | [Security](#security) |
| Look up a command | [Commands](#commands) |
| Understand a message | [Messages and what to do](#messages-and-what-to-do) |
| Let an AI agent use SLV | [Work with an AI agent](#work-with-an-ai-agent) |

## The idea

SLV rests on a few simple ideas. Knowing them makes every command in the rest of this document feel obvious.

### Why SLV exists

Every application needs secrets, and secrets spread: into chat messages, CI settings, cloud consoles and `.env` files on laptops. After a while, nobody can say where a password is used, who has seen it, or which version of the code needs which value.

A central secret server solves part of this. It also adds a system that must be online, secured, paid for and asked for permission before anything can start.

SLV goes another way. It encrypts a secret for exactly those who need it. The encrypted file then travels with the code, through the same branches, reviews and deployments. All that is left to protect is one small key for each reader.

### How it works in one minute

SLV has three parts:

- An **environment** is an identity that can read secrets: a person on their computer, a pipeline, a server, a cluster. Each has its own pair of keys. Everyone may know the public key. The secret key stays with its owner.
- A **vault** is a file, such as `shop.slv.yaml`. It holds encrypted secrets and the list of its *readers*, the environments that can open it. You commit it like any other file.
- A **profile** is an address book. It holds the names and public keys of your team's environments, so that you can write `prod` instead of a long key.

To add a secret, SLV only needs the public key that is written in the vault. That is why anyone can add one, even people who can't read any of them.

<!-- widget: access -->

### Write without access

You don't need access to a vault to put a secret into it. A developer can add the password of a new database to the production vault, and a supplier can send you a key in a pull request. Neither of them can read what else is in there. Once their own secret is encrypted, they can't even read that one again.

There are three questions about every secret, and something else decides about each of them:

| | Who can | What decides |
|---|---|---|
| Encrypt it | Everyone | Nothing. The public key is in the file |
| Save it in the vault | Whoever may change the file | The place where the file is stored |
| Read it | Only the readers of the vault | The secret key of a reader |

SLV has no list of people who may write. It leaves that to the place where you keep the file, with the rules that you already have there:

| Where the vault is | What decides who may change it |
|---|---|
| Git | Write access to the repository, protected branches and reviews |
| Kubernetes | The roles of the cluster (RBAC), for the resource `slvs.slv.sh` |
| A folder on a computer or a server | The owner and the permissions of the file |
| A web server | Whoever may put files there. SLV only reads from it |

On GitHub, for example, you can choose who has to agree to every change of a vault. Turn on "Require review from Code Owners" for the branch, and name them in `.github/CODEOWNERS`:

```
*.slv.yaml  @example/security
```

> [!WARNING]
> Whoever may change the file can also replace or remove a secret, although they can't read it. They could even exchange the key of the vault, so that they can read what is added later. So protect this place as well as your code. [What SLV protects against](#what-slv-protects-against) says more about it.

### Principles

These decisions shape everything in SLV:

1. **Secrets belong to the code that uses them.** A vault is branched, reviewed and rolled back together with the code. The password that version 2.4 needs is in version 2.4.
2. **Writing and reading are different rights.** Whoever can change the file can add or replace a secret. Reading takes the key of an environment on the list.
3. **Access is mathematics, not a setting.** No service decides who may read. An environment can open a vault because the key of the vault was encrypted for it, and for no other reason.
4. **Every reader has a key of its own.** People, pipelines and clusters never share one, so you can remove one reader without touching the others.
5. **Nothing stands in the middle.** SLV is one program and some files. It needs no server, no account and no network, so it also works on a plane and in networks that are cut off from the internet.
6. **One format everywhere.** The file on your computer is also the resource that you apply to Kubernetes. Nothing is converted on the way.
7. **Safe without extra effort.** New keys resist quantum computers. Programs that SLV starts never see the key of the environment. A vault can't lose its last reader.
8. **Honest about limits.** A vault hides values, not names, and it can't make anyone forget what they have read. The next section and [Security](#security) spell out what that means.

### What SLV does not do

- **It does not change passwords where they are used.** Change the password in the database or at the provider first, then put the new value into the vault.
- **It does not hide names.** Everyone who sees the file can read the names of the secrets, the public keys of the readers, and when each value was encrypted.
- **It does not log who reads a secret.** Reading happens on the reader's own machine.
- **It does not decide who may change a vault,** and it doesn't prove who wrote a value. The [history](#see-what-has-changed) shows the names in the commits, and anyone can write any name there. Both are up to the place where the file is stored, for example with protected branches, reviews and signed commits. See [Write without access](#write-without-access).
- **It can't take back what somebody has already read.** When someone leaves, remove their access and change the secrets. See [Somebody leaves](#somebody-leaves).

### How SLV compares

| | SLV | Secret server | File with a shared password |
|---|---|---|---|
| Works without a server and offline | Yes | No | Yes |
| Secrets are versioned with the code | Yes | Separately | Yes |
| Shows who has changed which secret | Yes, from Git | Yes | No |
| People can add secrets that they can't read | Yes | With a policy | No |
| Every reader has a key of its own | Yes | Yes | No |
| Creates credentials that expire | No | Often | No |
| Logs every read | No | Yes | No |

Choose a secret server if you need credentials that expire by themselves, or a log of every read. The two also work together: an SLV vault can hold the credential that your application uses to sign in to that server.

## Get started

Install SLV, then create your first vault. It takes about five minutes.

### Install

<!-- tabs -->

**Homebrew**

```bash
brew install --cask amagioss/slv/slv
```

This also sets up completion for your shell.

**Linux and macOS**

```bash
curl -fsSL https://slv.sh/scripts/install.sh | sh
```

The script puts `slv` into `~/.slv/bin` and tells you how to add that folder to your `PATH`. Set `SLV_INSTALL` to use another folder. It needs `curl`, and `unzip` or `7z`.

**Windows**

```powershell
irm https://slv.sh/scripts/install.ps1 | iex
```

The script puts `slv.exe` into `.slv\bin` in your user folder and adds that folder to your `PATH`.

**Linux packages**

Every [release](https://github.com/amagioss/slv/releases) has packages for Debian and Ubuntu (`.deb`), Fedora and Red Hat (`.rpm`) and Alpine (`.apk`), each for `amd64`, `arm64` and `armv7`.

```bash
curl -fsSLO https://github.com/amagioss/slv/releases/latest/download/slv_linux_amd64.deb
sudo dpkg -i slv_linux_amd64.deb
```

On Fedora and Red Hat, install the `.rpm` with `sudo dnf install ./slv_linux_amd64.rpm`, and on Alpine the `.apk` with `apk add --allow-untrusted slv_linux_amd64.apk`. The packages are not signed. Compare them with `slv_checksums.txt` of the same release if you want to be sure that nothing went wrong on the way.

**Container**

```bash
docker run --rm ghcr.io/amagioss/slv version
```

The image holds nothing but the `slv` program and root certificates, for `amd64` and `arm64`. See [Containers](#containers).

**Source**

```bash
git clone https://github.com/amagioss/slv.git
cd slv
cargo build --release -p slv-app
./target/release/slv version
```

This takes Rust and two more tools, see [Build and test](#build-and-test).

<!-- /tabs -->

Check that it works:

```bash
slv version
```

SLV is a single file without dependencies. It runs on macOS (11 or later on Apple silicon, 10.14 or later on Intel), on Linux (64-bit x86 and ARM, 32-bit ARMv7) and on Windows (64-bit x86 and ARM). Every release has a list of checksums, `slv_checksums.txt`. The install scripts compare the download with it. If you download a file yourself, do the same.

This document describes the latest version. Where an older one behaves differently, it says so.

#### Install a certain version

Replace `<VERSION>` with a number from the [releases](https://github.com/amagioss/slv/releases), without the `v` in front.

```bash
curl -fsSL https://slv.sh/scripts/install.sh | sh -s v<VERSION>
```

```powershell
$v="<VERSION>"; irm https://slv.sh/scripts/install.ps1 | iex
```

#### Complete commands with Tab

Homebrew sets this up for you. Otherwise, add one line to the startup file of your shell:

<!-- tabs -->

**zsh**

```bash
source <(slv completion zsh)
```

**bash**

```bash
eval "$(slv completion bash)"
```

**fish**

```bash
slv completion fish | source
```

**PowerShell**

```powershell
slv completion powershell | Out-String | Invoke-Expression
```

**Elvish**

```bash
eval (slv completion elvish | slurp)
```

<!-- /tabs -->

`Tab` then completes commands and options, and also names: vaults in this folder and below, the secrets in a vault, the commits that have changed them, environments and profiles. It doesn't need your key for that.

To take access away, it only suggests those who have it. If no name finds somebody alone, such as a person who has already left the profile, type `-k` and press `Tab`. It suggests the public key, along with the name if SLV knows it.

### Your first vault

**1. Create your own environment,** with your name and email instead of Alice's. SLV asks for a password that protects your key. It needs at least 10 characters with an uppercase letter, a lowercase letter, a digit and a special character.

```bash
slv env new self --name alice --email alice@example.com
```

SLV prints a *secret binding* that starts with `SLV_ESB_`. Save it in your password manager together with the password. The two let you use this environment on another computer, and nobody can recover them for you.

**2. Create a vault that you can open.**

```bash
slv vault new -v shop.slv.yaml --env-self
```

**3. Add a secret.** Type or paste the value, which stays invisible, then press Enter three times.

```bash
slv vault put -v shop.slv.yaml -n DATABASE_URL
```

**4. Read it back.** SLV asks for your password and offers to remember it in the keychain of your system.

```bash
slv vault get -v shop.slv.yaml -n DATABASE_URL
```

**5. Start your program with it.** Every secret in the vault becomes an environment variable, only for this one program.

```bash
slv vault run -v shop.slv.yaml -- npm start
```

**6. Commit the vault.** The values in it are encrypted.

```bash
git add shop.slv.yaml
git commit -m "Add the shop's secrets"
```

> [!TIP]
> Prefer to click? `slv web` does all of this [in your browser](#web-interface), and `slv tui` [in your terminal](#terminal-interface).

### Let somebody else read it

Bob from your team runs `slv env new self --name bob` as well, and sends you the public key, which starts with `SLV_EPK_`. It is not secret, so a chat message is fine. You give it access and commit the vault again:

```bash
slv vault access grant -v shop.slv.yaml -k SLV_EPK_...
```

With more than a few people, keep the keys in a [profile](#profiles) and use names instead.

## Environments

An environment is an identity that can read secrets, and the pair of keys that proves it. Create one for every person, pipeline, server and cluster.

### What belongs to an environment

| Part | Starts with | Who may see it |
|---|---|---|
| Public key | `SLV_EPK_` | Everyone. It is used to give the environment access. |
| Secret key | `SLV_ESK_` | Only the environment itself. It opens vaults. |
| Secret binding | `SLV_ESB_` | Depends on the lock, see below. It is the secret key, locked with a password or a cloud key. |
| Definition | `SLV_EDS_` | Your team. It is the name, email, tags, type and public key in one string. |

The name, the email and the tags are there for people and for [search](#find-environments). The type is `user` for people and `service` for machines.

### A person

Everyone creates an environment for themselves, on their own computer:

```bash
slv env new self --name alice --email alice@example.com --tags backend
```

It is registered on this computer as *self*. From then on, SLV uses it whenever it has to open a vault, and `--env-self` stands for it in other commands.

- A computer has one self. Creating another replaces it, after a question.
- The secret key is encrypted with your password. SLV never stores the key itself.
- The first time you use it, SLV offers to save the password in the keychain of macOS, the Credential Manager of Windows or the secret service of Linux.
- `slv env show self` shows it again, including the secret binding.

**To use it on another computer,** register the definition there and enter the secret binding when SLV asks for it. The password stays the same.

```bash
slv env set-self --env-def SLV_EDS_...
```

**If you lose the password or the binding,** the environment is gone for good. Create a new one and ask somebody with access to grant it to your vaults. This is what a [root environment](#the-root-environment) is for.

### A machine with a plain key

The quickest way for a pipeline or a server:

```bash
slv env new service direct --name ci --tags build
```

SLV shows the secret key once and does not keep it. Save it as a protected variable named `SLV_ENV_SECRET_KEY` where the machine runs, for example as a GitHub Actions secret. If a script creates the environment, `--format json` makes it easy to [take out the key](#data-for-scripts).

### A machine with a cloud key

A stored key can leak. If the machine runs in a cloud, let its key management service lock the secret key. SLV encrypts the key with your cloud key and gives you a secret binding. To open it, the machine needs permission to use the cloud key, which it gets from its role. Nothing secret is left to store, so the binding may sit in plain configuration.

<!-- tabs -->

**AWS KMS**

```bash
slv env new service aws --name prod --tags cluster \
  --arn arn:aws:kms:us-east-1:111122223333:key/1234abcd-12ab-34cd-56ef-1234567890ab
```

- Use the ARN of the key itself. Aliases are not accepted.
- You need `kms:DescribeKey` and `kms:Encrypt` to create the environment. The machine needs `kms:Decrypt`.
- Credentials come from the usual AWS places: variables, profiles with or without single sign-on, web identity tokens, and the roles of containers and instances. The region is part of the ARN.

**Google Cloud KMS**

```bash
slv env new service gcp --name prod --tags cluster \
  --resource-name projects/PROJECT/locations/global/keyRings/RING/cryptoKeys/KEY
```

- You need permission to encrypt with the key, and the machine needs permission to decrypt.
- Credentials come from the file in `GOOGLE_APPLICATION_CREDENTIALS`, then from `gcloud auth application-default login`, then from the metadata server of the machine. Workload identity works in both forms.

**Azure Key Vault**

```bash
slv env new service azure --name prod --tags cluster \
  --vault-url https://NAME.vault.azure.net/ --key-name KEY
```

- The address must end with a slash. The key must be an RSA key. SLV uses RSA-OAEP-256.
- Add `--key-version` to use a fixed version instead of the latest.
- SLV tries the environment variables of a service principal, workload identity, managed identity, the Azure CLI, the Azure Developer CLI and Azure PowerShell, in this order. Set `AZURE_TOKEN_CREDENTIALS` to `prod`, `dev` or the name of one credential to limit this.

<!-- /tabs -->

On the machine, set the binding and nothing else:

```bash
export SLV_ENV_SECRET_BINDING=SLV_ESB_...
```

#### Create one without access to the cloud

If you have the public half of an RSA key from the KMS, you don't need any permission to create the environment. Pass the file, or the text in PEM format:

```bash
slv env new service aws --name prod --rsa-pubkey kms-public.pem \
  --arn arn:aws:kms:us-east-1:111122223333:key/1234abcd-12ab-34cd-56ef-1234567890ab
```

The key must allow decryption with RSA-OAEP and SHA-256. For Google Cloud, add the version to the resource name: `…/cryptoKeys/KEY/cryptoKeyVersions/1`.

### Which key SLV uses

To open a vault, SLV takes the first of these that is set:

1. The secret key in `SLV_ENV_SECRET_KEY`
2. The secret binding in `SLV_ENV_SECRET_BINDING`
3. The environment that is registered on this computer
4. In a Kubernetes pod, the key or binding in the secret `slv`, see [Kubernetes](#kubernetes)

If one of them is set but wrong, SLV stops with an error instead of trying the next.

If a binding is locked with a password, SLV takes the password from `SLV_ENV_SECRET_PASSWORD`, then from the keychain, and then asks for it. It only looks into the keychain and asks when a person is at the terminal.

### Pass on an environment

`slv env new` prints a definition that starts with `SLV_EDS_`. It is the easiest thing to send to whoever looks after your profile. Anyone can look inside:

```bash
slv env show --env-def SLV_EDS_...
```

For your own computer, SLV leaves the secret binding out of the definition. For a machine with a cloud key, the binding is part of it, which is fine, because only the cloud key can open it.

> [!WARNING]
> Older versions share the binding of your own computer. Up to version 0.28.0, the terminal interface puts it into the definition. Up to version 0.31.1, it gets into the profile if you add your environment while you create it, for example with `slv env new self --add`. Whoever has it can try to guess your password, on their own computer and as often as they like.
>
> The command above shows if there is a binding in a definition, and `slv env ls` shows it for everybody in the profile. If yours is there and your password is not a long one, create a new environment, and treat the old one as if [somebody leaves](#somebody-leaves).

### Classic keys

New environments and vaults use keys that resist quantum computers. Add `--ecc` for classic keys, which are much shorter. See [Post-quantum or classic](#post-quantum-or-classic) for the difference.

```bash
slv env new service direct --name tiny-device --ecc
```

## Vaults

A vault is a YAML file with encrypted secrets. Most of your work with SLV happens here.

### Anatomy of a vault

<!-- widget: anatomy -->

```yaml
# This file is managed by SLV. Please avoid editing this file manually.
apiVersion: slv.sh/v1
kind: SLV
metadata:
    annotations:
        slv.sh/version: v0.27.1
    creationTimestamp: "2026-12-26T17:45:11Z"
    name: shop
spec:
    slvConfig:
        publicKey: SLV_VPK_AEAVMAAAAIY2...
        wrappedKeys:
            - SLV_EWK_AFCWWL75E4AC...
            - SLV_EWK_AFCWWL75E4AD...
    slvData:
        DATABASE_URL: SLV_VSS_AFLGWL75E4DE...
        LOG_LEVEL: info
```

- **`publicKey`** is the public key of the vault. Every new value is encrypted with it, which is why adding a secret takes no other key.
- **`wrappedKeys`** are the readers. Each entry is the secret key of the vault, encrypted for one environment.
- **`slvData`** holds the values. Encrypted ones start with `SLV_VSS_`. Everything else is stored as [plain text](#store-a-value-as-plain-text).
- **`metadata.name`** is the name of the vault. It is used in [references](#keep-secrets-out-of-configuration-files) and in Kubernetes. It is the file name, unless you set another.

The whole file is a valid Kubernetes resource of the kind `SLV`.

### Create a vault

```bash
slv vault new -v shop.slv.yaml --env-self -s prod
```

A vault needs at least one reader. There are four ways to name them, and you can combine them:

| Option | Reader |
|---|---|
| `--env-self` | You, with the environment that is registered on this computer |
| `-s`, `--env-search` | Every environment in the [profile](#profiles) that matches a word |
| `-k`, `--env-pubkey` | The environment with this public key |
| `--env-k8s` | The [cluster](#kubernetes) that `kubectl` is connected to |

If your profile has a [root environment](#the-root-environment), it is added as well.

The file name should end with `.slv.yaml` or `.slv.yml`. Otherwise, SLV adds `.slv.yaml`.

> [!WARNING]
> `-s` finds parts of words: `-s prod` also matches `non-prod`. Look first with `slv env ls -s prod`.

### Add and change secrets

```bash
slv vault put -v shop.slv.yaml -n API_KEY
```

This needs no key and no password. SLV asks for the value and keeps it invisible. There are other ways to pass it:

```bash
# From another program or a file
openssl rand -hex 32 | tr -d '\n' | slv vault put -v shop.slv.yaml -n SESSION_KEY --value -
slv vault put -v shop.slv.yaml -n TLS_KEY --value - < server.key

# As an option. The value ends up in the history of your shell.
slv vault put -v shop.slv.yaml -n REGION --value eu-west-1
```

If the name exists, SLV asks before it replaces the value. Press `y` for yes. Every other answer means no, and you don't need Enter. `--force` replaces the value without a question. When SLV can't ask, because there is no terminal or the value comes through `--value -`, it keeps the old value and stops with an error.

> [!WARNING]
> Versions 0.26.0 to 0.27.1 don't stop with an error. They keep the old value and end with exit code 0, as if all went well. Always add `--force` in scripts that may run with one of them.

Use letters, digits and underscores for names, so that they work as environment variables. Dots and hyphens are possible too, because Kubernetes needs names such as `tls.crt`. Nothing else is. If a vault from an older version has other names, you can still read, change and remove them.

> [!NOTE]
> A value that comes through `--value -` is stored exactly as it arrives, including a line break at the end. That is right for files, but not for passwords. `tr -d '\n'` removes it, and `printf %s` doesn't add one, unlike `echo`. [PowerShell](#in-powershell) changes more than that.

#### Import many at once

```bash
slv vault put -v shop.slv.yaml --file .env
```

SLV reads YAML, JSON and `.env` files with one level of names and values. The values stay as they are written there, so `1.10` doesn't become `1.1`. If some of the names exist, SLV asks once before it replaces them. A script gets an error instead, and nothing is imported, unless you add `--force`. Without `-n` and `--file`, you can paste the content instead.

In `.env` files, SLV follows the rules that most tools have in common:

- A `#` after a space starts a comment, and spaces around a value don't count. If a value has one of these in it, or more than one line, put it into quotes.
- In single quotes, everything stays as it is. In double quotes, `\n`, `\r`, `\t`, `\"`, `\\` and `\$` stand for one character.
- `$NAME` and `${NAME}` become the value of that name, if it is in capital letters and further up in the same file. This doesn't happen in single quotes, or if you write `\$`.

#### Store a value as plain text

Some settings are not secret, but it is handy to keep them together:

```bash
slv vault put -v shop.slv.yaml -n LOG_LEVEL --value info --plaintext
```

Everyone can read such a value without a key, in the file or with `slv vault get -v shop.slv.yaml -n LOG_LEVEL`.

In the [terminal interface](#terminal-interface), take away the mark next to `Encrypted`. SLV asks before it saves a value that everyone could read.

### Read secrets

```bash
slv vault get -v shop.slv.yaml -n API_KEY      # one value
slv vault get -v shop.slv.yaml                 # everything, as a table
slv vault get -v shop.slv.yaml --format json   # for programs: json, yaml or envar
slv vault -v shop.slv.yaml                     # names and readers, also without a key
```

The last one looks like this, here with a key:

```
shop.slv.yaml    3 values, 3 readers

NAME           VALUE                     TYPE     ENCRYPTED
API_KEY        pay-4fQ2m9LkVx7T          secret   19 Nov 2026, 16:20
DATABASE_URL   postgres://shop@db/shop   secret   02 Nov 2026, 09:41
LOG_LEVEL      info                      plain

READER   TYPE      PUBLIC KEY
alice    self      SLV_EPK_AEAU…YHFE
ci       service   SLV_EPK_AEAU…T3UW
prod     service   SLV_EPK_AEAU…V5X4
```

Under `ENCRYPTED`, a value doesn't have to be new, because SLV encrypts all of them again when somebody loses access. The [history](#see-what-has-changed) says who has changed it, and when.

Two more options help programs:

- `--base64` encodes the values. Use it for binary data together with `--format json`, because JSON can only hold text. In YAML, SLV marks such values with `!!binary`, so that other programs can read them. A single value without `--format` comes out exactly as it was put in, with a line break behind it.
- `--with-metadata` adds when a value was encrypted, and whether it is plain text. It only works with `json` and `yaml`.

The format `envar` is meant for `.env` files. Don't pass it to `eval`, because your shell would replace a `$` inside a value. Use `json` to copy values to another vault, because it has no such special characters.

On a terminal, SLV writes characters that could do something there in another way, such as `\u{1b}` for an escape. In files and pipes, every value stays as it is.

### Run a program with secrets

```bash
slv vault run -v shop.slv.yaml -- npm start
```

The program gets every value of the vault as an environment variable, next to the variables that you already have. When it ends, the secrets are gone, and the [exit code](#exit-codes) is that of the program.

- SLV keeps its own key and password to itself. The program doesn't get them.
- The program takes the place of SLV. So it gets `Ctrl+C` and other signals itself, and can finish its work before it ends. Up to version 0.33.0, a signal could end SLV and leave the program running. On Windows, SLV waits for the program instead.
- `--prefix` puts something in front of every name. With `--prefix TF_VAR_`, Terraform finds the values as its variables.
- SLV itself prints nothing, so another program can read the output. Up to version 0.32.0, there was a line before and after it.
- Without a command, SLV starts your shell with the secrets in it. Leave it with `exit`.
- For pipes and variables, start a shell yourself: `slv vault run -v shop.slv.yaml -- sh -c 'echo "$REGION" | tr a-z A-Z'`. The short form `-c "npm start"` only splits at spaces.

### In PowerShell

PowerShell changes text on its way from one program to another, and SLV can't notice that. It adds a line break at the end. The version that comes with Windows also turns letters such as `ä` into `?`, and many programs can't read the files that it writes with `>`. `cmd` leaves everything as it is, so give it every command with a `<`, `>` or `|`:

```powershell
cmd /c "slv vault put -v shop.slv.yaml -n TLS_KEY --value - < server.key"
cmd /c "slv vault get -v shop.slv.yaml --format envar > .env"
```

If you need a value in a variable, tell PowerShell first that SLV writes UTF-8. Without that, it reads every letter wrongly that isn't an English one:

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$key = slv vault get -v shop.slv.yaml -n API_KEY
```

With `slv vault run`, and when SLV asks for a value, nothing gets lost.

### Keep secrets out of configuration files

Some programs only read files. `slv vault ref` moves the values of a file into the vault and leaves references behind, so that you can commit the file:

```bash
slv vault ref -v shop.slv.yaml --file config.yaml
```

<!-- widget: references -->

```yaml
# Before
db:
    user: shop
    password: hunter2
    port: 5432
```

```yaml
# After
db:
    user: '{{SLV.shop.db__user}}'
    password: '{{SLV.shop.db__password}}'
    port: 5432
```

Before the program starts, `slv vault deref` puts the values back:

```bash
slv vault deref -v shop.slv.yaml --file config.yaml
```

- In YAML and JSON files, **every text value** moves into the vault. Numbers, dates, `true`, `false` and empty values stay. The name comes from the path, with two underscores between the steps.
- Nothing else in the file changes. Comments, the order and numbers such as `1.10` stay as they are.
- `--preview` shows the result and changes nothing.
- `-n` puts a word in front of all names. Any other kind of file moves into the vault as a whole, also a YAML file with several documents. Then `-n` is its name, and you have to set it.
- You can also write references by hand, in any text file: `postgres://shop:{{SLV.shop.db__password}}@db/shop`. References to other vaults are left alone, so you can run `deref` once for each vault.

In a YAML or JSON file, `deref` makes sure that the result can still be read, whatever is in a value. If necessary, it changes the quotes, or writes a line break as `\n`. It knows such a file by its name, also with something behind it, such as `values.yaml.tmpl`. In every other file, the value simply takes the place of the reference.

> [!NOTE]
> Some values are prepared for double quotes, such as a private key in one line with `\n` in it. If a value fits between double quotes, SLV leaves it as it is. So a Windows path such as `C:\new` would get a line break there. In YAML, put the reference in single quotes, as `slv vault ref` does. Then the value is always exact. JSON has no single quotes, so store such a path with two backslashes: `C:\\new`. `slv vault ref` warns you if a file has such a value in it.

> [!WARNING]
> After `deref`, the file holds real secrets. Do it on the machine that runs the program, and never commit the result.

### Give and take away access

```bash
slv vault access grant -v shop.slv.yaml -s ci
slv vault access rm -v shop.slv.yaml -s bob
```

Both take the same options as `slv vault new` to name environments, and both need a key that can open the vault.

- **To give access,** SLV encrypts the key of the vault for the new reader. Nothing else changes.
- **To take it away,** SLV creates a new key for the vault, encrypts every value again, and passes the new key on to everyone who is left. The removed environment can't read this version or any later one. It can still read old versions in Git, so [change the secrets as well](#somebody-leaves).
- An environment has [two public keys](#post-quantum-or-classic). To take away its access, it is enough to name one of them.
- SLV refuses to remove the last reader.
- A team can decide that [only its own environments](#give-access-only-to-your-team) get access.

> [!WARNING]
> Versions 0.26.0 to 0.27.1 also remove the [root environment](#the-root-environment) of your active profile when you take access away from somebody else. Update SLV. If one of these versions has changed a vault, look at its readers with `slv vault -v shop.slv.yaml`, and give the root environment access again if it is missing.
>
> Up to version 0.28.0, SLV only removes the key that you name. A cluster that got access once with `--ecc` and once without could still read the vault. Remove it again with the current version.

### Find, rename and remove

```bash
slv vault list --recursive --details            # every vault in this folder and below
slv vault rm -v shop.slv.yaml -n OLD_KEY        # one secret, or more with more -n
slv vault update -v shop.slv.yaml --name store  # another name for the vault
```

Removing a secret takes no key and asks no question. If one of the names doesn't exist, nothing is removed. If you have committed a secret before, you can [bring it back](#bring-back-an-old-value). After you change the name of a vault, change the references to it too.

### See what has changed

If a vault is in a Git repository, SLV shows its history: which secrets somebody has added, changed or removed, and who got access or lost it.

```bash
slv vault history -v shop.slv.yaml              # the whole vault
slv vault history -v shop.slv.yaml -n API_KEY   # only this secret
```

```
WHEN                 WHO     WHAT                           COMMIT    MESSAGE
not committed yet            Changed: DATABASE_URL
01 Dec 2026, 10:03   Alice   New key for the vault          d63a321   Bob has left the team
                             No more access for: bob
19 Nov 2026, 16:20   Bob     Changed: API_KEY               513e089   Rotate the API key
02 Nov 2026, 09:41   Alice   Created                        7d1df9b   Add a vault
                             Access for: alice, bob
                             Added: API_KEY, DATABASE_URL
```

This takes no key, so it also works for people who can't read any value. SLV only reads the repository, and it does that itself, so you don't even need Git on this computer.

- **Who and when** come from the commits. Whoever makes a commit chooses its name and its date, so this is a help and not a proof. For a proof, ask for signed commits, and [protect the branch](#write-without-access).
- **The names of readers** come from your [profile](#profiles), also if somebody has left it by now.
- **A vault keeps its history** if the file moves to another folder or gets another name.
- **`New key for the vault`** is there when somebody has lost access. All values are encrypted again then, but that doesn't count as a change.
- **`Lost in the merge …`** marks a change that the vault doesn't have any more, because a merge has taken the value of another branch.

The [web interface](#web-interface) and the [terminal interface](#terminal-interface) show the same. There, the list of secrets also says who has changed each of them last, and `h` opens the history.

#### Bring back an old value

`slv vault get` shows an old value, and `slv vault restore` puts it into the vault again:

```bash
slv vault get -v shop.slv.yaml -n API_KEY --commit 7d1df9b
slv vault restore -v shop.slv.yaml -n API_KEY --commit 7d1df9b
```

`--commit` takes an ID from the history, a tag or a branch. If a commit has removed a secret, the value is in the one before. That is the same ID with `~1` behind it, such as `7d1df9b~1`.

- **To look at an old value,** you need a key that could open the vault at that time. If the vault still has the same key as then, access today is enough. It only gets a new key when somebody loses access.
- **To bring it back,** you don't need any key as long as the vault still has the one from that time. SLV then copies the encrypted value as it is.
- **The value of today gets replaced.** SLV asks first, and tells you if that value isn't in any commit. Nobody could get it back then.
- **The readers don't change.** Only those of today can read the value. The change is in the file, so commit it like every other.

> [!WARNING]
> Whoever has lost access since then may still know the old value. SLV tells you if that is possible. [A new value](#change-a-secret) is safer.

#### If older changes are missing

Pipelines and large projects often clone a repository without its past. SLV then shows what is there, and names the command that gets the rest. In GitHub Actions, `fetch-depth: 0` for `actions/checkout` gets everything from the start.

### Read a vault from the web

Everywhere you read, the vault can be an address. SLV downloads it and opens it with your key. Use `https://`, because with `http://`, somebody on the way could replace the vault. SLV warns you about that.

```bash
slv vault get -v https://example.com/shop.slv.yaml -n API_KEY
```

Such a vault can't be changed.

## Profiles

A profile is the address book of your team. It lives in a Git repository or on a web server, and SLV keeps a copy on every computer.

### Set up a profile for your team

**1. Create a Git repository** with at least one commit, for example a README. SLV can't use an empty repository. Decide who may push to it, because that is who decides which key belongs to which name.

**2. Everyone connects to it once.**

```bash
slv profile new git --name shop-team --repo git@github.com:example/slv-profile.git
```

The address has to end with `.git`. With SSH, SLV uses your SSH agent, or the key from `--ssh-key` if it has no passphrase. With HTTPS, add `--username` and `--token` if the repository is private. SLV doesn't send them to an address that starts with `http://`, because others on the way could read them. If that is no problem in your network, add `--allow-http`.

**3. Everyone sends their definition,** the text that starts with `SLV_EDS_`, and somebody who may push adds it:

```bash
slv env add --env-def SLV_EDS_...
```

SLV commits and pushes the change. From now on, names work in every command:

```bash
slv vault new -v shop.slv.yaml -s alice -s ci
```

> [!NOTE]
> `slv env new self --add` adds your new environment to the profile in one step. Your secret binding stays out of it, so save it yourself.

Should a second person look at every change first? SLV helps you to [review changes to the profile](#review-changes-to-the-profile).

### The root environment

The root environment is your spare key. SLV gives it access to every vault that you create, and every time you give someone else access, while the profile is active. If everybody loses their keys, the root environment can still open the vaults. In the terminal interface, you see it in the list of readers, where you can also take it off.

```bash
slv env new service direct --name recovery
slv env add --root --env-def SLV_EDS_...
```

Keep its secret key offline, for example printed in a safe, or lock it with a cloud key that few people may use. A profile has one root environment, and SLV has no command to replace it. To do that, change `root` in `environments.yaml` in the repository.

Older vaults get it the next time you give somebody access to them. It is enough to name a reader who is there already:

```bash
slv vault access grant -v shop.slv.yaml --env-self
```

### Give access only to your team

Somebody writes in a chat: "Hi, this is Dana, here is my new key." If it isn't Dana, and you give this key access, a stranger can read your secrets. With a rule in the profile, that can't happen by mistake. Put a file `settings.yaml` next to `environments.yaml`:

```yaml
accessOnlyForTeam: block
```

From now on, only environments of the profile get access to a vault:

| Value | If the key of somebody else should get access |
|---|---|
| `block` | SLV refuses, and the vault stays as it is |
| `warn` | It gets access, but SLV warns |

Without this file, everybody can get access. `slv profile sync` tells you whether the rule applies.

- **It counts for everybody,** so add yourself, your pipelines and your clusters to the profile as well.
- **SLV looks at the newest list** before somebody gets access. Whoever has left your team a minute ago isn't on it any more.
- **Nobody loses access** because of the rule. Whoever can read a vault today can still read it, and also change it.

> [!NOTE]
> The rule prevents mistakes, but it doesn't stop anybody who wants to get around it. Whoever can read a vault can also copy its values. And it only applies while the profile is active, in versions after 0.34.0.

### Review changes to the profile

Whoever can change the profile decides which key belongs to a name. If somebody gets into Bob's computer, they could add their own key to your team, and maybe nobody notices. It is safer if a second person has to agree to every change.

**1. Protect the branch on your Git server,** so that every change needs a pull request that somebody else has approved. This is a setting of the repository there, and it should apply to administrators as well. Only the server can make sure of that, because whoever may write to the repository can also change the profile without SLV. It protects [the rule of your team](#give-access-only-to-your-team) too.

**2. Go on as before.** If the server doesn't take a change, SLV offers to put it on a branch of its own:

```
$ slv env add --env-def SLV_EDS_...
Your team reviews changes to the profile shop-team first.
Put this change on a branch of its own? [Y/n] y
✓ Sent the change to the branch slv/add-dana
The profile shop-team stays as it is until somebody merges that into main.
Open the pull request: https://git.example.com/…/slv/add-dana
```

The web interface and the terminal interface ask the same.

**3. Somebody else looks at the pull request,** above all whether the key really belongs to Dana. The best sign is that Dana has opened it, with their own account. With this command, Dana creates an environment and puts it on a branch:

```bash
slv env new self --name dana --propose
```

Otherwise, ask Dana to compare the key with the one from `slv env show self`, but not in the chat that it came from.

> `--propose` puts a change on a branch right away, without a question. A script needs it, because nobody can answer there. It also helps if your server can't protect a branch, or only in a paid plan. But then, everybody has to think of it.

### Find environments

```bash
slv env ls                # all
slv env ls -s backend     # those that match
slv env show root
```

The search looks at names, emails, tags and types, in any part of a word, and ignores upper and lower case. More than one `-s` finds everything that matches any of them.

`slv env rm -s bob` removes environments from the profile, after a question that names all of them. `--yes` skips it. This does not touch any vault.

### Keep up to date

SLV updates its copy by itself when it is older than an hour, and before every change. Set another time with `--sync-interval 10m` when you create the profile, or update now:

```bash
slv profile sync
```

Without a network, SLV uses the copy that it has, and warns you that it may be out of date. It waits for a server that doesn't answer for a minute at most.

### More than one profile

The first profile is active right away. Commands always use the active one.

```bash
slv profile list
slv profile activate --name other-team
slv profile rm --name shop-team
```

You can't remove the active profile, and removing only deletes the copy on your computer.

### A profile on a web server

If people should read the profile but not the repository, publish its files:

```bash
slv profile new http --name shop-team --url https://example.com/slv
```

SLV loads `environments.yaml` (or `.yml`) from that address, and `settings.yaml` if your team has [a rule](#give-access-only-to-your-team). Use `--auth-header "Authorization: Bearer <token>"` if the server asks for it. Only this server gets to see the header, also if it leads to another one. Such a profile is read-only. If the file is missing, SLV shows no error and the profile is empty, so check with `slv env ls`.

Use `https://`. With `http://`, somebody on the way could put their own key behind a name, and then read the secrets that are meant for it. SLV warns you every time it loads such a profile, and doesn't send the header without `--allow-http`.

> [!NOTE]
> A profile has no secrets in it, but it does have names and email addresses.

### Where the passwords of a profile go

Tokens, SSH keys and headers are encrypted before SLV writes them to disk. The key for that is in the keychain of your system. If there is none, as on many servers, SLV keeps the key in its own folder. Only your user can read it there, but nothing else protects it: whoever has a copy of the folder, for example from a backup, has the tokens too. Use `--read-only` and a token that can only read on such machines.

## Web interface

`slv web` shows vaults, environments and profiles in your browser. SLV does the work on your own computer, only for you. Nothing is uploaded, and no other computer can connect.

<!-- flow: terminal: slv web | link: A link that works once | laptop: Your browser | check: You confirm in the terminal -->

### Open the web interface

**1. Start it in the folder with your vaults.** You see the vaults in this folder and in all folders below, and nothing else from your computer.

```bash
cd ~/code/shop
slv web
```

**2. Compare the ID.** SLV opens your browser. The page and the terminal both show the ID of this session, for example `NV5K-EXS9`.

**3. Confirm in the terminal.** If the two are the same, press `Enter` there. Until then, the page gets nothing, not even the names of your vaults.

> [!TIP]
> With `slv web --no-open`, SLV only shows the link. Open it in any browser on this computer. `c` copies it.

### What you can do in it

| Page | What it is for |
|---|---|
| Vaults | Create, rename and delete vaults. Add, change, show, copy and remove secrets. See who has changed what, and bring back old values. Import and export many at once, keep secrets out of configuration files, take over a Kubernetes secret, give and take away access |
| Environments | See everybody in your profile and find them by name or tag. Create an environment for yourself or for a machine, also with a cloud key. Add those of your colleagues |
| Profiles | Set up profiles, update them, and choose the one that SLV uses |
| Guide | This document, for exactly the version that you use. `?` opens it next to your work, and it needs no network |

Every task also shows the command that does the same, to learn it or to put it into a script. To run a program or your shell with secrets, the page only gives you the command: it never starts programs itself.

When a file changes, for example because of `git pull`, the page shows it a moment later. It never overwrites a change that you haven't seen.

### Move between vaults

As soon as there are two vaults, their folders are at the side of the page. From there, one click leads from every vault to every other. An open green lock marks those that you can read.

- **A click on a folder** shows only the vaults in it and below. A new vault goes into this folder, unless you choose another one.
- **The small arrow** folds a folder up. The list has no folders without vaults.
- **The button next to the title** puts the list away, if you need the room. SLV remembers that. In a narrow window, or when you have put it away, `Folders` above the title opens it.

If you have typed a value and leave without adding it, the page asks first, so you don't lose it by accident.

### Passwords stay in the terminal

A page never asks for your password. If SLV needs one, for example to open your environment, the terminal asks for it while the page waits. It also asks there before it replaces your environment, removes a profile, or deletes everything that it keeps on this computer.

The terminal shows who is connected and what happens in the page: which secrets were shown, copied, added or removed.

### Secrets on the page

Type a name and a value at the top of the file, and press `Enter`. SLV encrypts the value and writes it into the vault. If there is a secret with this name, it gets the new value. To add many at once, drop a `.env`, JSON or YAML file anywhere on the page: you see the names first, and then you decide.

Values are hidden until you ask for one. They hide again after ten seconds, when you go to another page, and when you switch to another tab. What you type into the field for a value is hidden as well, until you press the eye.

When you copy a value, SLV puts it into the clipboard itself, so it doesn't get into the browser at all. On Linux, it uses `wl-copy`, `xclip` or `xsel` for that. Without one of them, the page does it.

If the vault is in a Git repository, each secret also shows who has changed it last, and when. Click on that to see all of its values so far. `History` at the top shows [what has happened](#see-what-has-changed) to the whole vault. There, you can search for a secret, a person or a message, look at old values, and bring them back.

### When a session ends

| What happens | What it means |
|---|---|
| You reload the page, or close it | The key of the session was only in the memory of the page. Press `Enter` in the terminal for a new link. To read everything again, use the refresh button at the top instead. |
| Nobody uses the page for 15 minutes | SLV forgets your key. The page warns you a minute before. With `--timeout 1h`, you have more time. |
| Somebody opens the link a second time | One of the two wasn't you. SLV closes the connection at once. |
| You press `n` in the terminal | You get a new link, and the page that was connected loses its connection. Only one can have it at a time. |
| You press `Ctrl+C` in the terminal | SLV ends and forgets everything. |

### Keys in the web interface

Everything works without a mouse. `Tab` goes from one part of the page to the next, and the arrow keys move inside of a list. Most keys are the same as in the [terminal interface](#keys), and as soon as you use one, a line at the bottom shows what is possible right there.

| Key | What it does |
|---|---|
| `↑` `↓` `←` `→` or `j` `k` | Move between vaults, secrets, readers, environments, profiles and folders |
| `Enter` | Open what is selected. Shows a secret, and activates a profile |
| `x` | Show the selected secret, or hide it again |
| `c` | Copy the selected value, without showing it. In the history, also the ID of a commit |
| `a` `e` `d` | Add, change, remove. For a reader, `d` takes away the access. It always asks first |
| `h` | Show the history of the selected secret, or of the whole vault |
| `b` | In the history: bring back the selected value. It asks first |
| `m` | Everything else that is possible with the vault |
| `n` | New vault, environment or profile |
| `s` | Update the selected profile |
| `f` | Filter the list, or search in the history |
| `t` | To the folders, and back again. `←` `→` fold and unfold them |
| `1` to `4` | Go to vaults, environments, profiles or the guide |
| `/` or `Ctrl+K` | Search vaults, secrets, environments, tasks and the guide |
| `r` | Refresh |
| `?` | Open or close the guide. In the guide, `←` `→` lead to the previous and the next part |
| `Ctrl+Enter` | Press the main button of a dialog |
| `Esc` | Back: out of a field, a dialog or a vault |

### From another computer

If you work on another computer with SSH, start `slv web` there. It shows the link, along with the command that connects the two. Run that on your own computer, for example this one, and then open the link in your browser:

```bash
ssh -L 52814:127.0.0.1:52814 build.example.com
```

In this case, a value that you copy goes through the page, because SLV can't reach your clipboard from there.

### How the connection is protected

- **Only this computer.** SLV listens on `127.0.0.1`, which nobody can reach from the network. A website that you visit can't connect either: SLV only answers to its own page. It also takes a new port every time, so nothing that others have left behind in your browser can get in between.
- **A new key for every session.** The link has a random key with 256 bits in it. The key is behind the `#`, a part of the address that browsers never send. It works once, and the page takes it out of the address at once. With it, both sides agree on new keys that exist only in memory, and encrypt every message with AES-256-GCM.
- **The ID shows who is there.** Both sides calculate it from what they have agreed on. If something was in between, the two would be different.
- **No other user.** On macOS and Linux, SLV checks that the browser belongs to you, and refuses everybody else. The terminal also shows which program it is.
- **Nothing stays behind.** The page leaves nothing in the browser, not even a cookie. The names of your vaults are never in the address, so they don't get into the history. SLV itself keeps what you have chosen: light or dark, and whether the guide and the folders are open.

> [!WARNING]
> An extension of your browser that may read all pages can read this one, too. For important secrets, use a private window or a browser without such extensions.

## Terminal interface

`slv tui` shows vaults, environments and profiles in your terminal. It does almost everything that the commands do, and it is a good way to learn SLV.

```bash
slv tui
```

<!-- widget: tui -->

### Keys

| Key | What it does |
|---|---|
| `1` to `5` | Go to vaults, profiles, environments, system or help |
| `↑` `↓` or `j` `k` | Move |
| `Enter` | Open or choose |
| `Tab` | Next table or field |
| `x` | Show the selected secret, or hide it again. In forms, it is `Ctrl+X` |
| `c` | Copy the selected value, without showing it |
| `a` `e` `d` | Add, edit, delete |
| `h` | In a vault: show the [history](#see-what-has-changed) of the selected secret, or of the whole vault |
| `b` | In the history: bring back the selected value. It asks first |
| `/` | Search |
| `l` | Lock the vault, or unlock it again |
| `m` | Everything else that is possible here |
| `?` | Help for this page |
| `Esc` | Back |
| `Ctrl+C` | Quit |

In a vault, the menu behind `m` has import, export, references, running a command, turning a Kubernetes secret into a vault, and giving a cluster access.

### Secrets on the screen

Secrets stay hidden until you ask for one, so nobody reads them over your shoulder or on a shared screen. A secret that you have shown hides again ten seconds after your last key, and as soon as you move on. When you edit one, the field starts empty: leave it empty to keep the value.

> [!NOTE]
> Versions 0.26.0 to 0.27.1 show all values as soon as a vault is open, and `l` doesn't keep it locked.

### Motion and colors

`SLV_TUI_MOTION=off` turns off animations, `SLV_TUI_HIGH_CONTRAST=1` makes colors stronger, and `NO_COLOR=1` removes them.

## Pipelines and containers

A pipeline is an environment like any other. Give it a key, give the key access to a vault, and run your command with `slv vault run`.

### GitHub Actions

The SLV action installs SLV on the runner. If you name a vault, it also loads the secrets for all steps that follow, and hides their values in the log.

```yaml
steps:
  - uses: actions/checkout@v7
  - uses: amagioss/slv@v0
    with:
      vault: deploy.slv.yaml
      env-secret-key: ${{ secrets.SLV_ENV_SECRET_KEY }}
  - run: ./deploy.sh
```

| Input | Meaning | Default |
|---|---|---|
| `version` | The version of SLV to install | `latest` |
| `vault` | The vault to load. Without it, SLV is only installed. | |
| `env-secret-key` | The secret key of the environment (`SLV_ESK_…`), needed with `vault` | |
| `selective` | Only load these names, separated by commas | all |
| `prefix` | Something to put in front of every name | |
| `github-token` | Used to download SLV without hitting a limit | the token of the job |

If only one step needs the secrets, load them only there. This is safer, because other steps and actions don't see them:

```yaml
  - uses: amagioss/slv@v0
  - run: slv vault run -v deploy.slv.yaml -- ./deploy.sh
    env:
      SLV_ENV_SECRET_KEY: ${{ secrets.SLV_ENV_SECRET_KEY }}
```

#### Without a stored key

With a [cloud key](#a-machine-with-a-cloud-key), GitHub proves who it is to your cloud, and the repository holds nothing secret. Set the binding as a variable and use `slv vault run`. The `vault` input of the action only works with a secret key.

```yaml
permissions:
  id-token: write
  contents: read
steps:
  - uses: actions/checkout@v7
  - uses: aws-actions/configure-aws-credentials@v6
    with:
      role-to-assume: arn:aws:iam::111122223333:role/deploy
      aws-region: us-east-1
  - uses: amagioss/slv@v0
  - run: slv vault run -v deploy.slv.yaml -- ./deploy.sh
    env:
      SLV_ENV_SECRET_BINDING: SLV_ESB_...
```

### Other pipelines

Install SLV, set `SLV_ENV_SECRET_KEY` as a protected variable, and run your command. In GitLab, for example:

```yaml
deploy:
  image: alpine
  script:
    - apk add --no-cache curl unzip
    - curl -fsSL https://slv.sh/scripts/install.sh | sh
    - ~/.slv/bin/slv vault run -v deploy.slv.yaml -- ./deploy.sh
```

Protect the variable, so that only protected branches get it. SLV doesn't hide values in the log of your pipeline, so don't print them.

### Containers

Copy the program from the SLV image into your own. It has no dependencies, so it runs in every Linux image, also with a read-only file system. For a cloud key, it also needs root certificates, by which it recognizes the servers of the cloud. Slim images have none, but the image of SLV does:

```dockerfile
FROM node:26-slim
COPY --from=ghcr.io/amagioss/slv:latest /bin/slv /usr/local/bin/slv
COPY --from=ghcr.io/amagioss/slv:latest /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
WORKDIR /app
COPY . .
ENTRYPOINT ["slv", "vault", "run", "-v", "shop.slv.yaml", "--"]
CMD ["node", "server.js"]
```

Start it with the key or, better, with a binding and the role of the machine:

```bash
docker run -e SLV_ENV_SECRET_BINDING=SLV_ESB_... shop
```

Your program takes the place of SLV, as if the container had started it directly. So it gets the signal when the container has to stop, and can finish its work. Up to version 0.33.0, SLV doesn't pass this signal on.

In a cluster, your image doesn't need SLV at all, because the [operator](#kubernetes) turns vaults into normal secrets.

For Docker Compose on your own computer, run everything with the secrets, and list the names under `environment` in the compose file:

```bash
slv vault run -v dev.slv.yaml -- docker compose up
```

## Kubernetes

A vault is a Kubernetes resource. You apply it like a deployment, and SLV turns it into a normal `Secret` inside the cluster. It fits GitOps tools such as Argo CD and Flux, because the encrypted file can be in the repository.

### How a vault becomes a secret

<!-- flow: file: shop.slv.yaml | cube: SLV resource | key: Operator | lock: Secret | server: Your pods -->

1. You apply the vault. Kubernetes stores it as a resource of the kind `SLV`.
2. The SLV operator opens it with the environment of the cluster.
3. The operator writes a `Secret` with the same name and type, in the same namespace. Your pods use it as always.

| If | then the operator |
|---|---|
| you apply or change a vault | creates or updates the secret |
| you change the type of a vault | makes the secret anew, because Kubernetes can't change its type |
| somebody changes or deletes the secret | restores it |
| you delete the vault | lets Kubernetes delete the secret |
| a secret with this name already exists | takes it over and replaces its data |
| that secret belongs to another controller | leaves it alone, and continues as soon as it is gone |
| it can't open the vault | refuses the vault as soon as you apply it |

Annotations of the vault are copied to the secret, except for the one that `kubectl apply` makes for itself. Labels are not copied.

### Install the operator

**1. Create an environment for the cluster** and store its key in the namespace `slv`:

```bash
slv env new service direct --name prod --tags cluster --add
kubectl create namespace slv
read -rs SECRET_KEY   # paste the key that starts with SLV_ESK_
kubectl create secret generic slv -n slv --from-literal=SecretKey="$SECRET_KEY"
```

**2. Install the chart.**

```bash
helm repo add slv https://slv.sh/charts
helm upgrade --install slv slv/slv --namespace slv --wait
```

Use the namespace `slv`, because `--env-k8s` looks for the cluster there. If you need another one, set the variable `SLV_K8S_NAMESPACE` to its name on your computer. Install SLV only once in a cluster, because its permissions and the kind `SLV` belong to the cluster as a whole.

#### With a cloud key

Then there is no secret to create. Pass the binding, and give the service account the role that may use the key. On EKS, for example:

```yaml
# values.yaml
secretBinding: SLV_ESB_...
serviceAccount:
  annotations:
    eks.amazonaws.com/role-arn: arn:aws:iam::111122223333:role/slv
```

```bash
helm upgrade --install slv slv/slv --namespace slv --create-namespace -f values.yaml --wait
```

### Deploy a vault

```bash
slv vault access grant -v shop.slv.yaml --env-k8s
slv vault update -v shop.slv.yaml --name shop --k8s-namespace web
kubectl apply -f shop.slv.yaml
kubectl get secret shop -n web
```

`--env-k8s` reads the public key of the cluster from the config map `slv`, where the operator publishes it. `slv env show k8s` shows it, and the cluster it belongs to.

The type of the secret is `Opaque`, unless you set another with `--k8s-secret-type kubernetes.io/tls`.

If something goes wrong, the reason is in the status of the resource:

```bash
kubectl get slv shop -n web -o jsonpath='{.status.error}'
```

The operator tries again by itself, after half a second at first, and at least every five minutes.

### Turn a secret into a vault

Create a vault for it first, if you don't have one:

```bash
slv vault new -v shop.slv.yaml --env-self --env-k8s
kubectl create secret generic shop -n web --from-env-file=.env --dry-run=client -o yaml |
  slv vault update -v shop.slv.yaml --k8s-secret -
```

The vault takes over the name, namespace, type, labels and annotations, and adds all values to those that it has. Values with the same name are replaced. It also works with a secret that is in the cluster already. What only means something there, such as `resourceVersion`, stays out of the vault:

```bash
kubectl get secret shop -n web -o yaml | slv vault update -v shop.slv.yaml --k8s-secret -
```

> [!WARNING]
> Up to version 0.28.0, this can leave **all values of the secret in the vault file without encryption**. If the secret was made with `kubectl apply`, it has a copy of itself in the annotation `kubectl.kubernetes.io/last-applied-configuration`, and SLV took that over. The current version warns you when it opens such a vault, and removes the annotation as soon as it changes the file.
>
> Everyone who has the file knows these secrets, also if they only have an old version of it. So change them.

This finds all vaults in a repository that have such an annotation, or once had one:

```bash
git log --all --oneline --name-only -S last-applied-configuration -- '*.slv.yaml' '*.slv.yml'
```

If the annotation is a copy of the vault itself, with `"kind":"SLV"` in it, there are only encrypted values in there.

### Without an operator

If nothing may run permanently, let a job do the work, once or on a schedule:

```bash
helm upgrade --install slv slv/slv --namespace slv --set mode=job --set job.name=slv-1
helm upgrade --install slv slv/slv --namespace slv --set mode=cronjob --set cronjob.schedule="*/15 * * * *"
```

To run a job again, give it another name. If a job can't open a vault, it goes on with the others and fails at the end, with the reason in its log. It doesn't check vaults when you apply them, and it leaves the secret behind when you delete a vault.

### Chart values

| Value | Meaning | Default |
|---|---|---|
| `mode` | `operator`, `job` or `cronjob` | `operator` |
| `k8sSecret` | Name of the secret with the key `SecretKey` or `SecretBinding`, in the namespace of the release | `slv` |
| `secretBinding` | The binding itself, instead of a secret | |
| `image` | Another image. Its tag must be the version of the chart. | |
| `imageRepository` | Another place for the image, without a tag | `ghcr.io/amagioss/slv` |
| `env` | A list of more environment variables, each with `name` and `value` | |
| `labels`, `podLabels`, `podAnnotations` | Added to the workload and its pods | |
| `nodeSelector`, `affinity`, `tolerations` | Where the pods run | |
| `podSecurityContext`, `securityContext` | Security settings of the pods and their container | no privileges, a read-only file system |
| `serviceAccount.create` | Create the service account | `true` |
| `serviceAccount.name` | Its name | `slv-serviceaccount` |
| `serviceAccount.labels`, `serviceAccount.annotations` | Added to it, for example for the role of a cloud | |
| `operator.replicas` | How many pods run, see [below](#run-it-in-production) | `1` |
| `operator.resource` | Limits and requests | 250m CPU, 256Mi. With a certificate of your own 200m, 192Mi |
| `operator.volumes`, `operator.volumeMounts` | More volumes | |
| `operator.webhook.enabled` | Check vaults when you apply them | `true` |
| `operator.webhook.disableAutomaticCertManagement` | Bring your own certificate for the check | `false` |
| `operator.webhook.serviceName` | Service of the check | `slv-webhook-service` |
| `operator.webhook.certSecretName` | Secret with its certificate | `slv-webhook-server-cert` |
| `operator.webhook.validatingWebhookConfigName` | Name of its configuration | `slv-operator-validating-webhook` |
| `operator.webhook.validatingWebhookConfigAnnotations` | Annotations, for example for cert-manager | |
| `job.name`, `cronjob.name` | Name of the job | `slv-job`, `slv-cronjob` |
| `cronjob.schedule` | When it runs | `0 * * * *` |
| `job.resource`, `cronjob.resource` | Limits and requests | 250m CPU, 250Mi |
| `job.backoffLimit`, `cronjob.backoffLimit` | How often a failed run is tried again | `4` |
| `job.ttlSecondsAfterFinished`, `cronjob.ttlSecondsAfterFinished` | How long a finished job stays | `3600` |

> [!NOTE]
> Coming from the older `slv-operator` chart? Upgrade the release that you have, and don't uninstall it, because that would delete all vaults. The values `replicas`, `resource`, `volumes`, `volumeMounts` and `webhook` are now below `operator`.

### Run it in production

- **Check on apply.** The operator tests every vault that is created or changed, and refuses it if it can't open it. While the operator is down, Kubernetes refuses such changes. Existing secrets are not affected. If you set `operator.webhook.enabled` to `false`, Kubernetes accepts every vault, and its status says why it can't be opened.
- **Certificates.** SLV creates the certificate for this check itself and renews it a week before it expires. You can also [bring your own](#a-certificate-of-your-own).
- **More than one replica.** Set `operator.replicas` to 2 or more. One writes the secrets, and all check vaults. If the first one stops, another takes over within two seconds, or within 20 if it crashes.
- **Another key.** SLV reads its key when it starts. If you have changed the secret `slv`, run `kubectl rollout restart deployment slv-operator -n slv`.
- **Strict namespaces.** SLV runs under the `restricted` Pod Security Standard.
- **Health.** `/healthz` and `/readyz` on port 8081.
- **Metrics.** `/metrics` on port 8080: `slv_operator_up`, `slv_reconciles_total`, `slv_reconcile_errors_total` and `slv_reconcile_retries_total`.
- **Permissions.** In all namespaces, SLV reads `SLV` resources, writes their status, and creates, reads, changes and deletes secrets. It also writes the config map `slv`, the lease that decides which replica leads, and its certificate into the configuration of the check. Whoever controls the operator can read every secret in the cluster, so protect the namespace `slv`.

#### A certificate of your own

The certificate has to be valid for `slv-webhook-service.slv.svc`, and Kubernetes has to know who has signed it. With [cert-manager](https://cert-manager.io), for example, a certificate named `slv-webhook` in the secret `slv-webhook-tls` works like this:

```yaml
# values.yaml
operator:
  webhook:
    disableAutomaticCertManagement: true
    validatingWebhookConfigAnnotations:
      cert-manager.io/inject-ca-from: slv/slv-webhook
  volumes:
    - name: certificate
      secret:
        secretName: slv-webhook-tls
  volumeMounts:
    - name: certificate
      mountPath: /tmp/k8s-webhook-server/serving-certs
      readOnly: true
```

SLV reads `tls.crt` and `tls.key` from this folder, and notices when they change. Without cert-manager, put the certificate of the authority into `caBundle` of the configuration `slv-operator-validating-webhook` yourself.

#### Remove it

```bash
helm uninstall slv --namespace slv
```

> [!WARNING]
> This also removes the definition of the `SLV` resource. Kubernetes then deletes all vaults in the cluster, and with them the secrets that the operator made from them.

## Use SLV from your own programs

Most programs don't need to know about SLV, because `slv vault run` gives them environment variables. If you want to open a vault from inside a program, there are two ways.

### Call the command

`slv vault get --format json` works from every language:

```python
import json, subprocess

result = subprocess.run(
    ["slv", "vault", "get", "-v", "shop.slv.yaml", "--format", "json"],
    capture_output=True, text=True, check=True,
)
secrets = json.loads(result.stdout)
```

### The C library

Every release has a shared library for macOS, Linux and Windows, `slv-shared-lib_<system>_<cpu>.zip`, with `slv.h` and `slv.dylib`, `slv.so` or `slv.dll`. It has three functions:

| Function | What it does |
|---|---|
| `SLVGetSecret` | Gets one value |
| `SLVGetAllSecrets` | Gets the names of all values, as JSON: `{"DATABASE_URL":{}}`. Needs no key |
| `SLVPutSecret` | Adds or replaces a value. Needs no key |

```c
#include <stdio.h>
#include <stdlib.h>
#include "slv.h"

int main(void) {
    char *value = NULL, *error = NULL;
    int length = 0, error_length = 0;

    SLVGetSecret("shop.slv.yaml", "API_KEY", &value, &length, &error, &error_length);
    if (error != NULL) {
        fprintf(stderr, "%.*s\n", error_length, error);
        free(error);
        return 1;
    }
    printf("%.*s\n", length, value);
    free(value);
    return 0;
}
```

- The library finds its key in the [same order](#which-key-slv-uses) as the command, once for each process.
- Values are bytes with a length. They don't end with a zero byte.
- You own what you get. Release it with `free()`.
- On Linux, the library needs glibc, so it doesn't work on Alpine.

Other languages can use the library through their C interface. In Python:

```python
import ctypes

slv, libc = ctypes.CDLL("./slv.so"), ctypes.CDLL(None)
libc.free.argtypes = [ctypes.c_void_p]

def get_secret(vault, name):
    value, error = ctypes.c_void_p(), ctypes.c_void_p()
    length, error_length = ctypes.c_int(), ctypes.c_int()
    slv.SLVGetSecret(vault.encode(), name.encode(), ctypes.byref(value), ctypes.byref(length),
                     ctypes.byref(error), ctypes.byref(error_length))
    try:
        if error.value:
            raise RuntimeError(ctypes.string_at(error.value, error_length.value).decode())
        return ctypes.string_at(value.value, length.value)
    finally:
        libc.free(value)
        libc.free(error)
```

## Security

This part explains how SLV protects your secrets, and where its protection ends.

### How encryption works

A vault has its own pair of keys. Values are encrypted with its public key. Its secret key is encrypted once for every reader. So reading takes two steps: the environment opens its entry in `wrappedKeys` and gets the key of the vault, and that key opens the values.

<!-- widget: keys -->

This has three useful effects. Adding a reader doesn't touch the values. Adding a value doesn't touch the readers. And nobody needs a secret to write.

| Purpose | Method |
|---|---|
| Agree on a key | X25519 together with ML-KEM-1024, or X25519 alone with `--ecc` |
| Combine the two | HKDF with SHA-256 |
| Encrypt the data | XChaCha20-Poly1305 with a random nonce, after compression |
| Turn a password into a key | Argon2id with 64 MiB of memory, 16 rounds and a random salt |
| Lock a key with a cloud | The algorithm of your KMS key. RSA-OAEP with SHA-256 for RSA keys |

Every encryption uses fresh random numbers, so the same value looks different every time. A change inside an encrypted value is noticed when it is opened. What stands around it in the file has no such protection: the name of the value, the time of its encryption, and its fingerprint. The methods come from [xipher](https://github.com/shibme/xipher), a small open-source library.

### Post-quantum or classic

A large quantum computer could break today's elliptic curves. Nobody has one yet, but someone could copy your repository now and open it later. That is why SLV uses two methods at once. To read a value, an attacker has to break both X25519, which has been tested for many years, and ML-KEM-1024, a newer method made to resist quantum computers.

<!-- widget: quantum -->

The price is size:

| | Post-quantum | Classic (`--ecc`) |
|---|---|---|
| Public key | 2,578 characters | 69 characters |
| One reader in a vault | about 5,300 characters | about 330 characters |
| One short secret | about 5,200 characters | about 220 characters |
| Vault with 10 secrets and 1 reader | 61 KB | 3 KB |

Use the default unless size matters more. A vault is only as strong as its weakest part: if one reader has a classic key, breaking that key opens the vault.

An environment has one secret key, and a public key of each kind that belongs to it. It can open vaults that were shared with either.

### What a vault shows to everyone

- The names of all secrets
- The public keys of all readers, and of the vault
- When each value was encrypted, and roughly how long it is
- Values that you stored as plain text
- With `--hash`, a short fingerprint of each value. It shows when a value changes, but also when two are the same, and it helps to guess weak ones. Leave it off.
- In a Git repository, all of this for every older version as well, and [who has changed it](#see-what-has-changed)

### What SLV protects against

| What happens | What it means |
|---|---|
| Somebody copies your repository | They see names, not values. |
| Somebody can change your repository | They can replace or remove secrets and readers, or put a value under another name, but not read any. They could even swap the key of the vault, so that secrets added later are readable for them. Protect the branch, and look twice at changes to `slvConfig` in a review. |
| Somebody can change your profile | They can put their own key behind a name, and get what is meant for somebody else from then on. [Let a second person look](#review-changes-to-the-profile) at every change. |
| Somebody watches the network | Vaults and profiles come over HTTPS or SSH, and values are only decrypted on your machine. With an address that starts with `http://`, they could exchange a vault, or the key behind a name. SLV warns about that. |
| A laptop is stolen | The key is protected by the password. If it was saved in the keychain, by the login of the computer. Remove the environment and change the secrets. |
| The secret key of an environment leaks | Every vault that it can read is open, also in old versions. Remove it and change the secrets. |
| A program is compromised that runs with secrets | It has the values that it was given. Use small vaults, one for each program. |
| Somebody records encrypted files for a future quantum computer | They can't open them, if all keys are post-quantum. |
| Somebody gets the link of `slv web` | It works once, only on your computer, and only for a page that you confirm in the terminal. See [How the connection is protected](#how-the-connection-is-protected). |

### Good habits

- Give every person and every machine an environment of its own. Never copy a key from one to another.
- Prefer a cloud key to a stored one for machines.
- Split vaults by program and stage, such as `shop.prod.slv.yaml` and `shop.dev.slv.yaml`, with different readers.
- Set up a root environment before you need it, and keep its key offline.
- Let SLV ask for values, or pipe them in. What you write behind `--value` stays in the history of your shell.
- Load secrets with `slv vault run` for one command, instead of for a whole shell or job.
- Look at the readers before you put something important into a vault: `slv vault -v shop.slv.yaml`.
- In a team, let [only its own environments](#give-access-only-to-your-team) get access, and [review](#review-changes-to-the-profile) who joins it.

### Report a weakness

Please don't open a public issue for a security problem. Use [private reporting](https://github.com/amagioss/slv/security/advisories/new) on GitHub instead.

## Recipes

Short answers to common tasks.

<!-- widget: composer -->

### Move from a .env file

```bash
slv vault new -v shop.slv.yaml --env-self
slv vault put -v shop.slv.yaml --file .env
rm .env
echo ".env" >> .gitignore
slv vault run -v shop.slv.yaml -- npm start
```

If the `.env` file was ever committed, its values are still in the history of the repository. Change them.

### Somebody joins

Carol runs `slv env new self` and `slv profile new git`, and sends you the definition. You add it to the profile, and to the vaults that Carol needs:

```bash
slv env add --env-def SLV_EDS_...
slv vault access grant -v shop.slv.yaml -s carol@example.com
```

### Somebody leaves

```bash
slv vault access rm -v shop.slv.yaml -s bob@example.com
slv env rm -s bob@example.com
```

Keep this order, because the first command looks for Bob in the profile. If Bob is no longer there, use `-k` with the public key, which [Tab](#complete-commands-with-tab) suggests. Repeat it for every vault that Bob could read.

Then change the secrets in these vaults. Bob may have a copy, and old versions of the vaults in Git still open with Bob's key.

### Change a secret

```bash
slv vault put -v shop.slv.yaml -n API_KEY --force
```

Commit it and deploy. Every reader gets the new value with the new version of the file, and nobody else has to know.

### Use one vault for each stage

```bash
slv vault new -v shop.dev.slv.yaml -s backend   # everyone with this tag
slv vault new -v shop.prod.slv.yaml -s prod     # the production cluster
```

Developers can still add secrets to the production vault. They just can't read them.

### Pass values to Terraform

```bash
slv vault run -v infra.slv.yaml --prefix TF_VAR_ -- terraform apply
```

A secret named `db_password` becomes the variable `db_password` in Terraform.

### Read values in a script

```bash
slv vault get -v shop.slv.yaml --format json | jq -r .API_KEY
```

### Work with an AI agent

Agents often need secrets to run tests or to call an API. Treat an agent like every other reader: give it an environment of its own, and access to vaults for development only.

```bash
slv env new service direct --name agent --tags dev
slv vault access grant -v shop.dev.slv.yaml -k SLV_EPK_...
```

Start the agent with its secret key in `SLV_ENV_SECRET_KEY`, and give it the guide for agents: <https://slv.sh/llms.txt>. The guide explains the commands, and tells the agent to use `slv vault run`. That way, programs get the values, and the agent doesn't need to look at them.

> [!WARNING]
> An agent that can run commands is able to read every value that its key opens. The guide asks it not to, but only the list of readers makes sure.

### Work without a network

Nothing has to be prepared. Copy the program and the vault. A binding with a password works offline, and so does a plain key. Only cloud keys and the sync of profiles need a connection.

## Commands

Every command and option. `slv help` and `slv <command> --help` show the same in your terminal.

Some options mean the same everywhere:

| Option | Meaning |
|---|---|
| `-v`, `--vault` | The vault: a file, or an address if you only read |
| `-s`, `--env-search` | Environments of the active profile that match a word. Can be used more than once |
| `-k`, `--env-pubkey` | An environment by its public key. Can be used more than once |
| `--env-self` | You, with the environment that is registered on this computer |
| `--env-k8s` | The cluster that `kubectl` is connected to |
| `-q`, `--quantum-safe` | Post-quantum keys. This is the default. `-q=false` turns it off |
| `--ecc` | Classic keys, the same as `-q=false` |
| `--format` | `json` or `yaml`: the result as [data for scripts](#data-for-scripts), if the command has one |
| `--quiet` | Don't say what was done. Results, questions, warnings and errors are still there |
| `-h`, `--help` | Help for this command |

### slv vault

Without another word, `slv vault -v <file>` shows the names, the readers and, if your key fits, the values. With `--format json` or `yaml`, the values are missing, and it takes no key. Also: `slv v`, `slv vaults`, `slv secret`, `slv secrets`.

#### slv vault new

Create a vault. Also: `create`.

| Option | Meaning |
|---|---|
| `-v`, `--vault` | The file to create |
| `-s`, `-k`, `--env-self`, `--env-k8s` | The first readers, at least one |
| `--name` | Name of the vault. Default: the file name |
| `--k8s-namespace` | Namespace for Kubernetes |
| `--hash` | Store a [fingerprint](#what-a-vault-shows-to-everyone) of each value. Not recommended |
| `-q`, `--ecc` | Kind of key |

#### slv vault put

Add, change or import secrets. Needs no key. Also: `add`, `set`, `load`, `import`.

| Option | Meaning |
|---|---|
| `-n`, `--name` | Name of the secret |
| `--value` | The value, or `-` to read it from the input. Without it, SLV asks |
| `--file` | Import a YAML, JSON or `.env` file |
| `--plaintext` | Store the value without encryption. Doesn't apply to `--file` |
| `--force` | Replace existing values without asking |

#### slv vault get

Read one secret or all. Also: `show`, `view`, `read`, `export`, `dump`.

| Option | Meaning |
|---|---|
| `-n`, `--name` | Only this secret |
| `--format` | `json`, `yaml` or `envar` |
| `--base64` | Encode the values |
| `--with-metadata` | Add the time of encryption and whether it is plain text. Only with `--format json` or `yaml` |
| `--commit` | The values as they were at this commit, tag or branch of the Git repository |

#### slv vault history

Show [who has changed what](#see-what-has-changed), and when. Needs no key. Also: `log`.

| Option | Meaning |
|---|---|
| `-n`, `--name` | Only this secret, also if somebody has removed it |
| `--format` | `json` or `yaml` |

For programs, there is one entry for each commit, with the newest first. It has the fields `commit`, `author`, `email`, `date`, `message` and `changes`. Changes that aren't committed yet are in an entry that only has `changes`. Every change has a `type`:

| `type` | What has happened, and other fields |
|---|---|
| `secretAdded`, `secretChanged`, `secretRemoved` | Something with the secret `name`. The commit `valueIn` still has the value. With `isCurrent`, it is the one of today. If somebody has brought it back, `sameAs` names an older commit that had it |
| `secretEncrypted`, `secretDecrypted` | The same for a secret that was plain text before, or is plain text now. With `isPlaintext`, the `value` is there as well |
| `accessAdded`, `accessRemoved` | A reader got access or lost it, with the `publicKey`, and with the `name` if your profile knows it |
| `created`, `deleted`, `broughtBack` | The vault is new, was deleted, or is there again after that |
| `moved` | The file was at `from` before |
| `name`, `namespace`, `type` | The vault has another name, namespace or type, which is in `value` |
| `newKey` | The vault has a new key |
| `unreadable`, `unknown` | Nobody can read this version or the one before, and `reason` says why |

If a merge has dropped a change, `lostIn` names that merge.

Without a key, SLV can't see one thing: if somebody changes a secret and then takes access away before the next commit, the history doesn't say that this secret has changed. With your key, the web interface and the terminal interface show it.

#### slv vault restore

[Bring back](#bring-back-an-old-value) secrets as they were at a commit. Needs a key only if the vault had another one at that time.

| Option | Meaning |
|---|---|
| `-n`, `--name` | The secret. Can be used more than once |
| `--commit` | The commit, tag or branch that has the value |
| `--force` | Replace existing values without asking |

#### slv vault run

Run a program with the secrets as environment variables. Also: `shell`, `session`, `venv`, `virtualenv`.

| Option | Meaning |
|---|---|
| `-- <program>` | The program and its options. Without it, your shell |
| `-c`, `--command` | The same as one text, split at spaces |
| `--prefix` | Put this in front of every name |

#### slv vault rm

Remove secrets. Needs no key. Also: `remove`, `delete`, `del`, `destroy`, `erase`.

| Option | Meaning |
|---|---|
| `-n`, `--name` | The secret. Can be used more than once |

#### slv vault ref

Move values from a file into the vault and leave references. Needs no key. Also: `reference`.

| Option | Meaning |
|---|---|
| `--file` | The file to change |
| `-n`, `--name` | First part of the names, or the name for a file that moves into the vault as a whole |
| `--preview` | Only show the result |
| `--force` | Replace existing secrets with the same name. Without it, the new ones get a number, such as `db__password_1` |

#### slv vault deref

Replace the references in a file with the values.

| Option | Meaning |
|---|---|
| `--file` | The file to change |
| `--preview` | Only show the result |

#### slv vault access

Change who can read. For `access`, you can also write `rights`, `privilege`, `permission` or `permissions`.

`slv vault access grant` gives access. Also: `allow`, `add`, `share`. `slv vault access rm` takes it away. Also: `remove`, `revoke`, `deny`, `restrict`, `delete`, `del`.

| Option | Meaning |
|---|---|
| `-s`, `-k`, `--env-self`, `--env-k8s` | Whom it concerns, at least one |
| `-q`, `--ecc` | With `rm`, the kind of the new key of the vault. With `--env-k8s`, which key of the cluster to use |

#### slv vault update

Change the name, or prepare a vault for Kubernetes.

| Option | Meaning |
|---|---|
| `--name` | New name |
| `--k8s-namespace` | Namespace |
| `--k8s-secret-type` | Type of the secret, such as `kubernetes.io/tls` |
| `--k8s-secret` | Take over [a Kubernetes secret](#turn-a-secret-into-a-vault) from a `.yaml`, `.yml` or `.json` file, or `-` for the input |

#### slv vault list

Find vaults. Also: `ls`, `find`, `search`.

| Option | Meaning |
|---|---|
| `-d`, `--dir` | Where to look. Default: the current folder |
| `-r`, `--recursive` | Also in all folders below |
| `-l`, `--details` | Show names, and how many secrets and readers |
| `--format` | `json` or `yaml`: what is in every vault, without the values |

### slv env

Also: `slv envs`, `slv environment`, `slv environments`.

#### slv env new self

Create an environment for this computer. Also: `user`, `usr`, `u`.

| Option | Meaning |
|---|---|
| `-n`, `--name` | Name, required |
| `-e`, `--email` | Email |
| `-t`, `--tags` | A tag. Can be used more than once |
| `--add` | Also add it to the active profile, [without its binding](#set-up-a-profile-for-your-team) |
| `--propose` | The same on a branch of its own, so that others can [review it first](#review-changes-to-the-profile) |
| `-q`, `--ecc` | Kind of key |
| `--format` | `json` or `yaml` |

#### slv env new service

Create an environment for a machine. Add how its key is kept:

- `slv env new service direct` shows the secret key. Also: `self-managed`, `unmanaged`.
- `slv env new service aws` locks it with AWS KMS.
- `slv env new service gcp` locks it with Google Cloud KMS.
- `slv env new service azure` locks it with Azure Key Vault.

| Option | Meaning |
|---|---|
| `-n`, `--name` | Name, required |
| `-e`, `--email` | Email, for example of the team |
| `-t`, `--tags` | A tag. Can be used more than once |
| `--add` | Also add it to the active profile |
| `--propose` | The same on a branch of its own, so that others can [review it first](#review-changes-to-the-profile) |
| `-q`, `--ecc` | Kind of key |
| `--format` | `json` or `yaml` |
| `--arn` | AWS: the ARN of the key, required |
| `--resource-name` | Google Cloud: the resource name of the key, required |
| `--vault-url` | Azure: the address of the key vault, required |
| `--key-name` | Azure: the name of the key, required |
| `--key-version` | Azure: the version. Default: the latest |
| `--rsa-pubkey` | The public key, to work [without access to the cloud](#create-one-without-access-to-the-cloud) |

#### slv env add

Add an environment to the active profile, or change it. Also: `put`.

| Option | Meaning |
|---|---|
| `-e`, `--env-def` | The definition, `SLV_EDS_…` |
| `--root` | Make it the [root environment](#the-root-environment) |
| `--propose` | Put the change on a branch of its own, so that others can [review it first](#review-changes-to-the-profile) |

#### slv env ls

List the environments of the active profile. Also: `list`, `search`, `find`, `get`.

| Option | Meaning |
|---|---|
| `-s`, `--env-search` | Only those that match |
| `--show-env-def` | Show the whole public keys and the definitions as well. In a terminal, the list only has short keys |
| `--format` | `json` or `yaml` |

#### slv env show

Show one environment. Also: `describe`, `view`, `display`.

- `slv env show self` shows the one of this computer. Also: `me`.
- `slv env show root` shows the root environment of the profile.
- `slv env show k8s` shows the one of the cluster. Also: `k8s-cluster`. `--ecc` or `-q=false` prefers its classic key.

| Option | Meaning |
|---|---|
| `-e`, `--env-def` | Show what is in this definition, instead of `self`, `root` or `k8s` |
| `--format` | `json` or `yaml` |

#### slv env set-self

Use an existing environment on this computer. If it already has another one, SLV asks first. Also: `register`, `register-self`, `self-register`, `self-set`.

| Option | Meaning |
|---|---|
| `-e`, `--env-def` | The definition. SLV asks for the secret binding |
| `--format` | `json` or `yaml` |

#### slv env rm

Remove environments from the active profile, after a question. This doesn't take away their [access to vaults](#give-and-take-away-access). Also: `remove`, `delete`, `del`.

| Option | Meaning |
|---|---|
| `-s`, `-k`, `--env-self`, `--env-k8s` | Which ones, at least one |
| `--propose` | Put the change on a branch of its own, so that others can [review it first](#review-changes-to-the-profile) |
| `-y`, `--yes` | Don't ask |

### slv profile

Also: `slv profiles`. Instead of `slv profile new`, you can write `slv profile setup`.

#### slv profile new git

Connect to a profile in a Git repository.

| Option | Meaning |
|---|---|
| `-n`, `--name` | Name on this computer, required. It can't have a `/`, `\` or `:` in it |
| `--repo` | Address, ending with `.git`, required |
| `--branch` | Branch. Default: that of the repository |
| `--username`, `--token` | For HTTPS, always both |
| `--allow-http` | Send them also to an address that starts with `http://`, where others can read them |
| `--ssh-key` | File with a private key without a passphrase. Default: your SSH agent |
| `--committer-name`, `--committer-email` | Author of the changes. Default: your Git settings |
| `--read-only` | Never push |
| `--sync-interval` | How old the copy may get, such as `30m` or `24h`. Default: `1h` |

#### slv profile new http

Connect to a profile on a web server.

| Option | Meaning |
|---|---|
| `-n`, `--name` | Name on this computer, required. It can't have a `/`, `\` or `:` in it |
| `--url` | Folder with `environments.yaml`, required |
| `--auth-header` | A header for signing in, such as `Authorization: Bearer <token>` |
| `--allow-http` | Send it also to an address that starts with `http://`, where others can read it |
| `--read-only` | Such a profile is always read-only |
| `--sync-interval` | How old the copy may get. Default: `1h` |

#### Other profile commands

| Command | What it does | Also |
|---|---|---|
| `slv profile list` | List the profiles on this computer. `--format json` or `yaml` also tells where they come from | `ls` |
| `slv profile activate --name <name>` | Use this profile from now on | `set`, `set-active`, `active`, `current`, `default` |
| `slv profile sync` | Update the copy of the active profile now, and show the rule of your team | `pull` |
| `slv profile rm --name <name>` | Remove the copy of a profile that is not active | `remove`, `delete`, `del` |

### slv web

Open the [web interface](#web-interface) for the vaults in this folder and below, only on this computer.

| Option | Meaning |
|---|---|
| `-p`, `--port` | Use this port. Without it, SLV takes a new one every time, which is [safer](#how-the-connection-is-protected) |
| `--no-open` | Only show the link, and don't open a browser |
| `--timeout` | End the connection after this time without use, between `10s` and `24h`. Default: `15m` |

### Other commands

| Command | What it does |
|---|---|
| `slv tui` | Open the [terminal interface](#terminal-interface). Also: `ui`, `interactive`, `menu`, `dashboard` |
| `slv version` | Show the version, also with `--format json` or `yaml`. Also: `slv --version`, `slv -v` |
| `slv completion <shell>` | Print the completion script for `bash`, `zsh`, `fish`, `powershell` or `elvish`. With `--no-descriptions`, it suggests names without explanations |
| `slv system reset` | Delete everything that SLV keeps on this computer: your environment and all profiles. Vaults stay, and so does what is in the [keychain](#files-on-your-computer). `--yes` skips the question, unless an environment is registered. Also: `purge`, `prune`, `clean`, `clear`, and `systems` for `system` |

### Results and messages

The result of a command goes to the standard output. Everything else goes to the error output: questions, what SLV has done, hints, warnings and errors. So a file or another program only gets what it should:

```bash
# The file only gets the value, even if SLV asks for a password.
slv vault get -v shop.slv.yaml -n TLS_KEY > server.key
```

- `--quiet` leaves out what SLV has done, and the hints. Everything that needs your attention is still there.
- Colors, the `✓` and shortened public keys are only there in a terminal. Files and other programs get the whole keys.
- In a terminal, press `y` for yes, and `n` or Esc for no. Enter means what has the capital letter: `[y/N]` is no, and `[Y/n]` is yes. Only what nobody can undo needs the whole word `yes`, and Enter behind it. A script can write `y` to the input, but options such as `--force` and `--yes` are clearer.

### Data for scripts

Tables and sentences are for people, and may look better in a later version. For scripts, there is `--format json` and `--format yaml`:

```bash
# The names of all secrets
slv vault -v shop.slv.yaml --format json | jq -r '.secrets[].name'

# The vaults that are broken
slv vault list -r --format json | jq -r '.[] | select(.error) | .file'

# A machine that can read a vault. It needs the secretKey in $ci.
ci=$(slv env new service direct --name ci --format json)
key=$(echo "$ci" | jq -r .publicKey)
slv vault access grant -v shop.slv.yaml -k "$key"
```

| Command | What you get |
|---|---|
| `slv vault` | `file`, `name`, `publicKey`, the `secrets` and the `readers`, but no values. This takes no key. `namespace` and `type` are there if the vault has them |
| `slv vault list` | A list with the same for every vault. If one is broken, there is only its `file` and the `error` |
| `slv vault get` | The [values](#read-secrets) |
| `slv vault history` | A list of [changes](#slv-vault-history) |
| `slv env ls` | A list of environments with `name`, `email`, `type`, `tags` and `publicKey` |
| `slv env show`, `slv env new`, `slv env set-self` | One environment. It can also have its `definition`, the `binding`, the `secretKey` and the `cluster` |
| `slv profile list` | A list of profiles with `name`, `isActive`, `type`, `address`, `branch`, `isReadOnly` and `syncedAt`, or with an `error` |
| `slv version` | `version`, `builtAt`, `release`, `commit`, `website`, `platform` and `rustVersion` |

- Each of the `secrets` has its `name` and `isPlaintext`, and `encryptedAt` if it is not plain text. In a vault with fingerprints, there is also the `hash`.
- Each of the `readers` has its `publicKey`, and `isSelf` and `isRoot`. The `name` and the `type` are there if your profile knows them.
- An empty list is `[]`. Later versions may add more fields.

### Exit codes

| Code | Meaning |
|---|---|
| `0` | All went well, or there was nothing to do |
| `1` | Something went wrong, and the message says what. Also if somebody has answered a question with no, or if nobody was there to answer it. Then nothing has changed |
| `2` | The command isn't right, for example because of an unknown option. SLV has not even tried it |
| `3` | Something that the command names doesn't exist: a vault, a secret, an environment, a profile, a commit or a file |
| `4` | No access: there is no key, or it doesn't open the vault, or the password is wrong or missing |
| `141` | The program that reads the output has stopped reading, like `head` after its last line |

`slv vault run` ends with the code of the program. If a signal has ended it, your shell shows 128 and the number of the signal, as always. If the program doesn't start, SLV uses the same codes as other tools of this kind:

| Code | Meaning |
|---|---|
| `125` | Something went wrong before, for example because SLV can't open the vault |
| `126` | The program is there, but can't be started |
| `127` | There is no such program |

A warning doesn't change the exit code. Up to version 0.32.0, every problem had the code `1`, and the answer no had the code `0`.

## Reference

Everything to look up: settings, files, formats and messages.

### Environment variables

| Variable | Meaning |
|---|---|
| `SLV_ENV_SECRET_KEY` | Secret key of the environment (`SLV_ESK_…`) |
| `SLV_ENV_SECRET_BINDING` | Secret binding of the environment (`SLV_ESB_…`) |
| `SLV_ENV_SECRET_PASSWORD` | Password for a binding that is locked with one |
| `SLV_APP_DATA_DIR` | Another [folder](#files-on-your-computer) for SLV's own files |
| `SLV_K8S_NAMESPACE` | The namespace of SLV in your cluster, for `--env-k8s` and `slv env show k8s`. Default: `slv` |
| `SLV_TUI_MOTION` | `off` stops animations in the terminal interface |
| `SLV_TUI_HIGH_CONTRAST` | `1` for stronger colors in the terminal interface |
| `NO_COLOR`, `FORCE_COLOR` | Never or always use colors |
| `SLV_INSTALL`, `SLV_REPO` | Folder and repository for the install scripts |

For cloud keys, SLV also understands the usual variables of [AWS, Google Cloud and Azure](#a-machine-with-a-cloud-key).

These are for the container in Kubernetes. The chart sets what you need:

| Variable | Meaning | Default |
|---|---|---|
| `SLV_MODE` | `k8s_operator` or `k8s_job`. Without it, the image is the normal command | |
| `SLV_K8S_ENV_SECRET` | Secret with the key or the binding | `slv` |
| `SLV_K8S_NAMESPACE` | Namespace of that secret. `NAMESPACE` works too | that of the pod |
| `SLV_DISABLE_WEBHOOKS` | `true` turns off the check on apply. With the chart, set `operator.webhook.enabled` to `false`, so that Kubernetes doesn't ask for it either | `false` |
| `SLV_DISABLE_CERT_ROTATION` | `true` if you bring your own certificate | `false` |
| `SLV_WEBHOOK_SERVICE_NAME`, `SLV_WEBHOOK_VWH_NAME`, `SLV_WEBHOOK_SECRET_NAME` | Names of the service, the configuration and the certificate | as in the chart |
| `SLV_WEBHOOK_CERT_DIR` | Folder with a certificate of your own | `/tmp/k8s-webhook-server/serving-certs` |
| `SLV_WEBHOOK_CA_NAME`, `SLV_WEBHOOK_CA_ORG` | Names in the certificate authority | `slv-webhook-ca`, `slv` |
| `SLV_CA_CERT_DURATION`, `SLV_SERVER_CERT_DURATION` | How long certificates are valid | 3 years, 1 year |
| `SLV_LOOKAHEAD_INTERVAL` | How long before the end they are renewed | 7 days |
| `SLV_ROTATION_CHECK_FREQUENCY` | How often SLV checks that | 24 hours |

The operator also has the options `--leader-elect`, `--metrics-bind-address` (`:8080`), `--health-probe-bind-address` (`:8081`), `--metrics-secure` and `--enable-http2`. The address `0` turns off metrics or health checks.

### Files on your computer

| System | Folder |
|---|---|
| macOS | `~/Library/Application Support/slv` |
| Linux | `~/.config/slv`, or `slv` in `XDG_CONFIG_HOME` |
| Windows | `%AppData%\slv` |

| File | What is in it |
|---|---|
| `.self` | The environment of this computer, with its locked key |
| `profiles/.profiles.yaml` | Which profile is active |
| `profiles/.setup.lock` | Always empty. It keeps two commands apart that create a profile at the same time |
| `profiles/<name>/.profile.yaml` | Where the profile comes from. Tokens and keys are encrypted |
| `profiles/<name>/.update.lock` | Always empty. It keeps two commands apart that update or change the profile at the same time |
| `profiles/<name>/data/` | The copy of the profile |
| `keystore/` | Replaces the keychain if there is none |
| `tui-recent.json` | Vaults that you opened last in the terminal interface |
| `web.json` | What you have chosen in the web interface: light or dark, and whether the guide and the folders are open |

Only your user can open the folder and read these files. If the folder was there before SLV, its permissions stay as they are.

In the keychain, everything from SLV has the service name `slv`.

### Names of keys and texts

Everything from SLV starts with `SLV_`, then two or three letters that say what it is, then Base32 text.

| Starts with | What it is | Secret? |
|---|---|---|
| `SLV_EPK_` | Public key of an environment | No |
| `SLV_ESK_` | Secret key of an environment | **Yes** |
| `SLV_ESB_` | Secret key of an environment, locked with a password or a cloud key | Keep it private if it is locked with a password |
| `SLV_EDS_` | Definition of an environment | No |
| `SLV_VPK_` | Public key of a vault | No |
| `SLV_EWK_` | Secret key of a vault, encrypted for one environment | No |
| `SLV_VSS_` | A value, encrypted with the key of a vault | No |

### The vault file

| Field | Meaning |
|---|---|
| `apiVersion`, `kind` | Always `slv.sh/v1` and `SLV` |
| `metadata.name` | Name of the vault, and of the secret in Kubernetes |
| `metadata.namespace` | Namespace in Kubernetes |
| `metadata.annotations` | Copied to the secret. SLV writes its version to `slv.sh/version` |
| `type` | Type of the secret in Kubernetes |
| `spec.slvConfig.publicKey` | Public key of the vault |
| `spec.slvConfig.wrappedKeys` | The key of the vault, once for each reader |
| `spec.slvConfig.hash` | `true` if fingerprints are stored |
| `spec.slvData` | Names and values |

SLV also opens files that only have `slvConfig` and `slvData`, and writes them back in the full form. References have the form `{{SLV.<vault>.<secret>}}`. The [schema](https://github.com/amagioss/slv/blob/main/k8s/crd/slv.sh_slvs.yaml) for Kubernetes is in the repository.

### The files of a profile

`environments.yaml` has the environments, sorted by public key, and the root environment. You can edit it by hand and review it like code.

```yaml
root:
    name: recovery
    publicKey: SLV_EPK_...
    type: service
environments:
    SLV_EPK_...:
        name: ci
        publicKey: SLV_EPK_...
        tags:
            - build
        type: service
```

Post-quantum keys are too long for a normal YAML name. SLV then writes `? SLV_EPK_…` and `: ` on two lines, which is also valid YAML.

`settings.yaml` (or `.yml`) has the rules of your team. It is optional, and there is one rule so far:

| Name | Values | Meaning |
|---|---|---|
| `accessOnlyForTeam` | `block`, `warn` | [Who gets access to vaults](#give-access-only-to-your-team) |

### Messages and what to do

Every error starts with `error:`, and often there is a line below it that says what to do. This table has more. Up to version 0.32.0, some messages had other words, which are in brackets here.

| Message | Reason and remedy |
|---|---|
| `SLV has no key on this computer` (`environment access not configured`) | Set `SLV_ENV_SECRET_KEY`, or create an environment with `slv env new self`. |
| `this environment can't read the vault` (`vault is not accessible by the environment`) | Your key works, but it is not a reader of this vault. Ask for access, and check [which key](#which-key-slv-uses) SLV uses. |
| `failed calling webhook …` | Kubernetes can't reach the operator. If it has just been installed, wait a moment. Otherwise, look with `kubectl get pods -n slv`. |
| `the secret … is already controlled by …` | Something else in the cluster made this secret. Give the vault another name, or delete the secret. |
| `SLV needs the secret … in this namespace itself …` | The key of the operator is in this secret. Give the vault another name, or put it into another namespace. |
| `there is no secret … in the namespace …` | The cluster has no key yet, see [Install the operator](#install-the-operator). |
| `the environment is locked with a password, and nobody is there to type it` (`password not set`) | Set `SLV_ENV_SECRET_PASSWORD`, or use a plain or cloud key on machines. |
| `the password is wrong` (`invalid password`) | If an old one is saved in the keychain, delete the entry of the service `slv` there. |
| `SLV_ENV_SECRET_KEY has something else in it …` (`invalid secret key format`) | A secret key starts with `SLV_ESK_`. A text with `SLV_ESB_` belongs into `SLV_ENV_SECRET_BINDING`. |
| `SLV_ENV_SECRET_BINDING has something else in it …`, `this is not a secret binding, or only a part of one` | A binding starts with `SLV_ESB_`. Maybe the end is missing. |
| `there is no vault …` (`vault not found`) | The file doesn't exist here. `slv vault list -r` shows those in this folder and below. |
| `… exists already` | SLV never overwrites a vault. Choose another name. |
| `… is not a vault` | The file has no public key of a vault in it. Maybe you meant another one. |
| `a vault at a web address can only be read` | Get the file, change it, and put it back. |
| `no environment of the profile … fits …` (`no matching environments found`) | Look with `slv env ls`, and update with `slv profile sync`. |
| `this computer has no environment of its own` | `--env-self` and `slv env show self` need one. Create it with `slv env new self`. |
| `nobody could open the vault any more …` | You tried to remove the last reader. Add another one first. |
| `the vault has no readers …` | Maybe they got lost in a merge. Get an older version from Git. |
| `the encrypted text is damaged` | Something in the vault is not as SLV has written it, maybe after a merge. Get an older version from Git. |
| `the vault is in no Git repository …` | SLV reads the [history](#see-what-has-changed) from Git, so commit the vault first. |
| `there is no commit … in this repository` | Look for the ID with `slv vault history`. If the repository was cloned without its past, get that first. |
| `there is no secret … in the vault of …` | If this commit has removed it, the value is in the one before. The message says how to write that. |
| `this environment can't read the vault as it was at …` | It was no reader at that time, and the vault has had another key since then. Ask somebody who could read it. |
| `… is not owned by current user …` | The repository belongs to somebody else, so Git and SLV don't trust it. If you do, use the command in the message. |
| `a newer version of SLV has made this` (`unsupported cryptography version`) | Update yours. |
| `… can't be the name of a secret …` | A name can have letters, digits, `_`, `-` and `.`. If you import a file, change the name there. |
| `… is already in …` (`the name … already exists`), `… has a newer value of …` | The vault has this secret, and SLV couldn't ask whether to replace it. Add `--force` if you want that. |
| `…, because nobody has confirmed it` | The command asks a question first, and there was no terminal for the answer. Run it in one. |
| `only YAML, JSON or .env with a text for every name can be imported …` (`invalid import data format`) | The file has more than one level, or a line that is not a name with a value. The end of the message says where. |
| `a file that is neither JSON nor YAML becomes one secret, which needs a name` | Give it one with `-n`. |
| `the value of … has a zero byte in it …` | No environment variable can have that. Store it as Base64, or in a vault of its own. |
| `there is no active profile` (`active profile not set`) | Create a profile, or choose one with `slv profile activate`. |
| `the profile … can only be read` | It is on a web server, or somebody has added it with `--read-only`. |
| `the server has refused the change: …` | The end of the message is what the server says. Maybe your team [reviews changes first](#review-changes-to-the-profile), so add `--propose`. Up to version 0.34.0, SLV said that the change was made, although nobody else had it. |
| `the server has refused the branch …` | It doesn't take every branch, or not from you. Its reason is at the end. Change `environments.yaml` yourself then, on a branch that it takes. |
| `the active profile can't be removed` | Activate another profile first. |
| `invalid git URL: …` | The address must end with `.git`. |
| `reference 'refs/heads/…' not found` | The repository is empty. Add a first commit, then create the profile again. |
| `the profile has a root environment already` | There can only be one. Change it in `environments.yaml`. |
| `… is not in the profile …, and only its environments get access` | Your team has [a rule](#give-access-only-to-your-team) for that. Ask the person whose key it is, but not in the chat that it came from. If it belongs to your team, add it to the profile first. |
| `the file settings.yaml of the profile … can't be used: …` | There is a mistake in it, and the end of the message says which one. Until somebody repairs it in the repository, nobody else gets access to a vault. Everything else still works. |
| `the root environment can't be read: …` | The profile is damaged, so SLV doesn't know who else has to get access. Repair `environments.yaml` in the repository, or activate another profile. |
| `others on the way could read the credentials …` | The address starts with `http://`. Use `https://`, or add `--allow-http` if that is no problem in your network. |
| `failed to read environments.yaml from …`, `the server has answered with 403 …` | The server has answered with something else. If it wants you to sign in, pass a header with `--auth-header`. |
| `… is a link that leads out of the repository` | Somebody has put a link in place of a file in the profile. It could lead to any file on your computer, so SLV doesn't follow it. Find out who has changed the repository. |
| `… can't be reached: …`, `… timed out` | The server doesn't answer. Check the address and your network. |
| `SSH agent not available: …` | Start an SSH agent, or pass a key with `--ssh-key`. |
| `SSH doesn't know this server yet …` | Connect to it once, for example with `ssh git@github.com`, and compare the fingerprint that `ssh` shows with the one that the server has published. If `ssh` warns that the key has changed, ask somebody who looks after the server first. |
| `the server has refused the SSH key`, `the SSH agent has no key that the server accepts …` | Add your public key to your account on the server. Start the agent and add your key with `ssh-add`, or pass it with `--ssh-key`. |
| `the server has refused the user name or the token` | Maybe the token has expired, or it is for something else. Add the profile under another name with a new token, activate it, and remove the old one. |
| `the server asks for a user name and a token …` | Pass both with `--username` and `--token`. If the repository is public, check the address. |
| `please configure AWS access: …` | The machine has no valid credentials for AWS, or its role may not use the key. The end of the message says what AWS has answered. |
| `there are no credentials for Google Cloud …` | SLV has found none in the [usual places](#a-machine-with-a-cloud-key). |
| `… no root certificates …`, `… UnknownIssuer` | The system doesn't know whom to trust. Install the package `ca-certificates`, or copy the certificates [from the SLV image](#containers). |
| `this is not the ARN of a key in AWS KMS` | Maybe it is that of an alias. Use the ARN of the key itself. |
| `invalid Azure Key Vault URL: …` | The address must be `https://<name>.vault.azure.net/`, with the slash. |
| `… needs a terminal, because it asks there …` | `slv web` lets no browser in without you. Start it in a terminal, not in the background or from a script. |
| `port … can't be used: …` | Another program uses it. Choose another one behind `--port`, or leave it out. |
| `SLV has no folder for its files …` | The variable `HOME` is not set. Set it, or `SLV_APP_DATA_DIR`. |
| `mapping values are not allowed …`, `could not find expected ':'` | SLV 0.26.0 to 0.27.0 wrote a broken `environments.yaml` when a profile had post-quantum keys. Update SLV and [repair the file](#repair-a-broken-profile). |

Warnings start with `warning:` or, in the terminal interface, with `Please note:`. The command goes on:

| Warning | Reason and remedy |
|---|---|
| `… contains the values of a Kubernetes secret in plain text …` | The file came from a secret in a cluster, with a copy of all values in an annotation. [Change these secrets](#turn-a-secret-into-a-vault). |
| `the profile … can't be updated …` | SLV has used its copy, which may be out of date. `slv profile sync` shows if it works again. |
| `the profile … comes from … without encryption …` | Its address starts with `http://`, so somebody on the way could change it. Create it again with `https://`. |
| `… never got from this computer to the server …` | You have changed a profile, but nobody else has seen that: the server has refused it, which versions up to 0.34.0 didn't notice, or somebody has stopped SLV too early. Look at the list with `slv env ls`, and make the change again if it is still missing. |
| `… is not in the profile …, although only its environments should get access` | Your team wants to know about that, see [Give access only to your team](#give-access-only-to-your-team). If it was a mistake, take the access away with `slv vault access rm -k SLV_EPK_...`, and change the secrets. |
| `the file settings.yaml of the profile … has something in it that this version of SLV doesn't know: …` | Maybe a name is wrong, and then the rule doesn't apply. Or it is a rule for a newer version, so update SLV. |
| `the file settings.yaml of the profile … can't be updated …` | The web server has sent the list of the environments, but not this file. Look at its permissions there. |
| `older changes are missing …`, `some versions of the vault are missing …` | The repository was cloned without them. The command in the message gets them. |
| `whoever has lost access may still know what was restored …` | These environments can't read the vault any more, but could read the old value. Better put in [a new one](#change-a-secret). |
| `deref can't turn … into what it was before …` | A value would mean something else in quotes, see [Keep secrets out of configuration files](#keep-secrets-out-of-configuration-files). Or the file is YAML, but its name doesn't end with `.yaml` or `.yml`. |
| `the checksum of the download could not be verified` | The install script found no program that can do this, or no checksums in the release. SLV is installed. |

#### Repair a broken profile

Run this in the repository of the profile, then commit and push. Everyone should use SLV 0.27.1 or later.

```bash
perl -pi -e 's/^( +)(SLV_EPK_\w{1000,}):$/$1? $2\n$1:/' environments.yaml
```

## Inside SLV

For everyone who wants to understand the code, build SLV or improve it.

### Architecture

SLV is written in Rust. One program contains everything, and the variable `SLV_MODE` decides whether it is the command or the operator.

| Crate | What it does |
|---|---|
| `slv-core` | Everything that matters: encryption, vaults and their history, environments, profiles, keychain, cloud keys |
| `slv-cli` | The commands |
| `slv-tui` | The terminal interface |
| `slv-web` | The web interface: the server for the page, the encrypted connection, and what the terminal shows meanwhile |
| `slv-k8s` | Operator, job, check on apply and certificates |
| `slv-sharedlib` | The C library |
| `slv-app` | Puts it all together in `slv` |

<!-- flow: terminal: Commands, pages, operator, library | gear: slv-core | lock: xipher | file: Vaults -->

All ways to use SLV go through `slv-core`, so they behave the same and read the same files. When it opens a vault, this happens:

1. **Load.** Read the YAML file, or download it.
2. **Find the key** of the environment, in [this order](#which-key-slv-uses). If it is locked, unlock it with the password or the cloud.
3. **Unlock the vault.** Look for an entry in `wrappedKeys` that belongs to this key, and decrypt it. The result is the key of the vault.
4. **Decrypt** a value when it is needed, and not before.

When you change something, SLV writes the whole file anew, always in the same order. This keeps the changes in Git small.

Files of all older versions stay readable. There are some in the folder `tests/fixtures`, and tests read them.

### Build and test

You need [Rust](https://rustup.rs) (the version in `rust-toolchain.toml` is installed by itself), a C compiler and CMake.

```bash
cargo build -p slv-app
./target/debug/slv version

cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

To try the commands, the terminal interface and the web interface as a person would:

```bash
python3 tests/terminal/cli.py target/debug/slv
python3 tests/terminal/tui.py target/debug/slv
python3 tests/terminal/completion.py target/debug/slv
python3 tests/web/web.py target/debug/slv
```

Use `SLV_APP_DATA_DIR` when you try things out, so that your own environment and profiles stay as they are. This website is in the folder `website`. `npm install` and `npm start` show it on your computer. The page of the web interface is made there as well, with `npm run app`. The result is a part of the repository, so you don't need Node.js to build SLV.

### Contribute

Bug reports, ideas, documentation and code are all welcome.

1. For anything bigger, open an [issue](https://github.com/amagioss/slv/issues) first.
2. Fork the repository, and create a branch.
3. Make the change, with a test for it. If it changes how SLV behaves, change this document too. It is the file `website/content/docs.md`, and a test makes sure that it covers all commands and options.
4. Run the checks above.
5. Open a pull request that says what changes and why.

Keep the formats stable. People have vaults from years ago, and every version has to read them.

### License

SLV is free software under the [MIT license](https://github.com/amagioss/slv/blob/main/LICENSE). By contributing, you agree that your work is published under it.
