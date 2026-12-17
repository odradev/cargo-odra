//! `cargo odra nctl up` / `down`: a local Casper network (NCTL in Docker) for a project.

use std::{
    path::Path,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

use crate::{command, errors::Error, log};

/// The NCTL image the generated projects' `.env.sample` documents.
pub const NCTL_IMAGE: &str = "makesoftware/casper-nctl:v203";
/// The container name the Odra docs, examples and odra-plugin use.
pub const NCTL_CONTAINER: &str = "mynctl";
/// JSON-RPC, REST, events (SSE) and the node's speculative execution port, as `host:container`.
const NCTL_PORTS: [&str; 4] = ["11101:11101", "14101:14101", "18101:18101", "25101:25101"];
const RPC_URL: &str = "http://localhost:11101/rpc";
const USERS_DIR: &str = "/home/casper/casper-nctl/assets/net-1/users";
/// Where the keys go, under the project root.
const KEYS_DIR: &str = ".node-keys";
/// The livenet settings file, selected with `--livenet-env nctl` (`ODRA_CASPER_LIVENET_ENV`).
const ENV_FILE: &str = "nctl.env";

/// `nctl.env`: the node of the container and the keys of its first two funded users.
pub const NCTL_ENV: &str = "\
ODRA_CASPER_LIVENET_SECRET_KEY_PATH=.node-keys/secret_key.pem
ODRA_CASPER_LIVENET_NODE_ADDRESS=http://localhost:11101
ODRA_CASPER_LIVENET_EVENTS_URL=http://localhost:18101/events
ODRA_CASPER_LIVENET_CHAIN_NAME=casper-net-1
# second funded account, available as env.get_account(1)
ODRA_CASPER_LIVENET_KEY_1=.node-keys/secret_key_1.pem
";

/// Allows cross-origin requests on node 1's RPC (the sidecar), which a plain NCTL node refuses,
/// and restarts the node and its sidecar. Prints `already` when nothing had to change.
const ENABLE_CORS: &str = r#"set -e
D=$(ls -d /home/casper/casper-nctl/assets/net-1/nodes/node-1/config/*/ | tail -1)
S=/home/casper/casper-nctl/assets/net-1/daemon/config/supervisord.conf
if ! grep -q '^cors_origin = ""' "$D/sidecar.toml"; then echo already; exit 0; fi
sed -i 's/^cors_origin = ""/cors_origin = "*"/' "$D/sidecar.toml"
supervisorctl -c "$S" restart validators-1:casper-net-1-node-1 validators-1:casper-net-1-sidecar-1 >/dev/null
"#;

/// Starts NCTL if it is not running, waits for its first block, writes the keys of users 1 and 2
/// to `.node-keys/` and, if missing, `nctl.env` in `project_root`; with `cors`, lets a web page
/// call node 1's RPC.
pub fn up(project_root: &Path, cors: bool, timeout: Duration) -> Result<(), Error> {
    check_docker()?;
    if is_running()? {
        log::info(format!("{NCTL_CONTAINER} is running."));
    } else {
        log::info(format!("Starting {NCTL_CONTAINER} ({NCTL_IMAGE})..."));
        docker(&run_args())?;
    }
    wait_for_first_block(timeout)?;
    write_keys(project_root)?;
    write_env(project_root)?;
    ignore_secrets(project_root)?;
    if cors {
        enable_cors(timeout)?;
    }
    log::info(format!(
        "NCTL is ready: RPC {RPC_URL}, chain casper-net-1, accounts 0 and 1 from {KEYS_DIR}/. \
         Use it with `cargo odra cli --livenet-env nctl <command>` (Odra 2.13), or set \
         ODRA_CASPER_LIVENET_ENV=nctl. Stop it with `cargo odra nctl down`."
    ));
    Ok(())
}

/// Stops the container (it was started with `--rm`, so it is removed too).
pub fn down() -> Result<(), Error> {
    check_docker()?;
    if !is_running()? {
        log::info(format!("{NCTL_CONTAINER} is not running."));
        return Ok(());
    }
    docker(&["stop", NCTL_CONTAINER])?;
    log::info(format!("{NCTL_CONTAINER} stopped."));
    Ok(())
}

fn run_args() -> Vec<&'static str> {
    let mut args = vec!["run", "--rm", "--cpus=1", "--name", NCTL_CONTAINER, "-d"];
    for port in NCTL_PORTS {
        args.extend(["-p", port]);
    }
    args.push(NCTL_IMAGE);
    args
}

fn check_docker() -> Result<(), Error> {
    match Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .output()
    {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(Error::Nctl(format!(
            "Docker is installed but its daemon does not answer ({}). Start Docker and try again.",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
        Err(_) => Err(Error::Nctl(
            "Docker is not installed (no `docker` in PATH). NCTL runs in Docker: \
             https://docs.docker.com/get-docker/"
                .to_string(),
        )),
    }
}

fn is_running() -> Result<bool, Error> {
    let filter = format!("name=^{NCTL_CONTAINER}$");
    let output = docker(&["ps", "--filter", &filter, "--format", "{{.Names}}"])?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|name| name.trim() == NCTL_CONTAINER))
}

fn docker(args: &[&str]) -> Result<Output, Error> {
    let output = Command::new("docker").args(args).output()?;
    if !output.status.success() {
        return Err(Error::Nctl(format!(
            "docker {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output)
}

/// The RPC answers about 20 seconds before the first block; a transaction sent in between fails
/// with "blockchain is empty", so this waits for a block height.
fn wait_for_first_block(timeout: Duration) -> Result<(), Error> {
    log::info(format!("Waiting for the first block at {RPC_URL}..."));
    let start = Instant::now();
    while start.elapsed() < timeout {
        if rpc_status().as_deref().is_some_and(has_block) {
            log::info(format!("NCTL is up ({} s).", start.elapsed().as_secs()));
            return Ok(());
        }
        thread::sleep(Duration::from_secs(3));
    }
    Err(Error::Nctl(format!(
        "no block at {RPC_URL} within {} s. Check the container: docker logs {NCTL_CONTAINER}",
        timeout.as_secs()
    )))
}

fn rpc_status() -> Option<String> {
    ureq::post(RPC_URL)
        .config()
        .timeout_global(Some(Duration::from_secs(2)))
        .build()
        .header("content-type", "application/json")
        .send(r#"{"jsonrpc":"2.0","id":1,"method":"info_get_status"}"#)
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()
}

/// Whether an `info_get_status` response reports a block.
fn has_block(status: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(status)
        .ok()
        .and_then(|status| status["result"]["last_added_block_info"]["height"].as_u64())
        .is_some()
}

/// Copies the secret keys of NCTL users 1 and 2 to `.node-keys/secret_key.pem` and
/// `secret_key_1.pem`, readable by the owner only.
fn write_keys(project_root: &Path) -> Result<(), Error> {
    let keys = project_root.join(KEYS_DIR);
    command::mkdir(keys.clone())?;
    for (user, file) in [(1, "secret_key.pem"), (2, "secret_key_1.pem")] {
        let source = format!("{USERS_DIR}/user-{user}/secret_key.pem");
        let output = docker(&["exec", NCTL_CONTAINER, "cat", &source])?;
        if output.stdout.is_empty() {
            return Err(Error::Nctl(format!(
                "{source} in {NCTL_CONTAINER} is empty"
            )));
        }
        let path = keys.join(file);
        std::fs::write(&path, &output.stdout)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    log::info(format!(
        "{KEYS_DIR}/secret_key.pem (user-1) and {KEYS_DIR}/secret_key_1.pem (user-2) written."
    ));
    Ok(())
}

/// Writes `nctl.env` unless the project has one: it may hold the user's own settings.
fn write_env(project_root: &Path) -> Result<(), Error> {
    let path = project_root.join(ENV_FILE);
    if path.exists() {
        log::info(format!("{ENV_FILE} exists, left as it is."));
        return Ok(());
    }
    command::write_to_file(path, NCTL_ENV)?;
    log::info(format!("{ENV_FILE} written."));
    Ok(())
}

/// Keeps the keys and `nctl.env` out of git when the project has a `.gitignore` that does not
/// cover them yet (the templates since Odra 2.10 ignore `*.env` and `secret_key*.pem`).
fn ignore_secrets(project_root: &Path) -> Result<(), Error> {
    let gitignore = project_root.join(".gitignore");
    if !gitignore.exists() {
        return Ok(());
    }
    let content = command::read_file_content(gitignore.clone())?;
    let missing = missing_ignores(&content);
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
            "{separator}\n# cargo odra nctl: local network keys and settings\n{}\n",
            missing.join("\n")
        ),
    )
}

/// The `.gitignore` lines `content` needs so that `.node-keys/` and `nctl.env` stay out of git.
fn missing_ignores(content: &str) -> Vec<&'static str> {
    let lines: Vec<&str> = content.lines().map(str::trim).collect();
    let has = |patterns: &[&str]| patterns.iter().any(|pattern| lines.contains(pattern));
    let mut missing = vec![];
    if !has(&[
        ".node-keys",
        ".node-keys/",
        "/.node-keys",
        "/.node-keys/",
        "secret_key*.pem",
        "*.pem",
    ]) {
        missing.push(".node-keys/");
    }
    if !has(&["*.env", "nctl.env", "/nctl.env"]) {
        missing.push("nctl.env");
    }
    missing
}

/// Lets a page served from another origin (a dev server) call node 1's RPC, and waits until the
/// restarted node answers a cross-origin request.
fn enable_cors(timeout: Duration) -> Result<(), Error> {
    let output = docker(&["exec", NCTL_CONTAINER, "bash", "-c", ENABLE_CORS])?;
    if String::from_utf8_lossy(&output.stdout).contains("already") {
        log::info("Cross-origin requests to the RPC are already allowed.");
        return Ok(());
    }
    log::info("Allowing cross-origin requests on node 1's RPC (restarting node 1)...");
    let start = Instant::now();
    while start.elapsed() < timeout {
        if allows_cross_origin() {
            log::info(format!("{RPC_URL} accepts cross-origin requests."));
            return Ok(());
        }
        thread::sleep(Duration::from_secs(3));
    }
    Err(Error::Nctl(format!(
        "{RPC_URL} does not answer cross-origin requests. Check: docker exec {NCTL_CONTAINER} \
         tail /home/casper/casper-nctl/assets/net-1/nodes/node-1/logs/sidecar-stderr.log"
    )))
}

fn allows_cross_origin() -> bool {
    ureq::post(RPC_URL)
        .config()
        .timeout_global(Some(Duration::from_secs(2)))
        .build()
        .header("content-type", "application/json")
        .header("Origin", "http://localhost:5173")
        .send(r#"{"jsonrpc":"2.0","id":1,"method":"info_get_status"}"#)
        .map(|response| {
            response
                .headers()
                .contains_key("access-control-allow-origin")
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_the_documented_image_and_ports() {
        assert_eq!(
            run_args().join(" "),
            "run --rm --cpus=1 --name mynctl -d -p 11101:11101 -p 14101:14101 -p 18101:18101 \
             -p 25101:25101 makesoftware/casper-nctl:v203"
        );
    }

    #[test]
    fn a_status_without_a_block_is_not_ready() {
        assert!(!has_block(
            r#"{"jsonrpc":"2.0","id":1,"result":{"last_added_block_info":null}}"#
        ));
        assert!(has_block(
            r#"{"jsonrpc":"2.0","id":1,"result":{"last_added_block_info":{"height":3}}}"#
        ));
        assert!(!has_block("not json"));
    }

    #[test]
    fn ignores_only_what_the_gitignore_does_not_cover() {
        // A project from the Odra 2.10+ templates.
        assert!(missing_ignores("target\n*.env\nsecret_key*.pem\n").is_empty());
        assert_eq!(missing_ignores("target\n"), vec![".node-keys/", "nctl.env"]);
        assert_eq!(missing_ignores("/.node-keys/\n"), vec!["nctl.env"]);
    }

    #[test]
    fn the_env_file_names_the_written_keys() {
        assert!(NCTL_ENV.contains(&format!("={KEYS_DIR}/secret_key.pem")));
        assert!(NCTL_ENV.contains(&format!("={KEYS_DIR}/secret_key_1.pem")));
        assert!(NCTL_ENV.contains("ODRA_CASPER_LIVENET_CHAIN_NAME=casper-net-1"));
    }
}
