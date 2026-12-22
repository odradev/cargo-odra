//! Module for managing and building wasm files.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::{
    actions::schema::{find_contract_schema, SchemaAction},
    command::{self, WasmOptFlags},
    consts::ODRA_SCHEMA_CAPACITY_ENV_KEY,
    errors::Error,
    fingerprint,
    log,
    odra_toml::{Contract, ContractSource},
    paths,
    project::Project,
    protocol::{BuildProtocol, SplitGroup},
    split::{self, InjectError, SplitError},
    utils,
    wasm,
    workers::{Worker, Workers},
};

/// BuildAction configuration.
pub struct BuildAction<'a> {
    contracts_names: Option<String>,
    skip_schema: bool,
    jobs: Option<usize>,
    project: &'a Project,
}

/// BuildAction implementation.
impl<'a> BuildAction<'a> {
    /// Crate a new BuildAction for a given backend.
    ///
    /// `jobs` is how many contracts are built at the same time; see [`Workers::new`].
    pub fn new(
        project: &'a Project,
        contracts_names: Option<String>,
        skip_schema: bool,
        jobs: Option<usize>,
    ) -> Self {
        BuildAction {
            contracts_names,
            skip_schema,
            jobs,
            project,
        }
    }
}

impl BuildAction<'_> {
    /// Main function that runs the whole workflow for a backend.
    pub fn build(&self) {
        utils::check_target_requirements();
        utils::validate_contract_name_argument(self.project, self.contracts_names());
        utils::validate_contract_names(self.project);
        if !self.skip_schema {
            SchemaAction::new(self.project, self.contracts_names.clone()).build();
        }
        match BuildProtocol::detect(self.project) {
            BuildProtocol::PerContract => self.build_wasm_files(),
            BuildProtocol::Split => self.build_split_wasm_files(),
        }
    }

    /// Builds the wasm files of a split build (Odra 3, odradev/odra#953): per host crate, one
    /// `cargo build` of all its contracts, then for every selected contract whose wasm is not up
    /// to date its wasm cut out of the result ([split::split]), wasm-opt (which removes the other
    /// contracts' code), its schema written in ([split::inject_schema]) and wasm-strip.
    fn build_split_wasm_files(&self) {
        log::info("Generating wasm files (one build per crate)...");
        let project_root = self.project.project_root();
        command::mkdir(paths::wasm_dir(&project_root)).unwrap_or_else(|err| err.print_and_die());
        let selected =
            utils::contracts(self.project, self.contracts_names()).unwrap_or_else(|_| {
                Error::FailedToParseArgument("contracts_names".to_string()).print_and_die()
            });
        utils::validate_external_contracts(self.project, &selected);
        if self.jobs.is_some_and(|jobs| jobs > 1) {
            log::info("--jobs has no effect on a split build: each crate is built once.");
        }

        let wasm_opt = WasmOptFlags::detect();
        wasm_opt
            .check_split_support()
            .unwrap_or_else(|error| error.print_and_die());
        let environment = fingerprint::Environment::detect();
        let target_dir = paths::build_target_dir(&project_root);
        for group in SplitGroup::of(self.project) {
            let asked: Vec<&Contract> = selected
                .iter()
                .filter(|contract| group.builds(contract))
                .collect();
            if asked.is_empty() {
                continue;
            }
            self.build_split_group(&group, &asked, &wasm_opt, &environment, &target_dir)
                .unwrap_or_else(|error| error.print_and_die());
        }
    }

    fn build_split_group(
        &self,
        group: &SplitGroup,
        asked: &[&Contract],
        wasm_opt: &WasmOptFlags,
        environment: &fingerprint::Environment,
        target_dir: &Path,
    ) -> Result<(), Error> {
        let project_root = self.project.project_root();
        // The schemas are written into the wasm, so the buffer is sized to the largest of the
        // group's schemas (generated before the build), rounded up to 4 KiB.
        let schemas: BTreeMap<String, Vec<u8>> = group
            .contracts
            .iter()
            .filter_map(|contract| {
                let path = find_contract_schema(&project_root, &contract.struct_name())?;
                let json = std::fs::read_to_string(path).ok()?;
                Some((contract.fqn.clone(), split::minify_json(&json).into_bytes()))
            })
            .collect();
        let capacity = split::schema_capacity(schemas.values().map(Vec::len).max().unwrap_or(0));
        // The schema file is named in the inputs as well as hashed with the files: a schema that
        // appears after the wasm was built has to be written into it.
        let inputs = |contract: &Contract| {
            let schema = find_contract_schema(&project_root, &contract.struct_name())
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            environment.inputs(&[
                ("split", &group.env_description()),
                ("schema-capacity", &capacity.to_string()),
                ("schema", &schema),
                ("package", &group.host_crate.package),
                ("workspace", &self.project.is_cargo_workspace().to_string()),
                ("wasm-opt", &wasm_opt.description()),
            ])
        };

        let (fresh, stale): (Vec<&Contract>, Vec<&Contract>) =
            asked.iter().copied().partition(|contract| {
                fingerprint::is_fresh(
                    &self.wasm_fingerprint_path(target_dir, contract),
                    &paths::wasm_path_in_wasm_dir(&contract.struct_name(), &project_root),
                    &inputs(contract),
                )
            });
        if !fresh.is_empty() {
            log::info(format!(
                "{} of {} wasm files are up to date: {}",
                fresh.len(),
                asked.len(),
                fresh
                    .iter()
                    .map(|contract| contract.struct_name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if stale.is_empty() {
            return Ok(());
        }

        let mut env = group.env();
        env.push((
            ODRA_SCHEMA_CAPACITY_ENV_KEY.to_string(),
            capacity.to_string(),
        ));
        command::cargo_build_split_wasm(
            &project_root,
            &group.host_crate,
            self.project.is_cargo_workspace(),
            &env,
        )?;
        let build_contract = format!("{}_build_contract", group.host_crate.name);
        let combined_path = paths::wasm_path_in_target_dir(target_dir, &build_contract);
        let combined = std::fs::read(&combined_path).map_err(|error| {
            Error::UnreadableWasm(group.host_crate.name.clone(), error.to_string())
        })?;
        let exported = split::exported_contracts(&combined)
            .map_err(|error| Error::UnreadableWasm(group.host_crate.name.clone(), error))?;
        if exported.is_empty() {
            return Err(Error::NotASplitBuild(group.host_crate.name.clone()));
        }

        for contract in stale {
            let module = self.qualified(contract);
            let child = contract
                .child_contract()
                .map(|child| self.qualified(&child));
            let wasm =
                split::split(&combined, &module, child.as_deref()).map_err(
                    |error| match error {
                        SplitError::NoExports => self.not_linked(contract, &group.host_crate.name),
                        SplitError::ChildExportClash(name) => Error::ChildExportClash(
                            contract.fqn.clone(),
                            contract.child.clone().unwrap_or_default(),
                            name,
                        ),
                        SplitError::Unreadable(reason) => {
                            Error::UnreadableWasm(contract.fqn.clone(), reason)
                        }
                    },
                )?;
            if !wasm::exports_function(&wasm, wasm::INSTALLER_ENTRY_POINT)
                .map_err(|reason| Error::UnreadableWasm(contract.fqn.clone(), reason))?
            {
                return Err(Error::WasmWithoutEntryPoints(contract.fqn.clone()));
            }

            let target = paths::wasm_path_in_wasm_dir(&contract.struct_name(), &project_root);
            log::info(format!("Saving {}", target.display()));
            std::fs::write(&target, wasm)?;
            self.remove_stale_member_copies(contract);
            command::wasm_opt(&target, &project_root, wasm_opt)?;
            if let Some(schema) = schemas.get(&contract.fqn) {
                let optimized = std::fs::read(&target)?;
                let injected = split::inject_schema(&optimized, schema).map_err(|error| {
                    Error::SchemaInjectionFailed(
                        contract.fqn.clone(),
                        match error {
                            InjectError::Unreadable(reason) => reason,
                            InjectError::NoSlot => "the wasm has no schema slot".to_string(),
                            InjectError::SlotVersion(version) => {
                                format!("unknown schema slot version {version}")
                            }
                            InjectError::TooLarge(len, capacity) => {
                                format!("the schema has {len} bytes, the buffer {capacity}")
                            }
                        },
                    )
                })?;
                std::fs::write(&target, injected)?;
            }
            command::wasm_strip(&target, &project_root)?;

            let mut extra_files = self.manifests(&group.host_crate.root);
            extra_files.push(target);
            if let Some(schema) = find_contract_schema(&project_root, &contract.struct_name()) {
                extra_files.push(schema);
            }
            fingerprint::record_or_warn(
                &self.wasm_fingerprint_path(target_dir, contract),
                &paths::dep_info_path_in_target_dir(target_dir, &build_contract),
                &extra_files,
                inputs(contract),
            );
        }
        Ok(())
    }

    /// `<defining crate>::<Struct>`, the name a split build exports a contract's functions
    /// under.
    fn qualified(&self, contract: &Contract) -> String {
        format!(
            "{}::{}",
            contract.defining_crate(self.project).replace('-', "_"),
            contract.struct_name()
        )
    }

    /// The error for a contract the build exported nothing of.
    fn not_linked(&self, contract: &Contract, host_crate_name: &str) -> Error {
        match contract.source(self.project) {
            ContractSource::Dependency(dependency) => Error::DependencyNotLinked(
                contract.fqn.clone(),
                dependency,
                host_crate_name.to_string(),
            ),
            _ => Error::WasmWithoutEntryPoints(contract.fqn.clone()),
        }
    }

    fn wasm_fingerprint_path(&self, target_dir: &Path, contract: &Contract) -> PathBuf {
        fingerprint::path(
            target_dir,
            &self.project.project_root(),
            &contract.struct_name(),
            fingerprint::Output::Wasm,
        )
    }

    /// Builds, saves and optimizes the wasm file of every selected contract whose wasm is not up
    /// to date (see the `fingerprint` module), several at a time.
    fn build_wasm_files(&self) {
        log::info("Generating wasm files...");
        let project_root = self.project.project_root();
        command::mkdir(paths::wasm_dir(&project_root)).unwrap_or_else(|err| err.print_and_die());

        let contracts =
            utils::contracts(self.project, self.contracts_names()).unwrap_or_else(|_| {
                Error::FailedToParseArgument("contracts_names".to_string()).print_and_die()
            });

        utils::validate_external_contracts(self.project, &contracts);

        // Checked before the first build, so a missing wasm-opt is not found out after the last.
        let wasm_opt = WasmOptFlags::detect();
        let environment = fingerprint::Environment::detect();
        let target_dir = paths::build_target_dir(&project_root);
        let total = contracts.len();
        let (fresh, stale): (Vec<_>, Vec<_>) = contracts.into_iter().partition(|contract| {
            fingerprint::is_fresh(
                &fingerprint::path(
                    &target_dir,
                    &project_root,
                    &contract.struct_name(),
                    fingerprint::Output::Wasm,
                ),
                &paths::wasm_path_in_wasm_dir(&contract.struct_name(), &project_root),
                &self.build_inputs(contract, &environment, &wasm_opt),
            )
        });
        if !fresh.is_empty() {
            log::info(format!(
                "{} of {total} wasm files are up to date: {}",
                fresh.len(),
                fresh
                    .iter()
                    .map(Contract::struct_name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if stale.is_empty() {
            return;
        }

        Workers::new(self.jobs, &project_root)
            .run("Building", stale, |contract, worker| {
                self.build_contract(contract, worker, &wasm_opt, &environment, &target_dir)
            })
            .unwrap_or_else(|error| error.print_and_die());
    }

    /// Builds one contract, saves its wasm to the `wasm` directory, optimizes it and records
    /// what it was built from.
    fn build_contract(
        &self,
        contract: &Contract,
        worker: &Worker,
        wasm_opt: &WasmOptFlags,
        environment: &fingerprint::Environment,
        project_target_dir: &Path,
    ) -> Result<(), Error> {
        let project_root = self.project.project_root();
        let host_crate = contract.host_crate(self.project);
        command::cargo_build_wasm_files(
            &project_root,
            &contract.odra_module_value(self.project),
            &host_crate,
            self.project.is_cargo_workspace(),
            worker.cargo_target_dir(),
            worker.capture_output(),
        )?;

        let build_contract = format!("{}_build_contract", host_crate.name);
        let source = paths::wasm_path_in_target_dir(&worker.target_dir, &build_contract);
        self.check_entry_points(contract, &host_crate.name, &source)?;
        let target = paths::wasm_path_in_wasm_dir(&contract.struct_name(), &project_root);
        log::info(format!("Saving {}", target.display()));
        command::copy_file(&source, &target)?;
        self.remove_stale_member_copies(contract);
        command::process_wasm(&contract.struct_name(), &project_root, wasm_opt)?;

        let mut extra_files = self.manifests(&host_crate.root);
        extra_files.push(target);
        fingerprint::record_or_warn(
            &fingerprint::path(
                project_target_dir,
                &project_root,
                &contract.struct_name(),
                fingerprint::Output::Wasm,
            ),
            &paths::dep_info_path_in_target_dir(&worker.target_dir, &build_contract),
            &extra_files,
            self.build_inputs(contract, environment, wasm_opt),
        );
        Ok(())
    }

    /// Fails if the wasm just built at `wasm` cannot be installed: every Odra contract exports
    /// the `call` function the VM runs on install.
    ///
    /// The build itself succeeds without it. The usual cause is a contract from a dependency
    /// crate that nothing in the host crate refers to, so Rust did not link it; the check of the
    /// sources before the build (`utils::validate_external_contracts`) is fooled by a comment.
    /// The wasm is checked before it is saved, so a file that cannot be deployed is never left
    /// in the `wasm` directory.
    fn check_entry_points(
        &self,
        contract: &Contract,
        host_crate_name: &str,
        wasm: &Path,
    ) -> Result<(), Error> {
        let unreadable = |reason: String| Error::UnreadableWasm(contract.fqn.clone(), reason);
        let bytes = std::fs::read(wasm).map_err(|error| unreadable(error.to_string()))?;
        if wasm::exports_function(&bytes, wasm::INSTALLER_ENTRY_POINT).map_err(unreadable)? {
            return Ok(());
        }
        Err(match contract.source(self.project) {
            ContractSource::Dependency(dependency) => Error::DependencyNotLinked(
                contract.fqn.clone(),
                dependency,
                host_crate_name.to_string(),
            ),
            _ => Error::WasmWithoutEntryPoints(contract.fqn.clone()),
        })
    }

    /// The environment a contract's wasm is built under, for its fingerprint.
    fn build_inputs(
        &self,
        contract: &Contract,
        environment: &fingerprint::Environment,
        wasm_opt: &WasmOptFlags,
    ) -> BTreeMap<String, String> {
        let host_crate = contract.host_crate(self.project);
        environment.inputs(&[
            ("odra-module", &contract.odra_module_value(self.project)),
            ("package", &host_crate.package),
            ("workspace", &self.project.is_cargo_workspace().to_string()),
            ("wasm-opt", &wasm_opt.description()),
        ])
    }

    fn manifests(&self, host_crate_root: &Path) -> Vec<PathBuf> {
        fingerprint::manifests(self.project, host_crate_root)
    }

    /// Removes this contract's wasm from every workspace member.
    ///
    /// `cargo-odra` 0.1.x copied the built file into the crate that defines the contract. The
    /// Casper test VM takes the first `wasm/<Contract>.wasm` it finds walking up from the
    /// working directory, so a copy left behind by an older version shadows the file just
    /// written at the project root, and the tests of that member would keep running the old
    /// bytecode. Only files this command would itself produce are removed.
    fn remove_stale_member_copies(&self, contract: &Contract) {
        for member_root in &self.project.workspace_members {
            let stale = paths::wasm_path_in_wasm_dir(&contract.struct_name(), member_root);
            if stale.is_file() {
                log::info(format!("Removing stale {}", stale.display()));
                command::rm_file(stale);
            }
        }
    }

    fn contracts_names(&self) -> String {
        self.contracts_names.clone().unwrap_or_default()
    }
}
