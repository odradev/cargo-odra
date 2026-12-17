//! `cargo odra cli`: runs the project's command line tool, the `[[bin]]` built from `cli.rs`
//! (`<project>_cli` in a generated project), without looking up its name.

use std::{path::Path, process::Command};

use crate::{errors::Error, log, project::Project};

/// A binary target of the project that runs the Odra CLI.
#[derive(Debug, PartialEq, Eq)]
pub struct CliBinary {
    /// The package that has the binary, for `cargo run --package`.
    pub package: String,
    /// The binary's name, for `cargo run --bin`.
    pub bin: String,
}

/// Runs the project's CLI binary with `args`, from the project root (where `Odra.toml`, the `.env`
/// files and `resources/` are), and exits with its exit code.
///
/// The arguments go to the binary as they are, so its own flags work here too, e.g.
/// `cargo odra cli --livenet-env nctl --secret-key .node-keys/secret_key_1.pem contract ...`.
pub fn run_cli(project: &Project, args: Vec<String>) -> ! {
    let root = project.project_root();
    let binary = find_cli_binary(&root).unwrap_or_else(|error| error.print_and_die());
    log::info(format!("Running {} {}", binary.bin, args.join(" ")));
    let status = Command::new("cargo")
        .current_dir(&root)
        .args([
            "run",
            "--quiet",
            "--package",
            &binary.package,
            "--bin",
            &binary.bin,
            "--",
        ])
        .args(&args)
        .status()
        .unwrap_or_else(|_| Error::CommandFailed("cargo run".to_string()).print_and_die());
    std::process::exit(status.code().unwrap_or(1));
}

/// The one binary target of the project built from a file named `cli.rs`.
fn find_cli_binary(root: &Path) -> Result<CliBinary, Error> {
    let output = Command::new("cargo")
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .map_err(|_| Error::CommandFailed("cargo metadata".to_string()))?;
    if !output.status.success() {
        return Err(Error::CommandFailed(format!(
            "cargo metadata: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| Error::CommandFailed(format!("cargo metadata: {error}")))?;
    pick_cli_binary(&metadata)
}

/// Picks the binary built from `cli.rs` among the bin targets of `cargo metadata`'s packages.
fn pick_cli_binary(metadata: &serde_json::Value) -> Result<CliBinary, Error> {
    let mut found = Vec::new();
    let mut other_bins = Vec::new();
    let packages = metadata["packages"].as_array().cloned().unwrap_or_default();
    for package in &packages {
        let package_name = package["name"].as_str().unwrap_or_default();
        for target in package["targets"].as_array().cloned().unwrap_or_default() {
            let is_bin = target["kind"]
                .as_array()
                .map(|kinds| kinds.iter().any(|kind| kind == "bin"))
                .unwrap_or(false);
            if !is_bin {
                continue;
            }
            let bin = target["name"].as_str().unwrap_or_default().to_string();
            let from_cli_rs = target["src_path"]
                .as_str()
                .map(|path| Path::new(path).file_name() == Some("cli.rs".as_ref()))
                .unwrap_or(false);
            if from_cli_rs {
                found.push(CliBinary {
                    package: package_name.to_string(),
                    bin,
                });
            } else {
                other_bins.push(bin);
            }
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(Error::CliBinaryNotFound(other_bins.join(", "))),
        _ => Err(Error::ManyCliBinaries(
            found
                .iter()
                .map(|binary| format!("{} ({})", binary.bin, binary.package))
                .collect::<Vec<_>>()
                .join(", "),
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{pick_cli_binary, CliBinary};
    use crate::errors::Error;

    fn target(name: &str, kind: &str, src_path: &str) -> serde_json::Value {
        json!({ "name": name, "kind": [kind], "src_path": src_path })
    }

    #[test]
    fn finds_the_binary_built_from_cli_rs() {
        let metadata = json!({ "packages": [{
            "name": "my_token",
            "targets": [
                target("my_token", "lib", "/p/src/lib.rs"),
                target("my_token_build_contract", "bin", "/p/bin/build_contract.rs"),
                target("my_token_build_schema", "bin", "/p/bin/build_schema.rs"),
                target("my_token_cli", "bin", "/p/bin/cli.rs"),
            ]
        }]});
        assert_eq!(
            pick_cli_binary(&metadata).unwrap(),
            CliBinary {
                package: "my_token".to_string(),
                bin: "my_token_cli".to_string()
            }
        );
    }

    #[test]
    fn finds_it_in_a_workspace_member() {
        let metadata = json!({ "packages": [
            { "name": "flipper", "targets": [target("flipper", "lib", "/p/flipper/src/lib.rs")] },
            { "name": "casper-cli", "targets": [target("proj_cli", "bin", "/p/cli/cli.rs")] },
        ]});
        assert_eq!(
            pick_cli_binary(&metadata).unwrap(),
            CliBinary {
                package: "casper-cli".to_string(),
                bin: "proj_cli".to_string()
            }
        );
    }

    #[test]
    fn none_or_several_is_an_error() {
        let none = json!({ "packages": [{
            "name": "p",
            "targets": [target("p_build_contract", "bin", "/p/bin/build_contract.rs")]
        }]});
        assert!(matches!(
            pick_cli_binary(&none),
            Err(Error::CliBinaryNotFound(bins)) if bins == "p_build_contract"
        ));
        let several = json!({ "packages": [{
            "name": "p",
            "targets": [target("a_cli", "bin", "/p/a/cli.rs"), target("b_cli", "bin", "/p/b/cli.rs")]
        }]});
        assert!(matches!(
            pick_cli_binary(&several),
            Err(Error::ManyCliBinaries(bins)) if bins == "a_cli (p), b_cli (p)"
        ));
    }
}
