//! Errors.

use std::{path::PathBuf, process::exit};

use crate::log;

/// Errors enum.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Command {0} failed.")]
    CommandFailed(String),

    #[error("Invalid command {0}.")]
    InvalidInternalCommand(String),

    #[error("Failed to read Cargo.toml: {0}.")]
    FailedToReadCargo(String),

    #[error("wasm32-unknown-unknown target is not present, install it by executing:\nrustup target add wasm32-unknown-unknown")]
    WasmTargetNotInstalled,

    #[error("This command can be executed only in folder with Odra project.")]
    NotAnOdraProject,

    #[error("There was an error while running wasm-strip - is it installed?")]
    WasmstripDidNotFinish,

    #[error("There was an error while running wasm-opt - is it installed?")]
    WasmoptDidNotFinish,

    #[error("wasm-opt was not found. Install binaryen and make sure it is in your PATH:\nhttps://github.com/WebAssembly/binaryen/releases")]
    WasmoptNotInstalled,

    #[error("wasm-opt reports binaryen {0}, but {1} or newer is required.\nBuilding contracts needs --llvm-memory-copy-fill-lowering, which binaryen {0} does not support.\nPackages shipped by Linux distributions are usually too old - install a release from:\nhttps://github.com/WebAssembly/binaryen/releases")]
    WasmoptTooOld(u32, u32),

    #[error("wasm-strip was not found. Install wabt and make sure it is in your PATH:\nhttps://github.com/WebAssembly/wabt")]
    WasmstripNotInstalled,

    #[error("Current directory is not empty: {0}. `cargo odra init` needs a directory with nothing in it but hidden directories such as .git or .claude.")]
    CurrentDirIsNotEmpty(String),

    #[error("File {0} already exists.")]
    FileAlreadyExists(PathBuf),

    #[error("Contract {0} already in Odra.toml")]
    ContractAlreadyInOdraToml(String),

    #[error("Removing {0} directory failed.")]
    RemoveDirNotPossible(PathBuf),

    #[error("Module {0} not found.")]
    ModuleNotFound(String),

    #[error("Odra.toml not found at location {0}")]
    OdraTomlNotFound(PathBuf),

    #[error("Failed to fetch template: {0}")]
    FailedToFetchTemplate(String),

    #[error("Failed to parse template: {0}")]
    FailedToParseTemplate(String),

    #[error("Could not determine the latest Odra release: {0}.\nPass `--source <version>` to skip the lookup.")]
    FailedToFetchLatestVersion(String),

    #[error("Could not determine the current directory, please make sure you have permissions to access it.")]
    CouldNotDetermineCurrentDirectory,

    #[error("Contract {0} not found in Odra.toml")]
    ContractNotFound(String),

    #[error("Contract {0} defined multiple times in Odra.toml, please make sure every contract has a unique name.\nTwo crates defining a module of the same name cannot both be listed - the built wasm file and the schema file are named after the struct.")]
    ContractDuplicate(String),

    #[error("Odra is not a dependency of this project.")]
    OdraNotADependency,

    #[error("Failed to generate project from template: {0}")]
    FailedToGenerateProjectFromTemplate(String),

    #[error("Failed to parse the argument: {0}")]
    FailedToParseArgument(String),

    #[error("Malformed fqn of contract")]
    MalformedFqn,

    #[error("src/lib.rs not found.")]
    LibRsNotFound,

    #[error("Module {0} already in src/lib.rs")]
    ModuleAlreadyInLibRs(String),

    #[error("Project is a workspace, crate name is required")]
    CrateNotProvided,

    #[error("Crate for contract {0} not found.\nThe first segment of the fqn is neither a workspace member nor a crate this project depends on - check Odra.toml and the dependencies in Cargo.toml.")]
    CrateOfContractNotFound(String),

    #[error("Contract {0} is defined in crate {1}, but crate {2} never references {1} in its code.\nThe wasm would be built without entry points: rust links a dependency only where it is used.\nAdd `odra::link_contract_crates!();` (Odra 2.11.0 or newer) or `use {1};` to the `bin/build_contract.rs` and `bin/build_schema.rs` of {2}, or use {1} in its sources.")]
    HostCrateDoesNotUseDependency(String, String, String),

    #[error("The wasm built for contract {0} has no entry points: crate {1}, which defines it, was not linked into {2}.\nRust links a dependency only where it is used. Add `odra::link_contract_crates!();` (Odra 2.11.0 or newer) or `use {1};` to the `bin/build_contract.rs` and `bin/build_schema.rs` of {2}; an optional or target-specific dependency needs the `use`.")]
    DependencyNotLinked(String, String, String),

    #[error("The wasm built for contract {0} has no `call` entry point, so it cannot be installed.\nCheck that the fqn in Odra.toml names a struct with `#[odra::module]`.")]
    WasmWithoutEntryPoints(String),

    #[error("Could not read the wasm built for contract {0}: {1}")]
    UnreadableWasm(String, String),

    #[error("Contract {0} is defined in crate {1}, but no member of this workspace depends on {1}.\nAdd {1} to the dependencies of the member that should build it.")]
    NoCrateDependsOn(String, String),

    #[error("Failed to fetch templates file from {0}")]
    FailedToFetchTemplatesFile(String),

    #[error("Failed to parse templates file from {0}")]
    FailedToParseTemplatesFile(String),

    #[error("Template {0} not found in templates.json")]
    TemplateNotFound(String),

    #[error("Incorrect template type.")]
    IncorrectTemplateType,

    #[error("Client already exists in the project.")]
    ClientAlreadyExists,

    #[error("Couldn't create client.")]
    ClientCreateFailed,

    #[error(
        "wasm-pack is not installed. Please install it from https://github.com/drager/wasm-pack"
    )]
    WasmPackNotInstalled,

    #[error("Toml serialization error: {0}")]
    TomlSerializationFailed(#[from] toml::ser::Error),

    #[error("IO error: {0}")]
    IO(#[from] std::io::Error),

    #[error("Missing configuration: give {0}.")]
    MissingAccountConfig(String),

    #[error("Cannot read the secret key {0}.")]
    AccountSecretKey(String),

    #[error("Node request failed: {0}.")]
    Rpc(String),

    #[error("The change cannot be applied: {0}.")]
    InvalidAccountChange(String),

    #[error("Nothing was sent: {0}.")]
    AccountChangeNotConfirmed(String),

    #[error("{0}")]
    Transaction(String),

    #[error("The transaction failed: {0}.")]
    AccountTransactionFailed(String),

    #[error("No result yet: {0}.")]
    AccountTransactionTimeout(String),

    #[error("{0}")]
    NotAssociatedKey(String),

    #[error("{0}")]
    SignaturesNotEnough(String),

    #[error("CSPR.cloud cannot collect these signatures: {0}.")]
    CsprCloudSendsEarly(String),

    #[error("No binary built from cli.rs in this project (binaries: {0}). A generated project has bin/cli.rs as <project>_cli in Cargo.toml.")]
    CliBinaryNotFound(String),

    #[error("More than one binary is built from a cli.rs: {0}. Run the one you want with cargo run --bin <name> -- <args>.")]
    ManyCliBinaries(String),

    #[error("No resources/<chain>-contracts.toml or resources/contracts.toml in this project. The CLI writes it when it deploys: cargo odra cli deploy.")]
    NoDeployedContracts,

    #[error("Cannot read the deployed contracts in {0}.")]
    InvalidContractsFile(String),
    #[error("NCTL: {0}")]
    Nctl(String),
    #[error("{0} required tool(s) missing or too old, see above.")]
    DoctorFoundProblems(usize),

    #[error("{0} does not write the schemas of a split build (Odra 3).\nOdra 3 builds every contract of a crate at once, and its `bin/build_schema.rs` writes all their schemas in one run. Replace the binary's body with:\n\n    odra::link_contract_crates!();\n\n    #[cfg(not(target_arch = \"wasm32\"))]\n    fn main() {{\n        odra::write_contract_schemas!();\n    }}\n\n    #[cfg(target_arch = \"wasm32\")]\n    fn main() {{}}\n\nkeeping its `use <your crate>;`. To build per contract instead, set ODRA_BUILD_PROTOCOL=2.")]
    SchemaBinaryNotSplit(String),

    #[error("The wasm of crate {0} exports no contract under a `__odra__` name, so it cannot be split: the Odra it is built with does not know ODRA_BUILD_PROTOCOL=3.\nSplit builds need Odra 3. Unset ODRA_BUILD_PROTOCOL (cargo odra then picks the protocol from the Odra version in Cargo.lock), or set it to 2.")]
    NotASplitBuild(String),

    #[error("The child {1} of factory {0} exports `{2}` too, which the factory already exports; rename one of them.")]
    ChildExportClash(String, String, String),

    #[error("Could not write the schema of {0} into its wasm: {1}")]
    SchemaInjectionFailed(String, String),

    #[error("wasm-opt reports no version; a split build (Odra 3) needs binaryen {0} or newer, as it relies on wasm-opt to remove the other contracts' code from every wasm. Check `wasm-opt --version`.")]
    WasmoptVersionUnknown(u32),
}

impl Error {
    /// Returns error code.
    pub fn code(&self) -> i32 {
        match self {
            Error::CommandFailed(_) => 1,
            Error::InvalidInternalCommand(_) => 2,
            Error::FailedToReadCargo(_) => 3,
            Error::WasmTargetNotInstalled => 4,
            Error::NotAnOdraProject => 5,
            Error::WasmstripDidNotFinish => 6,
            Error::CurrentDirIsNotEmpty(_) => 7,
            Error::FileAlreadyExists(_) => 8,
            Error::ContractAlreadyInOdraToml(_) => 9,
            Error::RemoveDirNotPossible(_) => 10,
            Error::ModuleNotFound(_) => 11,
            Error::OdraTomlNotFound(_) => 12,
            Error::FailedToFetchTemplate(_) => 14,
            Error::FailedToParseTemplate(_) => 15,
            Error::CouldNotDetermineCurrentDirectory => 16,
            Error::ContractNotFound(_) => 17,
            Error::OdraNotADependency => 18,
            Error::FailedToGenerateProjectFromTemplate(_) => 19,
            Error::FailedToParseArgument(_) => 20,
            Error::MalformedFqn => 21,
            Error::LibRsNotFound => 22,
            Error::ModuleAlreadyInLibRs(_) => 23,
            Error::WasmoptDidNotFinish => 24,
            Error::CrateNotProvided => 25,
            Error::CrateOfContractNotFound(_) => 26,
            Error::FailedToFetchTemplatesFile(_) => 27,
            Error::FailedToParseTemplatesFile(_) => 28,
            Error::TemplateNotFound(_) => 29,
            Error::IncorrectTemplateType => 30,
            Error::ContractDuplicate(_) => 31,
            Error::ClientAlreadyExists => 32,
            Error::ClientCreateFailed => 33,
            Error::WasmPackNotInstalled => 35,
            Error::TomlSerializationFailed(_) => 36,
            Error::IO(_) => 37,
            Error::WasmoptNotInstalled => 38,
            Error::WasmoptTooOld(_, _) => 39,
            Error::WasmstripNotInstalled => 40,
            Error::FailedToFetchLatestVersion(_) => 41,
            Error::NoCrateDependsOn(_, _) => 42,
            Error::HostCrateDoesNotUseDependency(_, _, _) => 43,
            Error::DependencyNotLinked(_, _, _) => 44,
            Error::WasmWithoutEntryPoints(_) => 45,
            Error::UnreadableWasm(_, _) => 46,
            Error::MissingAccountConfig(_) => 48,
            Error::AccountSecretKey(_) => 49,
            Error::Rpc(_) => 50,
            Error::InvalidAccountChange(_) => 51,
            Error::AccountChangeNotConfirmed(_) => 52,
            Error::Transaction(_) => 53,
            Error::AccountTransactionFailed(_) => 54,
            Error::AccountTransactionTimeout(_) => 55,
            Error::NotAssociatedKey(_) => 56,
            Error::SignaturesNotEnough(_) => 57,
            Error::CsprCloudSendsEarly(_) => 58,
            Error::CliBinaryNotFound(_) => 59,
            Error::ManyCliBinaries(_) => 60,
            Error::NoDeployedContracts => 61,
            Error::InvalidContractsFile(_) => 62,
            Error::Nctl(_) => 63,
            Error::DoctorFoundProblems(_) => 64,
            Error::SchemaBinaryNotSplit(_) => 65,
            Error::NotASplitBuild(_) => 66,
            Error::ChildExportClash(_, _, _) => 67,
            Error::SchemaInjectionFailed(_, _) => 68,
            Error::WasmoptVersionUnknown(_) => 69,
        }
    }

    /// Logs error message and exits with the given error code.
    pub fn print_and_die(&self) -> ! {
        log::error(self.to_string());
        exit(self.code());
    }
}
