//! Module containing code that runs external commands.

use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

use clap::Parser;
use Error::InvalidInternalCommand;

use crate::{
    actions::test::TestFilters,
    cli::Cargo,
    consts::{
        ODRA_BACKEND_ENV_KEY,
        ODRA_BUILD_PROTOCOL,
        ODRA_BUILD_PROTOCOL_ENV_KEY,
        ODRA_CRATE_MODULE_ENV_PREFIX,
        ODRA_MODULE_ENV_KEY,
        ODRA_SPLIT_BUILD_PROTOCOL,
    },
    errors::Error,
    log,
    odra_toml::HostCrate,
    paths,
};

/// Returns output of a command as a String.
pub fn command_output(command: &str) -> String {
    let mut split_command: Vec<&str> = command.split(' ').collect();
    let program = *split_command
        .first()
        .unwrap_or_else(|| InvalidInternalCommand(command.to_string()).print_and_die());
    let args: Vec<&str> = split_command.drain(1..).collect();
    let output = Command::new(program).args(args).output().unwrap();
    std::str::from_utf8(output.stdout.as_slice())
        .unwrap()
        .to_string()
}

/// Copies a file.
pub fn copy_file(source: &Path, target: &Path) -> Result<(), Error> {
    fs::copy(source, target).map(|_| ()).map_err(|error| {
        Error::CommandFailed(format!(
            "Couldn't copy {} to {}: {error}",
            source.display(),
            target.display()
        ))
    })
}

/// Remove a directory.
/// Removes a file, if it is there.
pub fn rm_file(path: PathBuf) {
    if rm_rf::ensure_removed(path.clone()).is_err() {
        Error::RemoveDirNotPossible(path).print_and_die();
    }
}

pub fn rm_dir(path: PathBuf) {
    log::info(format!("Removing {}...", path.display()));
    let result = rm_rf::ensure_removed(path.clone());
    if result.is_err() {
        Error::RemoveDirNotPossible(path).print_and_die();
    };
}

/// Creates a directory.
pub fn mkdir(path: PathBuf) -> Result<(), Error> {
    fs::create_dir_all(path).map_err(Error::IO)?;
    Ok(())
}

/// Returns true if the active Rust toolchain was built on or after 2025-02-17,
/// which corresponds to nightly-2025-02-18 — the first nightly that includes the
/// LLVM 20 upgrade (rust-lang/rust#135763). LLVM 20 enables `bulk-memory` by default
/// for wasm32 targets, causing the compiler to emit `memory.copy` / `memory.fill`
/// instructions. Older LLVM versions emitted inline loops or libc-style calls instead.
///
/// The first stable release with this change is Rust 1.87.0 (2025-05-15).
///
/// Sources:
/// - https://github.com/rust-lang/rust/issues/137315 (bisected to nightly-2025-02-18)
/// - https://github.com/rust-lang/rust/pull/135763 (LLVM 20 upgrade, merged 2025-02-17)
fn needs_bulk_memory_flags() -> bool {
    let version = command_output("rustc --version");
    // Format: "rustc X.Y.Z(-nightly)? (hash YYYY-MM-DD)"
    version
        .rsplit_once(' ')
        .and_then(|(_, date)| date.trim().trim_end_matches(')').parse::<String>().ok())
        .is_some_and(|date| date.as_str() >= "2025-02-17")
}

/// Oldest binaryen release that understands `--llvm-memory-copy-fill-lowering`.
/// Older releases reject the flag outright, which makes the build fail for a reason
/// that has nothing to do with the contract being built.
pub(crate) const MIN_BINARYEN_VERSION: u32 = 121;

/// What a local `wasm-opt --version` tells us.
enum WasmOpt {
    /// `wasm-opt` could not be executed - not installed, or not in PATH.
    Missing,
    /// `wasm-opt` ran; holds the binaryen version if it could be read from the output.
    Found(Option<u32>),
}

/// Runs `wasm-opt --version` and reads the binaryen version out of it.
fn probe_wasm_opt() -> WasmOpt {
    match Command::new("wasm-opt").arg("--version").output() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => WasmOpt::Missing,
        // Anything else - a permission problem, say - is not ours to diagnose.
        Err(_) => WasmOpt::Found(None),
        Ok(output) => {
            // Output looks like: "wasm-opt version 121 (version_121)"
            let version = std::str::from_utf8(&output.stdout)
                .ok()
                .and_then(|text| text.split_whitespace().nth(2)?.parse().ok());
            WasmOpt::Found(version)
        }
    }
}

/// Quits with an actionable message if `wasm-opt` is missing, or too old for the
/// flags we are about to pass it. Returns the binaryen version when it could be read.
fn check_wasm_opt(needs_bulk_memory: bool) -> Option<u32> {
    match probe_wasm_opt() {
        WasmOpt::Missing => Error::WasmoptNotInstalled.print_and_die(),
        WasmOpt::Found(Some(version)) if needs_bulk_memory && version < MIN_BINARYEN_VERSION => {
            Error::WasmoptTooOld(version, MIN_BINARYEN_VERSION).print_and_die()
        }
        // An unreadable version is not worth failing over - let the build speak for itself.
        WasmOpt::Found(version) => version,
    }
}

/// The flags `process_wasm` passes to wasm-opt, which depend on the toolchain.
///
/// Detected once, up front: a missing or too old wasm-opt is then reported before the first
/// contract is compiled rather than after the last, and the probes do not run once per contract.
pub struct WasmOptFlags {
    needs_bulk_memory: bool,
    version: Option<u32>,
}

impl WasmOptFlags {
    /// Probes the toolchain and wasm-opt; quits if wasm-opt is missing or too old.
    pub fn detect() -> Self {
        let needs_bulk_memory = needs_bulk_memory_flags();
        let version = check_wasm_opt(needs_bulk_memory);
        WasmOptFlags {
            needs_bulk_memory,
            version,
        }
    }

    /// What tells one wasm-opt setup from another, for the fingerprint of the wasm files: the
    /// binaryen version and the passes, so a wasm built with other passes is built again.
    pub fn description(&self) -> String {
        format!(
            "binaryen {}, passes {}",
            self.version
                .map_or("unknown".to_string(), |version| version.to_string()),
            self.args().join(" ")
        )
    }

    /// The wasm-opt arguments before the file names, in the order the passes run.
    ///
    /// First the lowering of what the Casper VM does not accept: sign-extension operators and,
    /// with a toolchain that emits them, `memory.copy` / `memory.fill`. The bulk memory lowering
    /// must not be left out once `--enable-bulk-memory` is given: wasm-opt then writes a
    /// DataCount section, which the Casper VM rejects ("Sections out of order").
    ///
    /// Then `--remove-unused-module-elements` drops the functions, globals and segments nothing
    /// reaches from the exports (odradev/cargo-odra#139). It does not optimize the code that is
    /// left, so the gas of calls stays as it was; the wasm gets smaller, and with it the cost of
    /// the deploy (`Erc20` of odra-modules: 277 KB to 215 KB, 267.5 to 178 CSPR).
    /// Fails unless wasm-opt is known to be recent enough for a split build: there every wasm
    /// starts as the whole crate, and wasm-opt is what removes the other contracts' code, so a
    /// wasm-opt that cannot run the passes is not left to fail or to do half the job.
    pub fn check_split_support(&self) -> Result<(), Error> {
        match self.version {
            None => Err(Error::WasmoptVersionUnknown(MIN_BINARYEN_VERSION)),
            Some(version) if version < MIN_BINARYEN_VERSION => {
                Err(Error::WasmoptTooOld(version, MIN_BINARYEN_VERSION))
            }
            Some(_) => Ok(()),
        }
    }

    fn args(&self) -> Vec<&'static str> {
        let mut args = vec!["--signext-lowering"];
        if self.needs_bulk_memory {
            args.extend(["--enable-bulk-memory", "--llvm-memory-copy-fill-lowering"]);
        }
        args.push("--remove-unused-module-elements");
        args
    }
}

/// Runs wasm-opt and wasm-strip on a given contract's wasm file.
pub fn process_wasm(
    contract_name: &str,
    project_root: &Path,
    flags: &WasmOptFlags,
) -> Result<(), Error> {
    let wasm = paths::wasm_path_in_wasm_dir(contract_name, project_root);
    wasm_opt(&wasm, project_root, flags)?;
    wasm_strip(&wasm, project_root)
}

/// Runs wasm-opt with `flags` on the wasm file at `wasm`, in place.
pub fn wasm_opt(wasm: &Path, project_root: &Path, flags: &WasmOptFlags) -> Result<(), Error> {
    let status = Command::new("wasm-opt")
        .current_dir(project_root)
        .args(flags.args())
        .arg(wasm)
        .arg("-o")
        .arg(wasm)
        .status();
    match status {
        Ok(status) if status.success() => Ok(()),
        _ => Err(Error::WasmoptDidNotFinish),
    }
}

/// Runs wasm-strip on the wasm file at `wasm`, in place.
pub fn wasm_strip(wasm: &Path, project_root: &Path) -> Result<(), Error> {
    let command = Command::new("wasm-strip")
        .current_dir(project_root)
        .arg(wasm)
        .status();
    match command {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(Error::WasmstripNotInstalled)
        }
        Err(_) => Err(Error::WasmstripDidNotFinish),
        Ok(status) if !status.success() => Err(Error::WasmstripDidNotFinish),
        Ok(_) => Ok(()),
    }
}

/// Runs cargo with given args.
fn cargo(current_dir: PathBuf, command: &str, tail_args: Vec<&str>) {
    cargo_checked(&current_dir, command, tail_args, &[], false)
        .unwrap_or_else(|error| error.print_and_die());
}

/// Runs cargo with the given args and extra environment, and reports a failure instead of
/// quitting, so a build running on a worker thread can hand it back.
///
/// With `capture_output`, what cargo prints is held back and written out in one piece once it
/// has finished, so the output of builds running side by side does not interleave. Cargo is
/// quietened then, unless a verbosity was asked for: its progress lines are meant for a
/// terminal it has to itself, and the warnings and errors still come through.
fn cargo_checked(
    current_dir: &Path,
    command: &str,
    tail_args: Vec<&str>,
    env: &[(String, String)],
    capture_output: bool,
) -> Result<(), Error> {
    let mut args = vec![command];
    match verbosity_arg() {
        Some(verbosity) => args.push(verbosity),
        None if capture_output => args.push("--quiet"),
        None => {}
    }
    args.extend(tail_args);

    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(current_dir)
        .args(args.as_slice())
        .envs(env.iter().map(|(name, value)| (name, value)));
    let status = if capture_output {
        let output = cargo.output()?;
        let mut stderr = std::io::stderr().lock();
        stderr.write_all(&output.stdout)?;
        stderr.write_all(&output.stderr)?;
        output.status
    } else {
        cargo.status()?
    };

    if status.success() {
        Ok(())
    } else {
        Err(Error::CommandFailed(format!(
            "Couldn't run cargo with args {args:?}"
        )))
    }
}

/// The environment that tells `odra-build` which module a crate is built for.
///
/// `ODRA_MODULE` is what every Odra release reads. Every crate with the `odra-build` build script
/// watches it, and Cargo rebuilds a crate when a variable it watches changes, so with it alone a
/// crate like `odra-modules` is rebuilt for every contract of the project. For a crate-qualified
/// value (`my_token::Token`) the module is therefore also named in a variable of the crate that
/// defines it (`ODRA_MODULE__my_token=Token`), and `ODRA_BUILD_PROTOCOL=2` tells an `odra-build`
/// that knows about it (Odra 2.11.0) to watch that variable instead: the other crates stay built.
/// An older `odra-build` ignores both.
fn module_env(odra_module: &str) -> Vec<(String, String)> {
    let mut env = vec![(ODRA_MODULE_ENV_KEY.to_string(), odra_module.to_string())];
    if let Some((defining_crate, struct_name)) = odra_module.rsplit_once("::") {
        env.push((
            ODRA_BUILD_PROTOCOL_ENV_KEY.to_string(),
            ODRA_BUILD_PROTOCOL.to_string(),
        ));
        env.push((
            format!("{ODRA_CRATE_MODULE_ENV_PREFIX}{defining_crate}"),
            struct_name.to_string(),
        ));
    }
    env
}

/// Builds the wasm file of one contract.
///
/// `odra_module` is the value of the `ODRA_MODULE` environment variable the contract is gated
/// on, `host_crate` the crate whose binaries build it: its `name` names the binary and its
/// `package` is what Cargo is asked for with `--package`. The build happens in `target_dir`
/// when given, in the project's target directory otherwise; see `cargo_checked` for
/// `capture_output`.
pub fn cargo_build_wasm_files(
    current_dir: &Path,
    odra_module: &str,
    host_crate: &HostCrate,
    is_workspace: bool,
    target_dir: Option<&Path>,
    capture_output: bool,
) -> Result<(), Error> {
    let build_contract = format!("{}_build_contract", host_crate.name);
    let mut params = vec![
        "--target",
        "wasm32-unknown-unknown",
        "--bin",
        &build_contract,
        "--release",
    ];
    if is_workspace {
        params.push("--package");
        params.push(&host_crate.package);
    }
    let target_dir = target_dir.map(|dir| dir.to_string_lossy().into_owned());
    if let Some(target_dir) = &target_dir {
        params.push("--target-dir");
        params.push(target_dir);
    }
    cargo_checked(
        current_dir,
        "build",
        params,
        &module_env(odra_module),
        capture_output,
    )
}

/// Build schema files.
///
/// The schema binary is built with the dev profile: its output does not depend on optimization,
/// and the host crate is rebuilt once per contract, so a release build (with LTO in a typical
/// contract project) would multiply that cost by the number of contracts.
///
/// Schemas are generated one at a time, unlike wasm files: a run costs about a second once the
/// crate is compiled, while a worker's target directory would hold a copy of the host
/// dependencies, close to 1 GB for a typical project.
///
/// In a workspace the binary is asked for with `--package`, like the wasm build: without it Cargo
/// looks the name up in every member, and fails when two of them have a binary of that name.
pub fn cargo_generate_schema_files(
    current_dir: PathBuf,
    odra_module: &str,
    host_crate: &HostCrate,
    is_workspace: bool,
) {
    let gen_schema = format!("{}_build_schema", host_crate.name.replace('-', "_"));
    let mut params = vec!["--bin", &gen_schema];
    if is_workspace {
        params.push("--package");
        params.push(&host_crate.package);
    }
    cargo_checked(&current_dir, "run", params, &module_env(odra_module), false)
        .unwrap_or_else(|error| error.print_and_die());
}

/// The environment of a split build (`ODRA_BUILD_PROTOCOL=3`): for every crate that defines
/// contracts, `ODRA_MODULE__<crate>` lists them, `Erc20,Cep18`. `modules` maps a crate name to
/// its contracts' struct names.
pub fn split_env(
    modules: &std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
) -> Vec<(String, String)> {
    let mut env = vec![(
        ODRA_BUILD_PROTOCOL_ENV_KEY.to_string(),
        ODRA_SPLIT_BUILD_PROTOCOL.to_string(),
    )];
    for (crate_name, structs) in modules {
        env.push((
            format!(
                "{ODRA_CRATE_MODULE_ENV_PREFIX}{}",
                crate_name.replace('-', "_")
            ),
            structs.iter().cloned().collect::<Vec<_>>().join(","),
        ));
    }
    env
}

/// Builds the wasm of every contract of `host_crate` at once (a split build), with the
/// environment `env` from [split_env] plus the schema capacity.
pub fn cargo_build_split_wasm(
    current_dir: &Path,
    host_crate: &HostCrate,
    is_workspace: bool,
    env: &[(String, String)],
) -> Result<(), Error> {
    let build_contract = format!("{}_build_contract", host_crate.name);
    let mut params = vec![
        "--target",
        "wasm32-unknown-unknown",
        "--bin",
        &build_contract,
        "--release",
    ];
    if is_workspace {
        params.push("--package");
        params.push(&host_crate.package);
    }
    cargo_checked(current_dir, "build", params, env, false)
}

/// Runs the schema binary of `host_crate` once for all its contracts (a split build), with the
/// environment `env` from [split_env]; `odra::write_contract_schemas!()` writes every schema.
pub fn cargo_generate_split_schema_files(
    current_dir: &Path,
    host_crate: &HostCrate,
    is_workspace: bool,
    env: &[(String, String)],
) -> Result<(), Error> {
    let gen_schema = format!("{}_build_schema", host_crate.name.replace('-', "_"));
    let mut params = vec!["--bin", &gen_schema];
    if is_workspace {
        params.push("--package");
        params.push(&host_crate.package);
    }
    cargo_checked(current_dir, "run", params, env, false)
}

/// Runs cargo test.
pub fn cargo_test_odra_vm<'a>(
    current_dir: PathBuf,
    filters: &'a TestFilters,
    mut args: Vec<&'a str>,
) {
    log::info("Running cargo test...");
    let mut tail_args = filters.as_args();
    tail_args.append(&mut args);
    cargo(current_dir, "test", tail_args);
}

/// Runs cargo test with backend features.
pub fn cargo_test_backend<'a>(
    project_root: PathBuf,
    backend_name: &str,
    filters: &'a TestFilters,
    mut args: Vec<&'a str>,
) {
    env::set_var(ODRA_BACKEND_ENV_KEY, backend_name);
    log::info("Running cargo test...");
    let mut tail_args = filters.as_args();
    tail_args.append(&mut args);
    cargo(project_root, "test", tail_args)
}

/// Runs cargo clean.
pub fn cargo_clean(current_dir: PathBuf) {
    log::info("Running cargo clean...");
    cargo(current_dir, "clean", vec![]);
}

/// Build wasm client.
pub fn cargo_build_wasm_client(current_dir: PathBuf, project_root: PathBuf) {
    log::info("Building WASM client...");
    let casper_contract_schemas_path = project_root
        .join("resources")
        .join("casper_contract_schemas");
    cargo(
        current_dir,
        "run",
        vec![
            "--bin",
            "codegen",
            "--features",
            "codegen",
            casper_contract_schemas_path.to_str().unwrap_or_default(),
            ".",
        ],
    );
}

/// Writes a content to a file at the given path.
pub fn write_to_file(path: PathBuf, content: &str) -> Result<(), Error> {
    let mut file = File::create(path)?;
    file.write_all(content.as_bytes())?;
    Ok(())
}

/// Appends a content to a file at the given path.
pub fn append_file(path: PathBuf, content: &str) -> Result<(), Error> {
    let mut file = OpenOptions::new().append(true).open(path)?;
    file.write_all(content.as_bytes())?;
    Ok(())
}

/// Replaces strings in a file.
pub fn replace_in_file(path: PathBuf, from: &str, to: &str) -> Result<(), Error> {
    let content = read_file_content(path.clone())?;
    let new_content = content.replace(from, to);
    write_to_file(path, new_content.as_str())?;
    Ok(())
}

/// Renames a file.
pub fn rename_file(path: PathBuf, new_name: &str) -> Result<(), Error> {
    let mut new_path = path.clone();
    new_path.pop();
    new_path.push(new_name);
    fs::rename(path, new_path)?;
    Ok(())
}

/// Loads a file to a string.
pub fn read_file_content(path: PathBuf) -> Result<String, Error> {
    fs::read_to_string(path).map_err(Error::IO)
}

// TODO: Is there a better way? A global static to hold that?
/// Extracts verbosity, by parsing bin arguments.
fn verbosity_arg<'a>() -> Option<&'a str> {
    let Cargo::Odra(args) = Cargo::parse();
    if args.verbose {
        Some("--verbose")
    } else if args.quiet {
        Some("--quiet")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{module_env, WasmOptFlags};

    fn wasm_opt(needs_bulk_memory: bool) -> WasmOptFlags {
        WasmOptFlags {
            needs_bulk_memory,
            version: Some(125),
        }
    }

    /// Unused code is removed after the lowering, and the bulk memory lowering comes with
    /// `--enable-bulk-memory` (without it the Casper VM rejects the file).
    #[test]
    fn wasm_opt_lowers_then_removes_unused_code() {
        assert_eq!(
            wasm_opt(true).args(),
            [
                "--signext-lowering",
                "--enable-bulk-memory",
                "--llvm-memory-copy-fill-lowering",
                "--remove-unused-module-elements",
            ]
        );
        assert_eq!(
            wasm_opt(false).args(),
            ["--signext-lowering", "--remove-unused-module-elements"]
        );
    }

    /// The passes are in the fingerprint, so wasm files built with other passes are rebuilt.
    #[test]
    fn wasm_opt_description_names_the_passes() {
        assert_eq!(
            wasm_opt(false).description(),
            "binaryen 125, passes --signext-lowering --remove-unused-module-elements"
        );
        assert_ne!(wasm_opt(true).description(), wasm_opt(false).description());
    }

    fn pairs(env: &[(String, String)]) -> Vec<(&str, &str)> {
        env.iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }

    #[test]
    fn module_env_names_the_module_per_crate() {
        assert_eq!(
            pairs(&module_env("odra_modules::Erc20")),
            [
                ("ODRA_MODULE", "odra_modules::Erc20"),
                ("ODRA_BUILD_PROTOCOL", "2"),
                ("ODRA_MODULE__odra_modules", "Erc20"),
            ]
        );
    }

    /// An Odra older than 2.10 gets the bare struct name and knows no per-crate variable.
    #[test]
    fn module_env_of_a_bare_name_is_odra_module_only() {
        assert_eq!(pairs(&module_env("Erc20")), [("ODRA_MODULE", "Erc20")]);
    }
}
