# cargo-odra

A cargo utility that helps to create, manage and test your smart contracts
written using Odra framework.

This is the tooling only. The framework you write contracts against is
[Odra](https://github.com/odradev/odra), and the guides are at
[odra.dev/docs](https://odra.dev/docs) — start there if you are new.

## Table of Contents

* [Prerequisites](#prerequisites)
* [Install](#install)
* [Usage](#usage)
* [Commands](#commands)
* [Account management (multisig)](#account-management-multisig)
* [Workspaces](#workspaces)
* [Contracts from dependency crates](#contracts-from-dependency-crates)
* [Templates](#templates)
* [Working with an AI agent](#working-with-an-ai-agent)
* [Links](#links)
* [Contact](#contact)

## Prerequisites

- Rust toolchain installed (see [rustup.rs](https://rustup.rs/))
- The `wasm32-unknown-unknown` target: `rustup target add wasm32-unknown-unknown`
- wasm-strip tool installed (see [wabt](https://github.com/WebAssembly/wabt))
- wasm-opt tool installed (see [binaryen](https://github.com/WebAssembly/binaryen))

The [Installation guide](https://odra.dev/docs/getting-started/installation) walks through all of
them and is kept up to date with the current release. On Ubuntu or WSL, use
[Ubuntu / WSL setup](https://odra.dev/docs/getting-started/ubuntu-wsl-setup) — it has the exact
commands, verified on a clean machine.

> [!IMPORTANT]
> `wasm-opt` must be **binaryen 121 or newer**. `cargo-odra` passes `--llvm-memory-copy-fill-lowering`,
> which older versions reject — and the resulting error says `is it installed?` rather than pointing
> at the version. Ubuntu 24.04 ships 108 and 26.04 ships 120, so install it from the
> [binaryen releases](https://github.com/WebAssembly/binaryen/releases) rather than from your
> distribution's package manager.

## Install

Use `cargo` to install `cargo-odra`:

```bash
$ cargo install cargo-odra --locked
```

It needs Rust 1.96 or newer: some locked dependencies (`cargo-util-schemas`, `kstring`) require it.

## Usage

To create a new project use `init` or `new` command:

```bash
$ cargo odra new --name myproject && cd myproject
```

A sample contract - Flipper - will be created for you, with some sample tests.
To run them against OdraVM, simply type:

```bash
$ cargo odra test
```

If you want to test your code using real backend VM type:

```bash
$ cargo odra test -b casper
```

### Parallel builds

Every contract is a separate `cargo build` of the same crate, since the contract is chosen with a
cfg flag, so `cargo odra build` and `cargo odra test -b casper` can build several contracts at the
same time: as many as given with `--jobs` (`-j`) or the `CARGO_ODRA_JOBS` environment variable,
which suits CI. One at a time unless asked, because every job past the first builds in its own
target directory under `target/cargo-odra`, which compiles the dependencies once more on its first
use (a few hundred MB for a typical project); `cargo clean` removes them with the rest. A build
keeps less than one CPU busy on average, so on a 4-CPU machine four jobs finish in about a third of
the time of one. Schemas are generated one at a time: a run costs about a second once the crate is
compiled, while a worker's copy of the host dependencies would take close to 1 GB.

### Up-to-date wasm and schema files are not rebuilt

Cargo rebuilds the contract crate at every build, since each contract is chosen with a cfg flag, so
cargo-odra keeps its own fingerprint per wasm file and per schema file: a hash of every project
file it was generated from (what Cargo's dep-info lists, build script and embedded schema
included), of the manifests, `Cargo.lock`, the Cargo and rustup configuration, the toolchain, the
build flags and the output itself. A contract whose fingerprint still matches is skipped. The
fingerprints live under `target/cargo-odra/fingerprints`, per project, so `cargo clean` discards
them; deleting a wasm or schema file also forces its regeneration.

## Commands

* `new` - creates a new project in a new folder (without `-s`, on the newest `odra` on crates.io),
* `init` - creates a new project in an existing folder that is empty or holds only hidden folders
  such as `.git` or `.claude`,
* `build` - builds the contracts, generates schema and wasm files (use `--skip-schema` to skip schema generation),
* `test` - runs tests (with `-b casper`, generates the schema and builds the wasm files first; `--skip-schema` skips the schema),
* `generate` - generates sample contract,
* `list-templates` - lists available templates,
* `clean` - removes temporary files (builders and wasm files),
* `completions` - generates autocomplete script for given shell,
* `account` - reads and changes a Casper account's associated keys and thresholds (see below),
* `tx` - signs, checks, merges and sends a transaction that several associated keys sign,
* `cli` - runs the project's command line tool (the binary built from `cli.rs`) from the project root,
* `generate-client` - builds what a web page needs: the TypeScript client of the contracts
  (`<project>_client/pkg-web`) and odra-storage-reader of the project's Odra (`<project>_reader/pkg-web`);
  with `--web <dir>`, also the deployed addresses (`<dir>/public/contracts.<chain>.json`) and the
  contracts' schemas (`<dir>/public/schemas/`). Needs `wasm-pack`.
* `nctl up` / `nctl down` - starts and stops a local Casper network (NCTL in Docker); `up` waits for
  the first block and writes the project's `.node-keys/` and `nctl.env` (`--cors` for a web page).
* `doctor` - checks every tool Odra needs (in a project, the toolchain it pins and its wasm target)
  and prints the install command for what is missing.

To see exact syntax of each command, type `cargo odra command_name --help`.

### Running the project's CLI

A generated project has a command line tool in `bin/cli.rs` (`<project>_cli`) that deploys and calls
its contracts. `cargo odra cli` runs it from the project root, without its name, and passes the
arguments as they are:

```bash
$ cargo odra cli --livenet-env nctl deploy
$ cargo odra cli --livenet-env nctl --secret-key .node-keys/secret_key_1.pem contract Shop buy --attached_value 5cspr --gas 8cspr
```

`--livenet-env` and `--secret-key` are the CLI's own flags (Odra 2.13): the livenet settings of
`nctl.env` and a second account's key, without variables in front of the command. The exit code is
the CLI's.

### Where the wasm files land

A contract's wasm is written once, to `wasm/` at the project root, and `cargo odra clean` removes
it. In a workspace that root directory is the only copy: Odra 2.10.0 looks for
`wasm/<Contract>.wasm` in the working directory and then in each directory above it, so a test in
any member finds it. Odra 2.9 and older looked in the working directory only, so a workspace project
on those versions needs `cargo-odra` 0.1.x, which copied the wasm into the member that defines the contract.

## Account management (multisig)

A Casper account can require several signatures: its associated keys have weights, and two
thresholds say how much weight the signers of a transaction need, `deployment` to send it and
`key_management` to change keys and thresholds. `cargo odra account` reads and changes them. It
works outside an Odra project too.

```bash
cargo odra account info [<key>]                  # keys, weights, thresholds, balance
cargo odra account set-key <key> --weight 2      # add a key, or change its weight
cargo odra account remove-key <key>
cargo odra account set-thresholds --deployment 2 --key-management 3
cargo odra account configure --set-key <key>:1 --remove-key <key> --deployment 2 --key-management 2
```

* `<key>` is a public key in hex (`01` + 64 characters for ed25519, `02` + 66 for secp256k1) or an
  account hash (64 hex characters, with or without the `account-hash-` prefix).
* The node, the chain and the signing key come from the variables odra-cli uses, also read from
  `.env`: `ODRA_CASPER_LIVENET_NODE_ADDRESS`, `ODRA_CASPER_LIVENET_CHAIN_NAME`,
  `ODRA_CASPER_LIVENET_SECRET_KEY_PATH` (and `ODRA_CASPER_LIVENET_TTL`,
  `ODRA_CASPER_LIVENET_GAS_PRICE_TOLERANCE`, `CSPR_CLOUD_AUTH_TOKEN`). `--node-address`,
  `--chain-name` and `--secret-key` override them.
* The changed account is the signing key's own, or the one given with `--account` when the
  signing key is one of its associated keys.
* Every change is one transaction running the account manager session code of
  `odra-casper-account-manager`, which applies it in an order that never breaks a threshold on the
  way, so one key can set up a 2-of-2 account at once. `--gas` sets the payment limit in CSPR,
  2.5 by default. On a local Casper 2.0 network (NCTL) a change consumed 0.17 to 0.5 CSPR, but a
  `configure` once needed more than 2.5 (out of gas, exit code 54): raise `--gas` then. Testnet
  charges the whole limit, not only the gas consumed, so a higher limit costs more there.

Before sending, the command reads the account, shows it before and after the change, and checks
the result:

* it stops with an error when the node would reject the change: a threshold above the total weight
  of all keys, `deployment` above `key_management`, a weight or threshold of 0, more than 100 keys,
  removing a key the account does not have;
* it warns and asks `[y/N]` when you are about to remove your own key, when your key would no longer
  reach a threshold, when the total weight equals `key_management` (losing any key would lock key
  management). `--yes` answers for you; without a terminal and without `--yes` nothing is sent.

### Changes that need several keys

When your key alone does not reach the account's current `key_management` threshold, the change
is not sent: it is signed by your key and handed to the other associated keys, with the longest
TTL the node accepts (`transactions.max_ttl` of its chainspec, 2 hours on Casper 2.x).

* By default it becomes an awaiting transaction on CSPR.cloud (needs `CSPR_CLOUD_AUTH_TOKEN` and a
  CSPR.cloud plan with the awaiting transaction API). The command prints its hash and waits until
  CSPR.cloud sends it; `Ctrl+C` leaves it pending. CSPR.cloud sends a transaction as soon as its
  signatures reach the account's **`deployment`** threshold, not `key_management`, so this path
  is taken only when the two thresholds are equal. On an account with `deployment` below
  `key_management` the command stops before creating anything (the transaction would be sent with
  too few signatures and fail, the payment charged): use `--offline`.
* With `--offline <dir>` the transaction is written to `<dir>/<hash>.json`, to pass around by any
  means, and the command prints your signature as one `odra-sig:...` line. This works for any
  thresholds.

The other signers use `cargo odra tx`, outside any project, with their own key:

```bash
cargo odra tx sign <hash|file>      # shows the change and who signed, asks, adds your signature
cargo odra tx status <hash|file>    # signers, weights, missing weight, expiry, execution
cargo odra tx merge <file> <odra-sig...|signed file...> --output <file>   # offline
cargo odra tx send <hash|file>      # sends it once the signatures are enough, waits
```

`tx sign` decodes what an account manager transaction changes from the transaction itself and
shows it before and after, so you review what you sign, not a description you were sent. It
refuses to sign with a key that is not an associated key of the account (the node would reject the
transaction) and signs a file in place, printing the `odra-sig:...` line too. On CSPR.cloud it
refuses a signature that would bring the weight to `deployment` (CSPR.cloud sends it then) without
reaching the threshold the transaction needs. Every signature read from CSPR.cloud, a file or an
`odra-sig` line is checked against the transaction's hash. `tx status` asks the node first: an
executed transaction shows `executed` or `failed: ...` as its status.

Exit codes of the multisig commands: 56 the key is not an associated key of the account, 57 the
signatures are not enough yet (`tx send`), 58 CSPR.cloud would send the transaction with too few
signatures.

## Workspaces

`cargo-odra` supports workspaces. To use it, simply move your `Odra.toml`
file into root of your workspace. If you have multiple odra crates in your
workspace, put all contracts in the same Odra.toml folder.

You can use a template to create a project with workspace:

```bash
$ cargo odra new --name myproject --template workspace && cd myproject
```

## Contracts from dependency crates

A contract does not have to live in your project. If the crate that defines it is a dependency,
put its crate name as the first segment of the `fqn`:

```toml
[[contracts]]
fqn = "odra_modules::erc20::Erc20"
```

```toml
# Cargo.toml of the crate that builds it
[dependencies]
odra-modules = "2.10.0"
```

`cargo odra build -c Erc20` then builds `wasm/Erc20.wasm` and `cargo odra schema -c Erc20`
writes `resources/casper_contract_schemas/erc20_schema.json`, exactly as for a local contract.
The build is driven by the crate that depends on the contract's crate: the project crate in a
single crate project, or the first workspace member that lists the dependency.

That crate has to reference the dependency somewhere in its Rust code — rust links a dependency
only where it is used, so a crate that never mentions `odra_modules` would produce a wasm without
a single entry point. If it does not use the crate already, add a plain import to its build
binaries:

```rust
// bin/build_contract.rs and bin/build_schema.rs
use odra_modules;
```

`cargo odra build` stops with an explanation instead of building an empty wasm when the reference
is missing.

Requires Odra 2.10.0 or newer. Odra gates a module's wasm entry points on
`ODRA_MODULE`; since 2.10.0 the value may be crate-qualified (`odra_modules::Erc20`), so two
crates defining a module of the same name no longer clash. `cargo-odra` passes the qualified
value only when the project's Odra is 2.10.0 or newer (or a git/path dependency); older releases
keep getting the bare struct name.

Next to a qualified `ODRA_MODULE`, `cargo-odra` sets `ODRA_MODULE__<crate>=<Struct>` for the crate
that defines the contract and `ODRA_BUILD_PROTOCOL=2`. Odra 2.11.0 and newer then rebuild only
that crate (and the crates that depend on it) when the contract changes, instead of every crate
with the `odra-build` build script; older releases ignore both variables.

Two contracts with the same struct name still cannot be listed together — the wasm and the
schema files are named after the struct.

## Templates

Templates are not bundled with this crate. `new`, `init` and `generate` download them at runtime
from the framework repository — [`templates/`](https://github.com/odradev/odra/tree/HEAD/templates)
in [odradev/odra](https://github.com/odradev/odra), indexed by `templates/templates.json`.

That means a template fix lands in the `odra` repo, not here, and `cargo odra list-templates` is
always the accurate list for the version you are targeting.

## Working with an AI agent

If you develop with Claude Code, install the
[Odra plugin](https://github.com/odradev/odradev-plugins). It drives this tool the way the
documentation describes — scaffolding, building, testing, and deploying — instead of guessing at
flags:

```
/plugin marketplace add odradev/odradev-plugins
/plugin install odra-plugin@odradev-plugins
```

Agents without the plugin should start from [odra.dev/llms.txt](https://odra.dev/llms.txt), an index
of the whole documentation set.

## Links

* [Odra framework repository](https://github.com/odradev/odra) — the framework, project templates
  and examples
* [Odra docs](https://odra.dev/docs) — guides and tutorials; see
  [Cargo Odra](https://odra.dev/docs/basics/cargo-odra) for these commands in depth
* [Odra API reference](https://docs.rs/odra/latest/odra/)
* [Odra Claude Code plugin](https://github.com/odradev/odradev-plugins) — skills for agentic Odra
  development
* [Discord](https://discord.com/invite/Mm5ABc9P8k)

## Contact

Write **contact@odra.dev**

<div align="center">
by <a href="https://odra.dev">odra.dev<a>
</dev>
