use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use convert_case::{Case, Casing};

use crate::{
    actions::schema::SchemaAction,
    cargo_toml,
    command,
    errors::Error,
    log,
    project::{OdraLocation, Project},
    template::{TemplateGenerator, TemplateType},
    utils,
};

/// GenerateClientAction configuration.
pub struct GenerateClientAction<'a> {
    project: &'a mut Project,
    module_root: PathBuf,
    odra_location: OdraLocation,
    template_generator: TemplateGenerator,
}

impl<'a> GenerateClientAction<'a> {
    pub fn new(project: &'a mut Project) -> Self {
        let name = format!("{}_client", project.project_crate_name()).to_case(Case::Snake);
        let module_root = project.project_root().join(name);
        let odra_location = project.project_odra_location();
        let template_generator = TemplateGenerator::new_gh_repo(odra_location.clone());
        GenerateClientAction {
            project,
            module_root,
            odra_location,
            template_generator,
        }
    }

    /// Writes and builds the client of the project's contracts (`<project>_client/pkg-web`) and
    /// odra-storage-reader of the same Odra (`<project>_reader/pkg-web`), the two packages a web
    /// page imports. With `web`, also writes the contracts JSON and the schemas the page loads,
    /// see [Self::export_contracts].
    pub fn generate(&mut self, web: Option<PathBuf>) -> Result<(), Error> {
        utils::check_wasm_pack();
        log::info("Generate client code...");
        match self.add_to_workspace_if_needed() {
            Ok(_) | Err(Error::ClientAlreadyExists) => {
                self.create_crate_structure()?;
                self.write_cargo_toml()?;
                self.write_main_rs()?;
                self.generate_schema();
                self.build_client();
            }
            Err(e) => return Err(e),
        };
        if self.write_reader()? {
            self.build_reader()?;
        }
        self.ignore_build_output()?;
        if let Some(web) = web {
            export_contracts(&self.project.project_root, &web)?;
        }
        Ok(())
    }

    fn reader_root(&self) -> PathBuf {
        let name = format!("{}_reader", self.project.project_crate_name()).to_case(Case::Snake);
        self.project.project_root.join(name)
    }

    /// Writes `<project>_reader`, a crate that only re-exports odra-storage-reader, so wasm-pack
    /// builds it for the web. It decodes the stored fields of the contracts for a page's reads,
    /// and the layout it decodes is Odra's, so it comes from where the project's Odra comes from.
    /// Rewritten every time, to follow a change of the Odra version. `false` when the project's
    /// Odra is too old to have it on crates.io.
    fn write_reader(&self) -> Result<bool, Error> {
        if let OdraLocation::CratesIO(version) = &self.odra_location {
            if !has_storage_reader(version) {
                log::warn(format!(
                    "Odra {version} has no odra-storage-reader on crates.io (published from \
                     2.12.0): <project>_reader is not built."
                ));
                return Ok(false);
            }
        }
        let root = self.reader_root();
        command::mkdir(root.join("src"))?;
        let dependency = cargo_toml::odra_project_dependency_string(
            &self.odra_location,
            "odra-storage-reader",
            false,
        );
        command::write_to_file(
            root.join("Cargo.toml"),
            &reader_cargo_toml(&self.project.project_crate_name(), &dependency),
        )?;
        command::write_to_file(
            root.join("src").join("lib.rs"),
            "pub use odra_storage_reader::*;\n",
        )?;
        Ok(true)
    }

    fn build_reader(&self) -> Result<(), Error> {
        log::info("Building the storage reader...");
        let status = Command::new("wasm-pack")
            .args([
                "build",
                "--target",
                "web",
                "--release",
                "--out-dir",
                "pkg-web",
                ".",
            ])
            .current_dir(self.reader_root())
            .status()?;
        if !status.success() {
            return Err(Error::CommandFailed(format!(
                "wasm-pack build in {}",
                self.reader_root().display()
            )));
        }
        Ok(())
    }

    /// Adds the build output of the client and the reader to the project's `.gitignore`.
    fn ignore_build_output(&self) -> Result<(), Error> {
        let gitignore = self.project.project_root.join(".gitignore");
        if !gitignore.exists() {
            return Ok(());
        }
        let content = command::read_file_content(gitignore.clone())?;
        let crates = [self.module_root.clone(), self.reader_root()];
        let missing = missing_ignores(
            &content,
            crates
                .iter()
                .filter_map(|root| root.file_name())
                .map(|name| name.to_string_lossy().to_string()),
        );
        if missing.is_empty() {
            return Ok(());
        }
        let separator = if content.is_empty() || content.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        command::append_file(
            gitignore,
            &format!(
                "{separator}\n# cargo odra generate-client: build output\n{}\n",
                missing.join("\n")
            ),
        )
    }

    fn create_crate_structure(&self) -> Result<(), Error> {
        let path = self.module_root.clone();
        command::mkdir(path.join("src"))?;
        command::write_to_file(path.join("src").join("lib.rs"), "")
    }

    fn write_cargo_toml(&self) -> Result<(), Error> {
        let cargo_toml_path = self.module_root.join("Cargo.toml");
        if cargo_toml_path.exists() {
            return Ok(());
        }

        let templates = self.template_generator.fetch_templates();
        let client_template = templates
            .iter()
            .find(|template| {
                template.template_type == TemplateType::Client && template.name.contains("cargo")
            })
            .ok_or(Error::TemplateNotFound("WASM Client Cargo".to_string()))?;

        let core = format!(
            "odra-core = {{ {} }}",
            cargo_toml::odra_project_dependency_string(&self.odra_location, "core", false)
        );
        let wasm_client = format!(
            "odra-wasm-client = {{ {} }}",
            cargo_toml::odra_project_dependency_string(
                &self.odra_location,
                "odra-wasm-client",
                false
            )
        );
        let wasm_client_builder = format!(
            "odra-wasm-client-builder = {{ {} }}",
            cargo_toml::opt_odra_project_dependency_string(
                &self.odra_location,
                "odra-wasm-client-builder",
                false
            )
        );
        let client_template = self
            .template_generator
            .fetch_template(&client_template.name)
            .replace("#odra_core_dependency", &core)
            .replace("#odra_wasm_client_dependency", &wasm_client)
            .replace("#odra_wasm_client_builder_dependency", &wasm_client_builder)
            .replace("{{project-name}}", &self.project.name.to_case(Case::Kebab))
            .replace("{{lib-name}}", &self.project.name.to_case(Case::Snake));

        command::write_to_file(cargo_toml_path, &client_template)
    }

    fn write_main_rs(&self) -> Result<(), Error> {
        let main_rs_path = self.module_root.join("src").join("main.rs");
        if main_rs_path.exists() {
            return Ok(());
        }

        let templates = self.template_generator.fetch_templates();
        let client_template = templates
            .iter()
            .find(|template| {
                template.template_type == TemplateType::Client && template.name.contains("codegen")
            })
            .ok_or(Error::TemplateNotFound("WASM Client Codegen".to_string()))?;

        let client_template = self
            .template_generator
            .fetch_template(&client_template.name);

        command::write_to_file(main_rs_path, &client_template)
    }

    fn generate_schema(&self) {
        SchemaAction::new(self.project, None).build();
    }

    fn build_client(&self) {
        command::cargo_build_wasm_client(
            self.module_root.clone(),
            self.project.project_root.clone(),
        );
    }

    /// Keeps the client crate out of the project's workspace: it is built on its own, for another
    /// target and with its own dependencies.
    ///
    /// A workspace lists it in `exclude`, or Cargo would refuse to build a package that sits in
    /// the workspace directory without being a member. A single crate project has no workspace
    /// to keep it out of: a package in a subdirectory of another package is on its own already.
    fn add_to_workspace_if_needed(&self) -> Result<(), Error> {
        let cargo_toml_location = self.project.cargo_toml_location.clone();
        let name = format!("{}-client", self.project.project_crate_name()).to_case(Case::Snake);
        let mut cargo_toml = cargo_toml::load_cargo_toml(&cargo_toml_location);
        let Some(workspace) = cargo_toml.workspace.as_ref() else {
            return Ok(());
        };
        let client_exists = workspace.exclude.iter().any(|member| member == &name);

        if client_exists {
            return Err(Error::ClientAlreadyExists);
        }
        cargo_toml
            .workspace
            .as_mut()
            .map(|workspace| {
                workspace.exclude.push(name);
            })
            .ok_or(Error::ClientCreateFailed)?;

        crate::cargo_toml::save_cargo_toml(cargo_toml_location, &cargo_toml)
    }
}

/// Whether `odra-storage-reader` is on crates.io for this Odra version requirement: from 2.12.0.
fn has_storage_reader(version: &str) -> bool {
    let mut parts = version
        .trim_start_matches(['^', '=', '~'])
        .split('.')
        .map(|part| part.parse::<u64>());
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor) >= (2, 12),
        (Some(Ok(major)), None) => major > 2,
        // A requirement this does not understand is left to Cargo.
        _ => true,
    }
}

fn reader_cargo_toml(project_crate_name: &str, dependency: &str) -> String {
    let name = format!("{project_crate_name}_reader").to_case(Case::Snake);
    format!(
        r#"# Written by `cargo odra generate-client`, again on every run: odra-storage-reader of the
# project's Odra, built for a web page with wasm-pack (pkg-web).
[package]
name = "{name}"
version = "0.1.0"
edition = "2021"
publish = false

[lib]
crate-type = ["cdylib"]

[dependencies]
odra-storage-reader = {{ {dependency} }}

# Not part of the project's workspace.
[workspace]
"#
    )
}

/// The `.gitignore` lines for the build output of `crates` that `content` does not have yet.
fn missing_ignores(content: &str, crates: impl Iterator<Item = String>) -> Vec<String> {
    let present: Vec<&str> = content.lines().map(str::trim).collect();
    crates
        .flat_map(|name| [format!("/{name}/target"), format!("/{name}/pkg-web")])
        .filter(|line| !present.contains(&line.as_str()))
        .collect()
}

/// Writes `<web>/public/contracts.<chain>.json` for every `resources/<chain>-contracts.toml` the
/// CLI wrote when it deployed (`contracts.json` for `resources/contracts.toml`), in the format
/// the client's `Contracts.fromPath` loads, and copies the schema of every contract named there
/// to `<web>/public/schemas/<Contract>.json`, for the reader to decode its stored fields with.
pub fn export_contracts(project_root: &Path, web: &Path) -> Result<(), Error> {
    let resources = project_root.join("resources");
    let mut files: Vec<(PathBuf, String)> = fs::read_dir(&resources)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let file = entry.file_name().to_string_lossy().to_string();
                    let json = contracts_json_name(&file)?;
                    Some((entry.path(), json))
                })
                .collect()
        })
        .unwrap_or_default();
    if files.is_empty() {
        return Err(Error::NoDeployedContracts);
    }
    files.sort();

    let public = web.join("public");
    command::mkdir(public.join("schemas"))?;
    let mut names = vec![];
    for (toml_path, json_name) in files {
        let toml = command::read_file_content(toml_path.clone())?;
        let (json, contracts) = contracts_json(&toml).map_err(|error| {
            Error::InvalidContractsFile(format!("{}: {error}", toml_path.display()))
        })?;
        let out = public.join(&json_name);
        command::write_to_file(out.clone(), &json)?;
        log::info(format!(
            "{}: {} contract(s)",
            out.display(),
            contracts.len()
        ));
        names.extend(contracts);
    }
    names.sort();
    names.dedup();

    let schemas = resources.join("casper_contract_schemas");
    for name in names {
        match find_schema(&schemas, &name) {
            Some(schema) => {
                let out = public.join("schemas").join(format!("{name}.json"));
                command::copy_file(&schema, &out)?;
                log::info(format!("{}", out.display()));
            }
            None => log::warn(format!(
                "No schema of {name} in {}: the page cannot read {name}.",
                schemas.display()
            )),
        }
    }
    Ok(())
}

/// `contracts.<chain>.json` for `<chain>-contracts.toml`, `contracts.json` for `contracts.toml`.
fn contracts_json_name(toml_file: &str) -> Option<String> {
    if toml_file == "contracts.toml" {
        return Some("contracts.json".to_string());
    }
    let chain = toml_file.strip_suffix("-contracts.toml")?;
    (!chain.is_empty()).then(|| format!("contracts.{chain}.json"))
}

/// The JSON of a contracts TOML written by odra-cli, and the names of its contracts.
fn contracts_json(toml: &str) -> Result<(String, Vec<String>), String> {
    let value: toml::Table = toml::from_str(toml).map_err(|error| error.to_string())?;
    let last_updated = value
        .get("last_updated")
        .or_else(|| value.get("time"))
        .and_then(|value| value.as_str())
        .unwrap_or("1970-01-01T00:00:00Z");
    let mut names = vec![];
    let mut contracts = vec![];
    for contract in value
        .get("contracts")
        .and_then(|contracts| contracts.as_array())
        .into_iter()
        .flatten()
    {
        let field = |key: &str| {
            contract
                .get(key)
                .and_then(|value| value.as_str())
                .ok_or_else(|| format!("a contract without `{key}`"))
        };
        let name = field("name")?;
        contracts.push(serde_json::json!({
            "name": name,
            "package_hash": field("package_hash")?,
        }));
        names.push(name.to_string());
    }
    let json = serde_json::json!({ "last_updated": last_updated, "contracts": contracts });
    let json = serde_json::to_string_pretty(&json).map_err(|error| error.to_string())?;
    Ok((json + "\n", names))
}

/// The schema file (`*_schema.json`, written by the build) whose `contract_name` is `name`.
fn find_schema(schemas: &Path, name: &str) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(schemas)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().ends_with("_schema.json"))
        .collect();
    files.sort();
    files.into_iter().find(|path| {
        fs::read_to_string(path)
            .ok()
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
            .is_some_and(|schema| schema["contract_name"] == name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_reader_is_on_crates_io_from_odra_2_12() {
        assert!(has_storage_reader("2.12.0"));
        assert!(has_storage_reader("^2.13"));
        assert!(has_storage_reader("3"));
        assert!(!has_storage_reader("2.11.1"));
        assert!(!has_storage_reader("2"));
    }

    #[test]
    fn adds_only_the_missing_gitignore_lines() {
        let content = "/target\n/shop_client/target\n";
        let crates = ["shop_client".to_string(), "shop_reader".to_string()];
        assert_eq!(
            missing_ignores(content, crates.into_iter()),
            vec![
                "/shop_client/pkg-web",
                "/shop_reader/target",
                "/shop_reader/pkg-web"
            ]
        );
    }

    #[test]
    fn names_the_json_after_the_chain() {
        assert_eq!(
            contracts_json_name("casper-test-contracts.toml"),
            Some("contracts.casper-test.json".to_string())
        );
        assert_eq!(
            contracts_json_name("contracts.toml"),
            Some("contracts.json".to_string())
        );
        assert_eq!(contracts_json_name("-contracts.toml"), None);
        assert_eq!(contracts_json_name("Odra.toml"), None);
    }

    #[test]
    fn exports_the_contracts_and_their_schemas() {
        let root = std::env::temp_dir().join(format!("cargo-odra-web-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let schemas = root.join("resources").join("casper_contract_schemas");
        fs::create_dir_all(&schemas).unwrap();
        fs::write(
            root.join("resources").join("casper-net-1-contracts.toml"),
            r#"last_updated = "2026-12-17T10:00:00Z"

[[contracts]]
name = "Shop"
package_name = "Shop"
package_hash = "hash-0101010101010101010101010101010101010101010101010101010101010101"

[[contracts]]
name = "Token"
package_name = "Token"
package_hash = "hash-0202020202020202020202020202020202020202020202020202020202020202"
"#,
        )
        .unwrap();
        fs::write(
            schemas.join("shop_schema.json"),
            r#"{"contract_name": "Shop", "storage": []}"#,
        )
        .unwrap();

        export_contracts(&root, &root.join("web")).unwrap();

        let json: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(root.join("web/public/contracts.casper-net-1.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "last_updated": "2026-12-17T10:00:00Z",
                "contracts": [
                    {"name": "Shop", "package_hash": "hash-0101010101010101010101010101010101010101010101010101010101010101"},
                    {"name": "Token", "package_hash": "hash-0202020202020202020202020202020202020202020202020202020202020202"}
                ]
            })
        );
        assert!(root.join("web/public/schemas/Shop.json").exists());
        // No schema for Token: a warning, not an error.
        assert!(!root.join("web/public/schemas/Token.json").exists());

        // Without a deploy there is nothing to export.
        let empty = root.join("empty");
        fs::create_dir_all(empty.join("resources")).unwrap();
        assert!(matches!(
            export_contracts(&empty, &root.join("web")),
            Err(Error::NoDeployedContracts)
        ));

        let _ = fs::remove_dir_all(&root);
    }
}
