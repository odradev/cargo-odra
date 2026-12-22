//! Constants used by cargo odra

/// Casper backend name.
pub const ODRA_CASPER_BACKEND: &str = "casper";

/// Odra backend env key
pub const ODRA_BACKEND_ENV_KEY: &str = "ODRA_BACKEND";

/// Odra module env key
pub const ODRA_MODULE_ENV_KEY: &str = "ODRA_MODULE";

/// Prefix of the variable naming the module of one crate: `ODRA_MODULE__odra_modules=Erc20`.
pub const ODRA_CRATE_MODULE_ENV_PREFIX: &str = "ODRA_MODULE__";

/// Tells `odra-build` to read the module from the per-crate variable.
pub const ODRA_BUILD_PROTOCOL_ENV_KEY: &str = "ODRA_BUILD_PROTOCOL";

/// The `ODRA_BUILD_PROTOCOL` value of a build with a per-crate module variable.
pub const ODRA_BUILD_PROTOCOL: &str = "2";

/// The `ODRA_BUILD_PROTOCOL` value of a split build (Odra 3, odradev/odra#953): the per-crate
/// variable lists every contract of the crate, built at once.
pub const ODRA_SPLIT_BUILD_PROTOCOL: &str = "3";

/// The capacity in bytes of the schema buffer of a split build.
pub const ODRA_SCHEMA_CAPACITY_ENV_KEY: &str = "ODRA_SCHEMA_CAPACITY";

/// Template repository path.
pub const ODRA_TEMPLATE_GH_REPO: &str = "https://github.com/odradev/odra.git";

/// Template raw repository path.
pub const ODRA_TEMPLATE_GH_RAW_REPO: &str = "https://raw.githubusercontent.com/odradev/odra";

/// The crates.io sparse index entry of the `odra` crate: one JSON line per published version.
/// A static file behind a CDN, with no token and no rate limit. The primary way to learn the
/// latest version: a GitHub release can come days after the crates are published.
pub const ODRA_CRATES_IO_INDEX: &str = "https://index.crates.io/od/ra/odra";

/// Redirects to the tag page of the latest Odra release. Unlike the REST API below it is
/// not rate limited, so it is the fallback when crates.io cannot be reached.
pub const ODRA_LATEST_RELEASE_URL: &str = "https://github.com/odradev/odra/releases/latest";

/// REST API endpoint for the latest Odra release. Unauthenticated calls share a limit of
/// 60 requests per hour per IP, which CI runners exhaust routinely; only a fallback.
pub const ODRA_GITHUB_API_DATA: &str = "https://api.github.com/repos/odradev/odra/releases/latest";

/// Default template name.
pub const ODRA_TEMPLATE_DEFAULT_TEMPLATE: &str = "full";

/// Module template.
pub const MODULE_TEMPLATE: &str = "flipper";

/// Module register snippet.
pub const MODULE_REGISTER: &str = "module_register";

/// Path of templates.json file in Odra repository.
pub const TEMPLATES_JSON_PATH: &str = "templates/templates.json";
