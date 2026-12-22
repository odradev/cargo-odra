//! How a project's contracts are built: one build per contract (Odra 2), or one build of the
//! whole crate split into a wasm per contract (Odra 3, odradev/odra#953).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use crate::{
    cargo_toml::load_cargo_toml,
    command,
    consts::ODRA_BUILD_PROTOCOL_ENV_KEY,
    errors::Error,
    odra_toml::{lower_bound, Contract, HostCrate},
    project::{OdraLocation, Project},
};

/// The first Odra major version whose `odra-build` understands `ODRA_BUILD_PROTOCOL=3`.
const SPLIT_ODRA_MAJOR: u64 = 3;

/// How the wasm files and schemas of a project are built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildProtocol {
    /// One build of the host crate per contract, the contract chosen with `ODRA_MODULE` (and,
    /// for Odra 2.11 and newer, `ODRA_BUILD_PROTOCOL=2` with a per-crate variable).
    PerContract,
    /// `ODRA_BUILD_PROTOCOL=3`: one build of each host crate for all its contracts, cut into a
    /// wasm per contract, the schema written into each; one run of the schema binary per crate.
    Split,
}

impl BuildProtocol {
    /// The protocol of `project`.
    ///
    /// `ODRA_BUILD_PROTOCOL` set to `3`, or to `1` / `2`, in the environment of `cargo odra`
    /// decides; that is how an Odra checkout not yet versioned 3 is built split, or Odra 3 built
    /// per contract. Otherwise the version of `odra` decides: the one `Cargo.lock` resolved, or
    /// without a lock file the lowest one the manifest allows (a git or path dependency without a
    /// lock file is built per contract).
    pub fn detect(project: &Project) -> BuildProtocol {
        let forced = std::env::var(ODRA_BUILD_PROTOCOL_ENV_KEY).ok();
        let locked = locked_odra_major(&project.project_root().join("Cargo.lock"));
        Self::decide(forced.as_deref(), locked, &project.project_odra_location())
    }

    fn decide(
        forced: Option<&str>,
        locked_major: Option<u64>,
        location: &OdraLocation,
    ) -> BuildProtocol {
        match forced.map(str::trim) {
            Some("3") => return BuildProtocol::Split,
            Some("1") | Some("2") => return BuildProtocol::PerContract,
            _ => {}
        }
        let major = locked_major.or(match location {
            OdraLocation::CratesIO(version) => lower_bound(version).map(|(major, _)| major),
            _ => None,
        });
        match major {
            Some(major) if major >= SPLIT_ODRA_MAJOR => BuildProtocol::Split,
            _ => BuildProtocol::PerContract,
        }
    }
}

/// The contracts one crate builds in a split build: one `cargo build` (and one schema run) for all
/// of them.
pub struct SplitGroup {
    /// The crate whose binaries build the contracts.
    pub host_crate: HostCrate,
    /// Every contract of `Odra.toml` this crate builds, whichever were asked for: building them
    /// all costs one build either way, and keeps the build cached between `-c` selections.
    pub contracts: Vec<Contract>,
    /// The structs to build per defining crate (`odra_modules` -> `Cep18`, `Erc20`), the
    /// factories' children included.
    pub modules: BTreeMap<String, BTreeSet<String>>,
}

impl SplitGroup {
    /// The split groups of `project`, one per host crate, in the order of `Odra.toml`.
    pub fn of(project: &Project) -> Vec<SplitGroup> {
        let mut groups: Vec<SplitGroup> = vec![];
        for contract in project.odra_toml().contracts {
            let host_crate = contract.host_crate(project);
            let index = match groups
                .iter()
                .position(|group| group.host_crate == host_crate)
            {
                Some(index) => index,
                None => {
                    groups.push(SplitGroup {
                        host_crate,
                        contracts: vec![],
                        modules: BTreeMap::new(),
                    });
                    groups.len() - 1
                }
            };
            let group = &mut groups[index];
            group.add_module(&contract, project);
            if let Some(child) = contract.child_contract() {
                group.add_module(&child, project);
            }
            group.contracts.push(contract);
        }
        groups
    }

    fn add_module(&mut self, contract: &Contract, project: &Project) {
        self.modules
            .entry(contract.defining_crate(project).replace('-', "_"))
            .or_default()
            .insert(contract.struct_name());
    }

    /// Whether the group builds `contract`.
    pub fn builds(&self, contract: &Contract) -> bool {
        self.contracts.iter().any(|own| own.fqn == contract.fqn)
    }

    /// The environment of the group's build, see [command::split_env].
    pub fn env(&self) -> Vec<(String, String)> {
        command::split_env(&self.modules)
    }

    /// The environment as one string, for the fingerprints: a contract is rebuilt when the set of
    /// contracts built with it changes, as that changes the build.
    pub fn env_description(&self) -> String {
        self.env()
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Fails if the crate's `bin/build_schema.rs` cannot write the schemas of a split build: it
    /// has to use `odra::write_contract_schemas!()` (Odra 3). Without the check the build fails
    /// with an undefined `casper_contract_schema` symbol, which does not say what to do.
    pub fn check_schema_binary(&self) -> Result<(), Error> {
        let binary = format!("{}_build_schema", self.host_crate.name.replace('-', "_"));
        let manifest = load_cargo_toml(&self.host_crate.root.join("Cargo.toml"));
        let path = manifest
            .bin
            .iter()
            .find(|bin| bin.name.as_deref() == Some(binary.as_str()))
            .and_then(|bin| bin.path.clone())
            .unwrap_or_else(|| format!("src/bin/{binary}.rs"));
        let path = self.host_crate.root.join(path);
        // A binary that cannot be found is left to cargo to report.
        match std::fs::read_to_string(&path) {
            Ok(source) if !source.contains("write_contract_schemas!") => {
                Err(Error::SchemaBinaryNotSplit(path.display().to_string()))
            }
            _ => Ok(()),
        }
    }
}

/// The major version of the `odra` package `Cargo.lock` at `lock_file` resolved (the highest one,
/// should there be several), if the file exists and lists it.
fn locked_odra_major(lock_file: &Path) -> Option<u64> {
    let content = std::fs::read_to_string(lock_file).ok()?;
    locked_major_in(&content, "odra")
}

fn locked_major_in(lock: &str, package: &str) -> Option<u64> {
    let mut majors = vec![];
    let mut name = None;
    for line in lock.lines().map(str::trim) {
        if line == "[[package]]" {
            name = None;
        } else if let Some(value) = line.strip_prefix("name = ") {
            name = Some(value.trim_matches('"'));
        } else if let Some(value) = line.strip_prefix("version = ") {
            if name == Some(package) {
                if let Some(major) = value
                    .trim_matches('"')
                    .split('.')
                    .next()
                    .and_then(|major| major.parse().ok())
                {
                    majors.push(major);
                }
            }
        }
    }
    majors.into_iter().max()
}

#[cfg(test)]
mod tests {
    use super::{locked_major_in, BuildProtocol};
    use crate::project::OdraLocation;

    const LOCK: &str = r#"
version = 4

[[package]]
name = "odra"
version = "3.0.0"
dependencies = [
 "odra-core",
]

[[package]]
name = "odra-core"
version = "2.12.0"
"#;

    #[test]
    fn reads_the_locked_major_version_of_a_package() {
        assert_eq!(locked_major_in(LOCK, "odra"), Some(3));
        assert_eq!(locked_major_in(LOCK, "odra-core"), Some(2));
        assert_eq!(locked_major_in(LOCK, "odra-modules"), None);
        // The lock file's own `version = 4` belongs to no package.
        assert_eq!(locked_major_in("version = 4\n", "odra"), None);
    }

    #[test]
    fn odra_3_is_built_split_and_older_releases_per_contract() {
        let crates_io = |version: &str| OdraLocation::CratesIO(version.to_string());
        let local = OdraLocation::Local("../odra".into());
        assert_eq!(
            BuildProtocol::decide(None, Some(3), &crates_io("2.12")),
            BuildProtocol::Split
        );
        assert_eq!(
            BuildProtocol::decide(None, Some(2), &local),
            BuildProtocol::PerContract
        );
        // Without a lock file, the manifest's requirement.
        assert_eq!(
            BuildProtocol::decide(None, None, &crates_io("3.0.0")),
            BuildProtocol::Split
        );
        assert_eq!(
            BuildProtocol::decide(None, None, &crates_io("^2.13")),
            BuildProtocol::PerContract
        );
        assert_eq!(
            BuildProtocol::decide(None, None, &local),
            BuildProtocol::PerContract
        );
    }

    #[test]
    fn odra_build_protocol_in_the_environment_decides() {
        let local = OdraLocation::Local("../odra".into());
        assert_eq!(
            BuildProtocol::decide(Some("3"), Some(2), &local),
            BuildProtocol::Split
        );
        assert_eq!(
            BuildProtocol::decide(Some("2"), Some(3), &local),
            BuildProtocol::PerContract
        );
        // Anything else is ignored.
        assert_eq!(
            BuildProtocol::decide(Some("three"), Some(3), &local),
            BuildProtocol::Split
        );
    }
}
