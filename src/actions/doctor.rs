//! `cargo odra doctor`: every tool an Odra project needs, whether it is installed, and how to
//! install what is missing.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{command::MIN_BINARYEN_VERSION, errors::Error, log};

/// Oldest Node.js the web app's tooling (Vite) runs on.
const MIN_NODE_VERSION: (u64, u64) = (20, 19);

/// What a check found.
#[derive(Debug, PartialEq, Eq)]
enum Status {
    Ok,
    /// Installed, but too old to work.
    Old,
    Missing,
}

impl Status {
    fn label(&self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::Old => "OLD",
            Status::Missing => "MISSING",
        }
    }
}

/// One line of the report.
#[derive(Debug)]
struct Check {
    name: String,
    required: bool,
    status: Status,
    /// The version found, or why it does not do.
    detail: String,
    /// How to install or fix it, when the status is not OK.
    fix: String,
}

/// The platform, for the install commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Platform {
    MacOs,
    /// Debian, Ubuntu and their derivatives, WSL included.
    Apt,
    Dnf,
    /// Arch Linux and its derivatives (Manjaro, EndeavourOS).
    Pacman,
    OtherLinux,
    Other,
}

impl Platform {
    fn detect() -> Self {
        match std::env::consts::OS {
            "macos" => Platform::MacOs,
            "linux" => {
                Self::from_os_release(&fs::read_to_string("/etc/os-release").unwrap_or_default())
            }
            _ => Platform::Other,
        }
    }

    /// From the `ID` and `ID_LIKE` lines of `/etc/os-release`.
    fn from_os_release(os_release: &str) -> Self {
        let ids: Vec<String> = os_release
            .lines()
            .filter_map(|line| {
                line.strip_prefix("ID=")
                    .or_else(|| line.strip_prefix("ID_LIKE="))
            })
            .flat_map(|value| {
                value
                    .trim_matches('"')
                    .split_whitespace()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();
        let has = |id: &str| ids.iter().any(|found| found == id);
        if has("debian") || has("ubuntu") {
            Platform::Apt
        } else if has("fedora") || has("rhel") {
            Platform::Dnf
        } else if has("arch") {
            Platform::Pacman
        } else {
            Platform::OtherLinux
        }
    }

    /// The command that installs a system package, by its apt, dnf, pacman and Homebrew names.
    fn install(&self, apt: &str, dnf: &str, pacman: &str, brew: &str) -> String {
        match self {
            Platform::Apt => format!("sudo apt install {apt}"),
            Platform::Dnf => format!("sudo dnf install {dnf}"),
            Platform::Pacman => format!("sudo pacman -S {pacman}"),
            Platform::MacOs => format!("brew install {brew}"),
            _ => format!("install {apt} with the system package manager"),
        }
    }
}

/// Runs every check, prints the report and fails if something required is missing or too old.
pub fn doctor(current_dir: &Path) -> Result<(), Error> {
    let platform = Platform::detect();
    let project_root = find_project_root(current_dir);
    let toolchain = project_root.as_deref().and_then(pinned_toolchain);

    let mut checks = vec![check_cc(platform), check_rustup()];
    if let Some(channel) = &toolchain {
        checks.push(check_pinned_toolchain(channel));
    }
    checks.push(check_wasm_target(toolchain.as_deref()));
    checks.push(check_wasm_opt(platform));
    checks.push(check_wasm_strip(platform));
    checks.push(check_node());
    checks.push(check_wasm_pack());
    checks.push(check_docker());

    print_report(&checks, project_root.as_deref(), toolchain.as_deref());
    let problems = checks
        .iter()
        .filter(|check| check.required && check.status != Status::Ok)
        .count();
    if problems > 0 {
        return Err(Error::DoctorFoundProblems(problems));
    }
    log::info("Everything Odra needs is installed.");
    Ok(())
}

fn print_report(checks: &[Check], project_root: Option<&Path>, toolchain: Option<&str>) {
    match (project_root, toolchain) {
        (Some(root), Some(channel)) => log::info(format!(
            "Project {}: toolchain {channel} (rust-toolchain).",
            root.display()
        )),
        (Some(root), None) => log::info(format!(
            "Project {}: no rust-toolchain file, the default toolchain builds it.",
            root.display()
        )),
        (None, _) => log::info(
            "Not in an Odra project: the toolchain and the wasm target are those of the default \
             toolchain. Run `cargo odra doctor` in the project to check the one it pins.",
        ),
    }
    let width = checks
        .iter()
        .map(|check| check.name.len())
        .max()
        .unwrap_or(0);
    for check in checks {
        let kind = if check.required { "" } else { " (optional)" };
        println!(
            "{:<8} {:<width$}  {}{kind}",
            check.status.label(),
            check.name,
            check.detail
        );
        if check.status != Status::Ok {
            println!("{:<8} {:<width$}  -> {}", "", "", check.fix);
        }
    }
}

/// `<program> <args>`, which only looks: rustup's proxies and `rustup --version` install the toolchain
/// a project pins when it is missing (rustup 1.28 and later), so a check would download it.
fn command(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args).env("RUSTUP_AUTO_INSTALL", "0");
    command
}

/// The first line of `<program> <args>`'s output (stdout, else stderr), `None` if it cannot run.
fn version_of(program: &str, args: &[&str]) -> Option<String> {
    let output = command(program, args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = if output.stdout.is_empty() {
        output.stderr
    } else {
        output.stdout
    };
    Some(
        String::from_utf8_lossy(&text)
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string(),
    )
}

fn installed(name: &str, required: bool, version: Option<String>, fix: String) -> Check {
    match version {
        Some(version) => Check {
            name: name.to_string(),
            required,
            status: Status::Ok,
            detail: version,
            fix,
        },
        None => Check {
            name: name.to_string(),
            required,
            status: Status::Missing,
            detail: "not found".to_string(),
            fix,
        },
    }
}

fn check_cc(platform: Platform) -> Check {
    let fix = match platform {
        Platform::MacOs => "xcode-select --install".to_string(),
        Platform::Apt => "sudo apt install build-essential".to_string(),
        Platform::Dnf => "sudo dnf install gcc".to_string(),
        Platform::Pacman => "sudo pacman -S gcc".to_string(),
        _ => "install a C compiler (gcc or clang) as cc".to_string(),
    };
    let mut check = installed(
        "C toolchain (cc)",
        true,
        version_of("cc", &["--version"]),
        fix,
    );
    if check.status == Status::Missing {
        check.detail = "not found: every Rust build needs it as the linker".to_string();
    }
    check
}

fn check_rustup() -> Check {
    installed(
        "rustup",
        true,
        version_of("rustup", &["--version"]),
        "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh (not a system rustc: it \
         cannot switch to the toolchain a project pins)"
            .to_string(),
    )
}

/// The toolchain the project pins in `rust-toolchain.toml` or `rust-toolchain`.
fn pinned_toolchain(project_root: &Path) -> Option<String> {
    if let Ok(content) = fs::read_to_string(project_root.join("rust-toolchain.toml")) {
        return toolchain_channel(&content);
    }
    let content = fs::read_to_string(project_root.join("rust-toolchain")).ok()?;
    // The legacy file is either just the channel or the same TOML.
    toolchain_channel(&content).or_else(|| {
        let channel = content.trim();
        (!channel.is_empty() && !channel.contains('\n')).then(|| channel.to_string())
    })
}

fn toolchain_channel(toml: &str) -> Option<String> {
    let value: toml::Table = toml::from_str(toml).ok()?;
    value
        .get("toolchain")?
        .get("channel")?
        .as_str()
        .map(str::to_string)
}

fn installed_toolchains() -> Vec<String> {
    version_of_all("rustup", &["toolchain", "list"])
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// All of the output of a command, empty if it cannot run.
fn version_of_all(program: &str, args: &[&str]) -> String {
    command(program, args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).to_string())
        .unwrap_or_default()
}

/// Whether `toolchain` (as `rustup toolchain list` prints it, with the host triple) is `channel`.
fn is_channel(toolchain: &str, channel: &str) -> bool {
    toolchain == channel
        || toolchain
            .strip_prefix(channel)
            .is_some_and(|rest| rest.starts_with('-'))
}

fn check_pinned_toolchain(channel: &str) -> Check {
    let toolchains = installed_toolchains();
    let found = toolchains
        .iter()
        .any(|toolchain| is_channel(toolchain, channel));
    Check {
        name: "Rust toolchain (pinned)".to_string(),
        required: true,
        status: if found { Status::Ok } else { Status::Missing },
        detail: if found {
            channel.to_string()
        } else {
            format!("{channel} is not installed (rustup installs it on the first build)")
        },
        fix: format!("rustup toolchain install {channel}"),
    }
}

/// The wasm target of the pinned toolchain, or of the default one outside a project.
fn check_wasm_target(channel: Option<&str>) -> Check {
    let mut args = vec!["target", "list", "--installed"];
    if let Some(channel) = channel {
        args.extend(["--toolchain", channel]);
    }
    let found = version_of_all("rustup", &args)
        .lines()
        .any(|target| target.trim() == "wasm32-unknown-unknown");
    let (name, fix) = match channel {
        Some(channel) => (
            "wasm32-unknown-unknown (pinned)",
            format!("rustup target add wasm32-unknown-unknown --toolchain {channel}"),
        ),
        None => (
            "wasm32-unknown-unknown",
            "rustup target add wasm32-unknown-unknown (from inside the project, so it goes to the \
             toolchain the project pins)"
                .to_string(),
        ),
    };
    Check {
        name: name.to_string(),
        required: true,
        status: if found { Status::Ok } else { Status::Missing },
        detail: if found { "installed" } else { "not installed" }.to_string(),
        fix,
    }
}

/// The binaryen version in `wasm-opt --version`: `wasm-opt version 121 (version_121)`.
fn binaryen_version(output: &str) -> Option<u32> {
    output.split_whitespace().nth(2)?.parse().ok()
}

fn check_wasm_opt(platform: Platform) -> Check {
    let fix = match platform {
        Platform::MacOs => "brew install binaryen".to_string(),
        // Fedora 45 packages binaryen 130, Arch 134.
        Platform::Dnf => "sudo dnf install binaryen".to_string(),
        Platform::Pacman => "sudo pacman -S binaryen".to_string(),
        _ => format!(
            "a release from https://github.com/WebAssembly/binaryen/releases (version \
             {MIN_BINARYEN_VERSION} or newer; the Debian and Ubuntu packages are older), e.g. \
             tar xzf binaryen-version_131-x86_64-linux.tar.gz -C /usr/local --strip-components=1"
        ),
    };
    let name = format!("wasm-opt (binaryen >= {MIN_BINARYEN_VERSION})");
    let Some(output) = version_of("wasm-opt", &["--version"]) else {
        return installed(&name, true, None, fix);
    };
    match binaryen_version(&output) {
        Some(version) if version < MIN_BINARYEN_VERSION => Check {
            name,
            required: true,
            status: Status::Old,
            detail: format!(
                "{output}: it rejects --llvm-memory-copy-fill-lowering, which the build passes"
            ),
            fix,
        },
        _ => installed(&name, true, Some(output), fix),
    }
}

fn check_wasm_strip(platform: Platform) -> Check {
    installed(
        "wasm-strip (wabt)",
        true,
        version_of("wasm-strip", &["--version"]),
        platform.install("wabt", "wabt", "wabt", "wabt"),
    )
}

/// `v20.19.0` -> `(20, 19)`.
fn node_version(output: &str) -> Option<(u64, u64)> {
    let mut parts = output.trim().trim_start_matches('v').split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

fn check_node() -> Check {
    let (major, minor) = MIN_NODE_VERSION;
    let name = format!("Node.js >= {major}.{minor} (web app)");
    let fix = "https://nodejs.org (or the system package manager, if it has a new enough one)"
        .to_string();
    let Some(output) = version_of("node", &["--version"]) else {
        return installed(&name, false, None, fix);
    };
    match node_version(&output) {
        Some(version) if version < MIN_NODE_VERSION => Check {
            name,
            required: false,
            status: Status::Old,
            detail: output,
            fix,
        },
        _ => installed(&name, false, Some(output), fix),
    }
}

fn check_wasm_pack() -> Check {
    installed(
        "wasm-pack (generate-client)",
        false,
        version_of("wasm-pack", &["--version"]),
        "cargo install wasm-pack".to_string(),
    )
}

fn check_docker() -> Check {
    installed(
        "Docker (local network, NCTL)",
        false,
        version_of("docker", &["--version"]),
        "https://docs.docker.com/get-docker/ (on WSL: Docker Desktop with WSL integration)"
            .to_string(),
    )
}

/// The nearest directory from `dir` up with an `Odra.toml`.
fn find_project_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|dir| dir.join("Odra.toml").is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_binaryen_version() {
        assert_eq!(
            binaryen_version("wasm-opt version 121 (version_121)"),
            Some(121)
        );
        assert_eq!(binaryen_version("wasm-opt version 108"), Some(108));
        assert_eq!(binaryen_version("wasm-opt"), None);
    }

    #[test]
    fn reads_the_node_version() {
        assert_eq!(node_version("v20.19.0"), Some((20, 19)));
        assert!(node_version("v18.20.4").unwrap() < MIN_NODE_VERSION);
        assert!(node_version("v22.1.0").unwrap() >= MIN_NODE_VERSION);
        assert_eq!(node_version("node"), None);
    }

    #[test]
    fn reads_the_pinned_channel() {
        assert_eq!(
            toolchain_channel(
                "[toolchain]\nchannel = \"nightly-2026-01-01\"\ncomponents = [\"rust-analyzer\"]\n"
            ),
            Some("nightly-2026-01-01".to_string())
        );
        let root = std::env::temp_dir().join(format!("cargo-odra-doctor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // The legacy file with only the channel.
        fs::write(root.join("rust-toolchain"), "nightly-2024-07-31\n").unwrap();
        assert_eq!(
            pinned_toolchain(&root),
            Some("nightly-2024-07-31".to_string())
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn matches_a_channel_with_its_host_triple() {
        assert!(is_channel(
            "nightly-2026-01-01-x86_64-unknown-linux-gnu",
            "nightly-2026-01-01"
        ));
        assert!(is_channel("stable", "stable"));
        assert!(!is_channel(
            "nightly-2026-01-011-x86_64-unknown-linux-gnu",
            "nightly-2026-01-01"
        ));
    }

    #[test]
    fn picks_the_package_manager() {
        assert_eq!(
            Platform::from_os_release("ID=ubuntu\nID_LIKE=debian\n"),
            Platform::Apt
        );
        assert_eq!(
            Platform::from_os_release("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Platform::Apt
        );
        assert_eq!(Platform::from_os_release("ID=fedora\n"), Platform::Dnf);
        assert_eq!(Platform::from_os_release("ID=arch\n"), Platform::Pacman);
        assert_eq!(
            Platform::from_os_release("ID=manjaro\nID_LIKE=arch\n"),
            Platform::Pacman
        );
        assert_eq!(
            Platform::from_os_release("ID=alpine\n"),
            Platform::OtherLinux
        );
        assert_eq!(
            Platform::Apt.install("wabt", "wabt", "wabt", "wabt"),
            "sudo apt install wabt"
        );
        assert_eq!(
            Platform::Pacman.install("wabt", "wabt", "wabt", "wabt"),
            "sudo pacman -S wabt"
        );
    }
}
