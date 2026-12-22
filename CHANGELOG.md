# Changelog

Changelog for `cargo-odra`.

## [Unreleased]

### Added
- Split builds for Odra 3 (odradev/odra#953). With Odra 3 (the version of `odra` in `Cargo.lock`, or
  `ODRA_BUILD_PROTOCOL=3` in the environment), `cargo odra build` builds each crate once for all its
  contracts (`ODRA_BUILD_PROTOCOL=3`, the contracts listed per crate in `ODRA_MODULE__<crate>`), cuts
  one wasm per contract out of it by its `__odra__<crate>::<Struct>__<fn>` exports, runs wasm-opt
  (which removes the other contracts' code), writes the contract's schema into the buffer the build
  reserved (`ODRA_SCHEMA_CAPACITY`, the largest schema rounded up to 4 KiB) and runs wasm-strip.
  `cargo odra schema` runs the schema binary once per crate (`odra::write_contract_schemas!()`).
  On the `examples` of Odra (58 contracts, 6 CPUs), schemas and wasm: 262 s from scratch and 30 s after a
  one-line edit, against 812 s and 460 s per contract with `--jobs 4`. A factory's `child = "<crate>::<Child>"` in
  `Odra.toml` is built along and its entry points, except `call`, are kept in the factory's wasm.
  Older Odra releases are built per contract as before (`ODRA_BUILD_PROTOCOL=2` forces it). New
  errors: a `bin/build_schema.rs` without `odra::write_contract_schemas!()` (65), an Odra that does
  not know protocol 3 (66), a child export that clashes with the factory's (67), a schema that
  cannot be written into its wasm (68), and wasm-opt without a readable version (69); a split build
  needs binaryen 121 or newer. `--jobs` has no effect on a split build.
- `cargo odra cli [args]`: runs the project's command line tool, the binary built from `cli.rs`
  (`<project>_cli`, or the `cli` member of a workspace project), from the project root with the
  arguments as they are, and exits with its exit code (#128). No name to look up; `--` is
  optional. With Odra 2.13 its `--livenet-env <name>` and `--secret-key <file>` choose the network
  file and the signing key, so a call as a second account needs no variables in front of it.
  No such binary, or more than one, is an error naming the binaries found (exit codes 59, 60).
- `cargo odra new` and `init` replace the `#odra_bdd_dependency` placeholder of a template with
  the `odra-bdd` dependency from the same Odra source as the others (odradev/odra#948), for
  templates that come with Cucumber scenarios. A template with this placeholder needs this
  version: an older cargo-odra leaves it as a comment and the scenarios do not compile.
- `cargo odra generate-client` also writes and builds `<project>_reader`: odra-storage-reader from
  where the project's Odra comes from (crates.io from 2.12.0, git or a local checkout), built with
  `wasm-pack --target web` into `pkg-web`, for a web page's reads of stored fields (#130). It adds
  the `target/` and `pkg-web/` of both crates to the project's `.gitignore`. With `--web <dir>` it
  writes `<dir>/public/contracts.<chain>.json` for every `resources/<chain>-contracts.toml`, in the
  format the client's `Contracts.fromPath` loads, and copies the contracts' schemas to
  `<dir>/public/schemas/<Contract>.json`; no deployed contracts is an error (exit code 61), and a
  contracts file it cannot read another (62).
- `cargo odra nctl up` / `down`: a local Casper network for the project (#131). `up` starts
  `makesoftware/casper-nctl:v203` as `mynctl` (ports 11101, 14101, 18101, 25101) unless it runs,
  waits for its first block (the RPC answers about 20 s earlier, and a transaction sent then
  fails), writes the keys of users 1 and 2 to `.node-keys/secret_key.pem` and `secret_key_1.pem`,
  writes `nctl.env` unless there is one, and adds `.node-keys/` and `nctl.env` to `.gitignore` when
  it does not cover them. `--cors` lets a web page from another origin call node 1's RPC. `down`
  stops the container. Needs Docker; errors exit with code 63.
- `cargo odra doctor`: one report of the tools Odra needs and the command that installs each missing
  one, for the platform (apt, dnf, pacman, Homebrew) (#132). Required: a C toolchain (the linker), rustup,
  the toolchain the project pins in `rust-toolchain(.toml)` and its `wasm32-unknown-unknown`
  target (outside a project, the default toolchain's), wasm-opt from binaryen 121 or newer, and
  wasm-strip. Optional: Node.js 20.19+, wasm-pack and Docker. Exits with code 64 when something
  required is missing or too old. It installs nothing: rustup's automatic install of a pinned
  toolchain is off for its checks. Tried on Fedora 45 and Arch Linux containers, bare and after the
  suggested installs.

### Changed
- `cargo odra new` and `init` without `-s` start the project on the newest `odra` on crates.io that
  is neither yanked nor a pre-release, read from the sparse index (no token, no rate limit), and
  fall back to the latest GitHub release only when crates.io cannot be reached (#129). The GitHub
  release can come days after the crates, and a project generated then started on the previous Odra.
- `cargo odra init` accepts a directory that holds only hidden directories, such as `.git` or the
  `.claude` folder Claude Code creates for project settings (#129). An existing repository is kept
  (`init` never created one). Any file, hidden or not, still stops it, since the template would
  skip a file that is already there, and the error now names what is in the way.
- `cargo odra build` also removes unused code from the wasm files: wasm-opt runs
  `--remove-unused-module-elements` after the lowering passes (#139). Nothing that runs changes,
  so calls cost the same gas, but a deploy is cheaper: `Erc20` of odra-modules goes from 277 KB to
  215 KB and its deploy from 267.5 to 178 CSPR in the Casper test VM; some contracts barely shrink.
  The first build after the update builds every contract again, as the passes are part of the
  wasm fingerprint.

### Fixed
- `cargo odra init` renamed the current directory to the project name after generating the
  project, so unless the directory already had that name it failed (`No such file or directory`
  with the directory moved, or `Directory not empty`). It now leaves the directory where it is.


## [0.2.2] - 2026-12-11

### Added
- `cargo odra account`: reads and changes a Casper account's associated keys, their weights and
  the `deployment` and `key_management` thresholds (#120). `info` shows them with the balance;
  `set-key`, `remove-key`, `set-thresholds` and `configure` (several changes in one transaction)
  send the account manager session code of `odra-casper-account-manager`. A key is a public key or
  an account hash, with or without the `account-hash-` prefix. The node, chain and key come from
  odra-cli's `ODRA_CASPER_LIVENET_*` variables or `.env`, so the commands work outside a project.
  Before sending, the change is shown before and after and checked: a threshold above the total
  weight or `deployment` above `key_management` stop the command, removing your own key or losing
  the weight to sign asks for confirmation (`--yes` answers it).
- `cargo odra account` on an account whose `key_management` threshold needs more than your key
  (#123): the change is signed by your key and handed to the other associated keys instead of
  being sent, as an awaiting transaction on CSPR.cloud (`CSPR_CLOUD_AUTH_TOKEN`; the command waits
  until CSPR.cloud sends it) or, with `--offline <dir>`, as a transaction file plus your
  `odra-sig:` line. Its TTL is the node's `transactions.max_ttl`. CSPR.cloud sends a transaction
  once its signatures reach the `deployment` threshold, so it is used only when `key_management`
  equals `deployment`; otherwise the command stops and asks for `--offline` (exit code 58).
- `cargo odra tx sign | status | merge | send` for the other signers (#123), outside any project:
  `sign` shows the change decoded from the transaction itself and who signed it, refuses a key
  that is not an associated key (exit code 56), asks, and adds the signature on CSPR.cloud or to
  the file; on CSPR.cloud it refuses a signature that would reach `deployment` but not the
  threshold the transaction needs (58). `status` asks the node first and shows the signers, the
  missing weight, the expiry, or how the node executed it; `merge` adds `odra-sig:` lines or
  signed copies of a file; `send` sends a transaction whose signatures are enough (57 when they
  are not) and waits for its execution.

### Changed
- `odra-casper-account-manager` and the new `odra-casper-signing` 2.12 from crates.io (Odra
  2.12.0, #125).
- `rust-version = "1.96"`: `cargo install --locked` already needed it (`cargo-util-schemas` 0.14,
  `kstring` 2.0.4).
- `deny.toml` ignores RUSTSEC-2026-0620 (curve25519-dalek 4 through casper-types' ed25519-dalek 2,
  as Odra does), and the lock takes pin-project-lite 0.2.19 (0.2.17 was yanked) and serde_json
  1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650).

## [0.2.1] - 2026-11-27

### Added
- `cargo odra build` and `cargo odra test -b casper` build several contracts at the same time
  when asked with `--jobs` (`-j`) or the `CARGO_ODRA_JOBS` environment variable. Every contract
  is a separate `cargo build` of the same crate, so they were built one after another, each
  taking a single CPU for about 5 seconds: the 71 contracts of the Odra repository took 6
  minutes, 90% of its `just test`; on 4 CPUs, four jobs finish in a third of the time of one.
  Cargo locks a target directory for the duration of a build, so every job past the first builds
  in its own target directory under `target/cargo-odra`, which compiles the dependencies once
  more on its first use (a few hundred MB for a typical project) and goes away with
  `cargo clean`; that is why one job stays the default. Schemas are generated one at a time: a
  run costs about a second once the crate is compiled, while a worker's copy of the host
  dependencies would take close to 1 GB.

- `cargo odra build`, `cargo odra schema` and `cargo odra test -b casper` skip a contract whose
  wasm or schema file is up to date. Cargo cannot tell, since the crate is rebuilt with a
  different cfg per contract, so cargo-odra keeps a fingerprint per wasm and per schema file
  under `target/cargo-odra/fingerprints`: a content hash of every project file it was generated
  from (Cargo's dep-info: sources, build script, the embedded schema), of the manifests,
  `Cargo.lock`, the Cargo and rustup configuration, the toolchain, the build flags and the
  output itself. Mtimes play no part, so a `git checkout` that leaves the content as it was keeps
  the files fresh. `cargo clean` discards the fingerprints, and deleting a wasm or schema file
  forces its regeneration.

### Changed
- `cargo odra build`, `cargo odra schema` and `cargo odra test -b casper` no longer make Cargo
  rebuild the crates that do not define the contract being built (#112). Every crate with the
  `odra-build` build script watches `ODRA_MODULE`, so a crate like `odra-modules` was rebuilt for
  every contract of a project that depends on it. The module is now also named in a variable of
  the crate that defines it (`ODRA_MODULE__my_token=Token`), together with
  `ODRA_BUILD_PROTOCOL=2`; Odra 2.11.0 then watches that variable only: 7.3 s to 5.1 s per
  contract in Odra's examples. `ODRA_MODULE` is still set, so older Odra releases build as
  before.
- wasm-opt and wasm-strip run on each wasm file right after it is built, instead of on all of
  them after the last build, and wasm-opt is checked for before the first build rather than
  after the last.
- `ODRA_MODULE` is passed to the `cargo build` of a contract instead of being set in the
  environment of cargo-odra itself, so it no longer leaks into the `cargo test` that
  `cargo odra test -b casper` runs afterwards.
- The schema binary is built with the dev profile instead of release. Its output does not depend
  on optimization, and the host crate is rebuilt once per contract, so under a release profile with
  LTO each contract cost about 20 seconds of CI time for the schema alone.

### Fixed
- Dependencies with security advisories: `rustls` 0.23.46 (RUSTSEC-2026-0346 to 0349), `rustls-webpki`
  0.103.17 (RUSTSEC-2026-0382), `webpki-roots` and `webpki-root-certs` 1.0.12 (RUSTSEC-2026-0381, 0383) and
  `url` 2.5.9 (RUSTSEC-2026-0592). `cargo odra new` writes the `date` of the template with `jiff` instead of
  `chrono`, which is unmaintained (RUSTSEC-2026-0543).
- A parallel build (`--jobs`) with no target directory yet, such as the first CI run of a branch, could
  fail with "failed to create directory `target/cargo-odra`: No such file or directory". The cargo of
  worker 0 creates the project's target directory as a temporary directory renamed into place, which
  replaces an empty directory of the same name, while the cargo of another worker was creating
  `target/cargo-odra` inside it. cargo-odra creates the target directory of every worker, with the
  `CACHEDIR.TAG` cargo writes, before the workers start.
- `cargo odra test -- --nocapture` passes the arguments after `--` to the test binary, as
  `cargo test -- --nocapture` does (#108). They were appended to `cargo test`'s own arguments, so
  the documented command failed with "unexpected argument"; `-- -- --nocapture` failed as well,
  only a lone name filter (`cargo odra test -- two`) got through.
  Arguments for `cargo test` itself now go before a second `--`:
  `cargo odra test -- --release -- --nocapture`; a command that passed only Cargo arguments
  (`cargo odra test -- --release`) needs a trailing `--`.
- The last argument after `--` is no longer taken for the test name filter:
  `cargo odra test -- two --nocapture` ran `cargo test --nocapture two`. The filter may be given
  before the `--` now (`cargo odra test two -- --nocapture`), which was refused.
- `cargo odra schema` asks for the schema binary with `--package` in a workspace, like the wasm
  build does (#109), so two members with a binary of the same name no longer break it.
- `cargo odra generate-client` works in a single crate project, such as one from the `full`
  template; it stopped with "Project is not a workspace." (#104). A workspace was only needed
  to list the client crate in its `exclude`, and a project without a workspace has nothing to
  keep the client out of, so its `Cargo.toml` is left as it is.
- `cargo odra build` fails when the wasm it built has no `call` entry point, instead of saving a
  file that cannot be installed (#110). That is what a contract from a dependency crate builds
  into when nothing in the host crate refers to the crate, and the check of the sources before
  the build passed on a mention in a comment. The check of the sources also accepts
  `odra::link_contract_crates!()` (Odra 2.11.0), which makes the reference from `Odra.toml`, so a
  project using it lists a dependency's contract without editing its binaries.

## [0.2.0] - 2026-11-05

### Changed
- **A workspace project now needs Odra 2.10.0.** A contract's wasm is written once, to the `wasm`
  directory at the project root, and nowhere else (#97). 0.1.x also copied it into the crate that
  defines the contract, leaving a duplicate that went stale and that the Casper test VM could pick
  up instead of the freshly built one. Odra 2.10.0 looks for `wasm/<Contract>.wasm` in the working
  directory and then in each directory above it, so one directory at the root serves every member;
  Odra 2.9 and older look in the working directory only, so a workspace project on those versions
  needs cargo-odra 0.1.x. Single-crate projects are unaffected on either version. `cargo odra build` deletes the copies an
  older cargo-odra left in the members, and so does `cargo odra clean`. wasm-opt runs once per
  contract instead of once per copy.
- `cargo odra build` now generates schema files before building wasm files.
  Pass `--skip-schema` to build wasm files only. `cargo odra test` does not generate schemas.

### Fixed
- `cargo odra new` run below an existing Cargo workspace no longer adds the new project to that
  workspace. cargo-generate 0.24 (pulled in by the dependency upgrade) joins a generated project
  to the nearest enclosing workspace by default: it appended the project to the parent's
  `members`, rewrote the parent `Cargo.toml` (reformatting it, dropping comments and, in Odra's
  repository, the whole `exclude` list), and made Cargo build the project into the parent's
  `target`, so the wasm copy failed with `Couldn't copy .../target/wasm32-unknown-unknown/...`.
  cargo-odra now always passes `no_workspace`, as 0.1.x effectively did.
- Generated crates in a workspace whose directory name is not a valid package name (a clone into
  `casper-delta.kubaplas.pl`, say) no longer produce a `Cargo.toml` Cargo rejects (#99). The name
  is sanitised the way Cargo requires: characters outside alphanumerics, `-` and `_` become `-`,
  and a leading digit gets a `_` prefix.
- The latest Odra release is now resolved from the `releases/latest` redirect on github.com
  instead of the REST API. Unauthenticated API calls share 60 requests per hour per IP, which
  shared CI runners exhaust routinely, and every `cargo odra new` without `--source` used to
  die with `Failed to fetch template` when that happened. The API remains a fallback and uses
  `GITHUB_TOKEN` or `GH_TOKEN` when set; the error now says which lookups failed and why.
- Contract crates that inherit fields from a workspace (`license = { workspace = true }` and the
  like) no longer fail with `not all fields of ... have been present in workspace.package`.
  The workspace root is now located the way Cargo does it: `package.workspace` first, otherwise
  the nearest ancestor `Cargo.toml` with a `[workspace]` section, skipping plain package
  manifests in between.

### Added
- Contracts can be built from crates the project depends on (odra#617). The first segment of an
  `fqn` in `Odra.toml` may now be the name of a dependency (`fqn = "odra_modules::erc20::Erc20"`);
  the contract is built by the crate that depends on it — the project crate, or the first
  workspace member listing the dependency — and the wasm and schema files are named after the
  struct, as for a local contract. The crate that builds such a contract has to reference the
  dependency in its code (`use odra_modules;` in its `bin/build_contract.rs` is enough), as rust
  links a dependency only where it is used; the build stops with an explanation instead of
  producing a wasm without entry points when it does not.
- `ODRA_MODULE` is now passed crate-qualified (`odra_modules::Erc20`), so two crates defining a
  module of the same name do not both compile their entry points into one wasm (odra#321). The
  qualified value is only used when the project's Odra is 2.10.0 or newer, or comes from a git
  repository or a local path; for older releases from crates.io the bare struct name is passed,
  as before.
- `deny.toml`, `just check-deny` and a CI job auditing dependencies for security advisories,
  licenses, banned crates and unexpected sources.
- `just ci` runs the whole CI pipeline locally, in the same order, so a branch can be checked
  without waiting on GitHub. `just ci-act` runs the workflow itself in the GitHub runner image
  via [act](https://nektosact.com).

### Changed
- All dependencies upgraded. Seven RUSTSEC advisories came from `cargo-generate` 0.21 and
  `ureq` 2; both are on current majors and `rustls` is pinned to the patched 0.23.45. The one
  remaining advisory, unmaintained `smartstring` reached through `rhai` <- `cargo-generate`, has
  no published upgrade and is ignored in `deny.toml` with the reason recorded. So is unmaintained
  `anymap2`, reached through `liquid-core` <- `cargo-generate`, whose latest release still uses it.
- `serde_json` is a direct dependency; `ureq` 3 no longer re-exports it. `colored` was dropped,
  nothing used it.
- Project generation is tested for every template that differs in structure (`full`, `blank`,
  `workspace`, `cep18`, `cep95`), each against both the Odra branch under development and the
  latest release, as a CI matrix. Before, only `full` and `workspace` were covered, and the runs
  against the latest release had been commented out since 1.4.0 in 2024. Each run now also
  exercises `cargo odra schema`. The `workspace` template is not run against the latest release,
  which is still Odra 2.9: see the wasm entry under Changed.
- `just test-template <template> [stable|future]` and `just test-all-templates [source]` replace
  the four hand-written generation recipes.
- `DEVELOPMENT_ODRA_BRANCH` in the justfile moved from `release/2.5.1` to `release/2.10.0`, so CI
  generates test projects against the Odra branch actually being developed.
- The justfile installs binaryen 125 instead of 116. Contracts are optimised with
  `--llvm-memory-copy-fill-lowering`, which binaryen below 121 rejects, so `just prepare` used to
  set up an environment in which no contract could be built.
- CI runs on `ubuntu-latest` instead of a BuildJet runner, with up-to-date actions
  (`actions/checkout@v4`, `dtolnay/rust-toolchain`, `extractions/setup-just@v2`) in place of
  `actions/checkout@v2` and the archived `actions-rs/toolchain`. Cargo's registry and git
  checkouts are cached, and a new run on the same branch cancels the previous one.
- CI now runs the unit tests (`just test`), which nothing executed before.
- `just prepare` no longer hardcodes the `x86_64-unknown-linux-gnu` host triple when adding
  nightly components, and installs `wabt` with `apt-get update` first and a non-interactive
  `-y`, so it works on a machine whose package lists are cold rather than only on a warm
  GitHub runner.

## [0.1.8] - 2026-08-04

### Fixed
- `wasm-opt` failures now say what is actually wrong. A missing `wasm-opt` and one too old for the
  `--llvm-memory-copy-fill-lowering` flag (binaryen < 121, which is what most Linux distributions
  package) both used to report `There was an error while running wasm-opt - is it installed?`.
  The version is now checked up front and reported, with a link to the binaryen releases.
- A missing `wasm-strip` is reported as missing rather than as a failed run.

## [0.1.7] - 2026-04-03

### Added
- Added `wasm-opt` flags.

### Fixed
- `-c` flag to accept contract names in any case format.


## [0.1.6] - 2025-06-09

### Added
- Support for `odra-cli`.

## [0.1.5] - 2025-06-06

### Added

- Support for `odra-cli` placeholder in `Odra.toml` to specify the CLI version
  used for the project.

## [0.1.4] - 2024-07-30

### Added

- Tests filter with `--test` flag.

## [0.1.3] - 2024-06-17

### Fixed

- Handle empty `Odra.toml`.

## [0.1.2] - 2024-05-23

### Added

- Support for defining template of a contract to grab when using `generate` command.
- Ability to list all available templates using `list-templates` command.

### Fixed

- Fixed error that caused contracts to fail to be built when coming from crates with
  hyphens in their name.

## [0.1.1] - 2024-02-28

### Added

- Support for defining `odra-build` dependency in `Cargo.toml` file of
  generated Odra projects.

## [0.1.0] - 2024-02-06

### Added

- `wasm-opt` to the build process. It is used to optimize the wasm file.
- Support for `.cargo/config.toml` target directory override.

### Fixed

- Inconsistent casing for `-c` argument
- Invalid fqn generation in some cases
- Schema generation for contracts

### Removed

- `cargo odra update` command. It is no longer needed, as it was the same
  as `cargo update`.

## [0.0.10] - 2023-12-13

### Fixed

- Fixed error that caused the template for odra 0.8.0 being downloaded for earlier
  versions of odra.

## [0.0.9] - 2023-07-19

### Added

- `generate` command validates if the module is already added to `lib.rs`.

## [0.0.8] - 2023-06-26

### Added

- Autocompletion.

### Changed

- Simplified wasm build process.
- Better dependencies management for the `builder`.

## [0.0.7] - 2023-05-22

### Added

- Support for Odra from crates.io.

## [0.0.6] - 2023-05-22

### Added

- `--contract-name` filter for `build` command.
- `--source` for `new` and `init` commands replacing `--branch`
- Support for workspaces.

## [0.0.5] - 2022-12-14

### Added

- `test` command can skip build using `--skip-build` flag.

## [0.0.4] - 2022-11-10

### Removed

- `backend` command is no logner needed.
- `gherkin` tests.

### Changed

- `generate` command doesn't override files anymore. It fails instead.
- `generate` uses hardcoded code instead of `flipper.rs` from Github.
- `Odra.toml` is now simpler. It doesn't have `name` anymore. `name` from
  `Cargo.toml` is used. A contract definition no longer needs `path` field.
  List of contract is no longer.
- Codebase is now lib based. It has `lib.rs` and the main bin is in `bin/cargo_odra.rs`.
- Error to use `thiserror`.
- Most of the file system functions is now in `commands.rs`.
- `just` replaced `make`.

### Added

- `paths.rs` for all paths releated operations.
- `template.rs` for code generation releated operations.
- `cli.rs` for `clap` code.
- `rustfmt.toml` with formatting rules.
- `init` and `new` can specify `git-branch` parameter.

## [0.0.3] - 2022-09-04

### Added

- new options - `--verbose` and `--quiet`, which will be passed to cargo commands.

### Changed

- Error handling, now each error has its own exit code.

## [0.0.2] - 2022-08-12

### Added

- `update` command.
- `backend list` command.
- Building a backend will now check if wasm target is installed.

### Changed

- `backend add` command now does not require `name` parameter - `package`
  will be used as name by default.
- `test` command now passes arguments supplied after `--` to cargo test
  without the need to type `-a`.

### Fixed

- `Unsupported dependency for backend` message that showed up on some
  configurations - thanks to **jrojek** from Odra.dev Discord for pointing
  this out.

## [0.0.1] - 2022-08-09

### Added

- `init` and `new` commands.
- `backend` command to manage backends with subcommands `add` and `remove`.
- `test` command with possibility to run tests against OdraVM and dedicated backend VM.
- `clean` command which removes temporary files generated by cargo-odra.
- `generate` command which can generate a new sample contract, ready to run and test.
- `CHANGELOG.md` and `README.md` files.
