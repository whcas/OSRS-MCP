//! Dependency rules between workspace crates, as stated in ARCHITECTURE.md.
//!
//! The rules are a pure function over plain packages, so the made-up
//! workspaces below can exercise each one. `real_workspace_follows_the_rules`
//! runs them on this repository's manifests, read through `cargo metadata`.

use std::path::Path;
use std::process::Command;

use serde::Deserialize;

/// Architectural layer of a workspace crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Library,
    ToolContract,
    Tool,
    Server,
    Application,
    Testkit,
}

impl Layer {
    const fn label(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::ToolContract => "tool contract",
            Self::Tool => "tool",
            Self::Server => "server",
            Self::Application => "application",
            Self::Testkit => "testkit",
        }
    }
}

/// The layer of every workspace crate. Keep one crate per line, sorted by name.
/// A crate missing from this table, a line naming no crate, and a crate listed
/// twice all fail the test.
const LAYERS: &[(&str, Layer)] = &[
    ("account-tools", Layer::Tool),
    ("character-data", Layer::Library),
    ("combat-achievements", Layer::Library),
    ("mcp-tool-contract", Layer::ToolContract),
    ("mcp-tool-contract-testkit", Layer::Testkit),
    ("osrs-mcp", Layer::Application),
    ("osrs-types", Layer::Library),
    ("profit", Layer::Library),
    ("profit-tools", Layer::Tool),
    ("versioned-sqlite", Layer::Library),
];

const TESTKIT_RULE: &str = "testkits are development dependencies only";
const DEV_RULE: &str =
    "development dependencies must not reach the application, the server or a tool crate";
const OWN_TESTKIT_RULE: &str = "the tool contract must not depend on its own testkit";
const RMCP_RULE: &str = "libraries must not depend on rmcp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DependencyKind {
    Normal,
    Build,
    Dev,
}

impl DependencyKind {
    const fn section(self) -> &'static str {
        match self {
            Self::Normal => "dependencies",
            Self::Build => "build-dependencies",
            Self::Dev => "dev-dependencies",
        }
    }
}

#[derive(Debug)]
struct Dependency {
    name: String,
    kind: DependencyKind,
}

#[derive(Debug)]
struct Package {
    name: String,
    dependencies: Vec<Dependency>,
}

/// Returns one message per broken rule. An empty list means the packages follow
/// every rule. Messages name the crates involved and the rule.
fn violations(packages: &[Package], layers: &[(&str, Layer)]) -> Vec<String> {
    let mut found = layer_table_violations(packages, layers);
    for package in packages {
        found.extend(package_violations(package, layers));
    }
    found
}

fn layer_table_violations(packages: &[Package], layers: &[(&str, Layer)]) -> Vec<String> {
    let mut found = Vec::new();
    for package in packages {
        match layers
            .iter()
            .filter(|(name, _)| *name == package.name)
            .count()
        {
            0 => found.push(format!(
                "`{}` has no layer: add it to LAYERS in tests/workspace_boundaries.rs",
                package.name
            )),
            1 => {}
            _ => found.push(format!(
                "`{}` is listed more than once in LAYERS",
                package.name
            )),
        }
    }
    for (name, _) in layers {
        if !packages.iter().any(|package| package.name == *name) {
            found.push(format!(
                "`{name}` is in LAYERS but is not a workspace crate"
            ));
        }
    }
    found
}

fn package_violations(package: &Package, layers: &[(&str, Layer)]) -> Vec<String> {
    // A crate without a layer is already reported by `layer_table_violations`.
    let Some(from) = layer_of(layers, &package.name) else {
        return Vec::new();
    };
    package
        .dependencies
        .iter()
        .filter_map(|dependency| dependency_violation(&package.name, from, dependency, layers))
        .collect()
}

fn dependency_violation(
    from_name: &str,
    from: Layer,
    dependency: &Dependency,
    layers: &[(&str, Layer)],
) -> Option<String> {
    let Some(to) = layer_of(layers, &dependency.name) else {
        return external_violation(from_name, from, dependency);
    };
    let rule = breached_rule(dependency.kind, from, to)?;
    Some(format!(
        "`{from_name}` ({}) must not depend on `{}` ({}) in [{}]: {rule}",
        from.label(),
        dependency.name,
        to.label(),
        dependency.kind.section(),
    ))
}

/// Only rmcp is checked among external crates: the libraries must not depend on
/// the MCP SDK, even in their tests.
fn external_violation(from_name: &str, from: Layer, dependency: &Dependency) -> Option<String> {
    if from != Layer::Library || dependency.name != "rmcp" {
        return None;
    }
    Some(format!(
        "`{from_name}` ({}) must not depend on `{}` in [{}]: {RMCP_RULE}",
        from.label(),
        dependency.name,
        dependency.kind.section(),
    ))
}

fn breached_rule(kind: DependencyKind, from: Layer, to: Layer) -> Option<&'static str> {
    match kind {
        DependencyKind::Dev => dev_breach(from, to),
        DependencyKind::Normal | DependencyKind::Build => normal_breach(from, to),
    }
}

fn normal_breach(from: Layer, to: Layer) -> Option<&'static str> {
    if to == Layer::Testkit {
        return Some(TESTKIT_RULE);
    }
    if may_depend_normally(from, to) {
        None
    } else {
        Some(layer_rule(from))
    }
}

fn may_depend_normally(from: Layer, to: Layer) -> bool {
    match from {
        Layer::Library => to == Layer::Library,
        Layer::ToolContract => false,
        Layer::Tool | Layer::Server => matches!(to, Layer::Library | Layer::ToolContract),
        Layer::Testkit => to == Layer::ToolContract,
        Layer::Application => matches!(
            to,
            Layer::Library | Layer::ToolContract | Layer::Tool | Layer::Server
        ),
    }
}

fn layer_rule(from: Layer) -> &'static str {
    match from {
        Layer::Library => "libraries depend only on libraries",
        Layer::ToolContract => "the tool contract depends on no workspace crate",
        Layer::Tool => "tools depend only on libraries and the tool contract",
        Layer::Server => "the server depends only on libraries and the tool contract",
        Layer::Testkit => "testkits depend only on the tool contract",
        Layer::Application => {
            "the application depends only on libraries, the tool contract, tools and the server"
        }
    }
}

fn dev_breach(from: Layer, to: Layer) -> Option<&'static str> {
    match to {
        Layer::Application => Some(DEV_RULE),
        Layer::Tool | Layer::Server if from != Layer::Application => Some(DEV_RULE),
        Layer::Testkit if from == Layer::ToolContract => Some(OWN_TESTKIT_RULE),
        _ => None,
    }
}

fn layer_of(layers: &[(&str, Layer)], name: &str) -> Option<Layer> {
    layers
        .iter()
        .find(|(layer_name, _)| *layer_name == name)
        .map(|(_, layer)| *layer)
}

fn workspace_packages() -> Vec<Package> {
    let cargo = std::env::var_os("CARGO").expect("cargo sets CARGO when it runs tests");
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
            "--offline",
            "--manifest-path",
        ])
        .arg(manifest)
        .output()
        .expect("cargo metadata should start");
    assert!(
        output.status.success(),
        "cargo metadata failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    parse_metadata(&output.stdout)
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
}

#[derive(Deserialize)]
struct MetadataPackage {
    name: String,
    dependencies: Vec<MetadataDependency>,
}

/// `name` is the package name even when the dependency is renamed. Target-specific
/// dependencies are listed too, so they are checked like the others.
#[derive(Deserialize)]
struct MetadataDependency {
    name: String,
    kind: Option<String>,
}

fn parse_metadata(json: &[u8]) -> Vec<Package> {
    let metadata: Metadata =
        serde_json::from_slice(json).expect("cargo metadata should print JSON");
    metadata
        .packages
        .into_iter()
        .map(|package| Package {
            name: package.name,
            dependencies: package
                .dependencies
                .into_iter()
                .map(|dependency| Dependency {
                    name: dependency.name,
                    kind: dependency_kind(dependency.kind.as_deref()),
                })
                .collect(),
        })
        .collect()
}

fn dependency_kind(kind: Option<&str>) -> DependencyKind {
    match kind {
        None => DependencyKind::Normal,
        Some("build") => DependencyKind::Build,
        Some("dev") => DependencyKind::Dev,
        Some(other) => panic!("unknown dependency kind `{other}`"),
    }
}

#[test]
fn real_workspace_follows_the_dependency_rules() {
    let found = violations(&workspace_packages(), LAYERS);

    assert!(
        found.is_empty(),
        "dependency rules broken:\n{}",
        found.join("\n")
    );
}

#[test]
fn metadata_keeps_package_names_and_dependency_kinds() {
    let json = r#"{"packages":[{"name":"profit","dependencies":[
        {"name":"rmcp","rename":"sdk","kind":null,"target":"cfg(windows)"},
        {"name":"cc","rename":null,"kind":"build","target":null},
        {"name":"profit-tools","rename":null,"kind":"dev","target":null}]}]}"#;

    let packages = parse_metadata(json.as_bytes());

    let [package] = packages.as_slice() else {
        panic!("expected one package: {packages:?}");
    };
    let kinds: Vec<_> = package
        .dependencies
        .iter()
        .map(|dependency| (dependency.name.as_str(), dependency.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("rmcp", DependencyKind::Normal),
            ("cc", DependencyKind::Build),
            ("profit-tools", DependencyKind::Dev),
        ]
    );
}

fn package(name: &str, dependencies: &[(&str, DependencyKind)]) -> Package {
    Package {
        name: name.to_owned(),
        dependencies: dependencies
            .iter()
            .map(|(name, kind)| Dependency {
                name: (*name).to_owned(),
                kind: *kind,
            })
            .collect(),
    }
}

/// Asserts that exactly one violation is reported and that its message contains
/// every string in `expected`: the crate names and the rule.
fn assert_one_violation(packages: &[Package], layers: &[(&str, Layer)], expected: &[&str]) {
    let found = violations(packages, layers);
    let [message] = found.as_slice() else {
        panic!("expected exactly one violation, found: {found:#?}");
    };
    for text in expected {
        assert!(message.contains(text), "`{text}` missing from: {message}");
    }
}

#[test]
fn library_must_not_depend_on_rmcp_in_any_section() {
    let layers = [("profit", Layer::Library)];
    for kind in [
        DependencyKind::Normal,
        DependencyKind::Build,
        DependencyKind::Dev,
    ] {
        let packages = [package("profit", &[("rmcp", kind)])];

        assert_one_violation(
            &packages,
            &layers,
            &["profit", "rmcp", "libraries must not depend on rmcp"],
        );
    }
}

/// Every pair of layers, written out so that loosening any rule fails here.
/// Each row is a dependent and each column what it depends on, in the order of
/// `ORDER`: `x` is allowed and `.` is not.
#[test]
fn every_pair_of_layers_is_allowed_or_refused_as_stated() {
    const ORDER: [Layer; 6] = [
        Layer::Library,
        Layer::ToolContract,
        Layer::Tool,
        Layer::Server,
        Layer::Application,
        Layer::Testkit,
    ];
    const NORMAL: [&str; 6] = ["x.....", "......", "xx....", "xx....", "xxxx..", ".x...."];
    const DEV: [&str; 6] = ["xx...x", "xx....", "xx...x", "xx...x", "xxxx.x", "xx...x"];

    for (kind, grid) in [
        (DependencyKind::Normal, NORMAL),
        (DependencyKind::Build, NORMAL),
        (DependencyKind::Dev, DEV),
    ] {
        for (from, row) in ORDER.into_iter().zip(grid) {
            for (to, cell) in ORDER.into_iter().zip(row.chars()) {
                let layers = [("dependent", from), ("dependency", to)];
                let packages = [
                    package("dependent", &[("dependency", kind)]),
                    package("dependency", &[]),
                ];

                let found = violations(&packages, &layers);

                let allowed = cell == 'x';
                assert_eq!(
                    found.is_empty(),
                    allowed,
                    "{kind:?} {from:?} -> {to:?}: {found:?}"
                );
            }
        }
    }
}

#[test]
fn tool_must_not_depend_on_another_tool() {
    let layers = [("profit-tools", Layer::Tool), ("market-tools", Layer::Tool)];
    let packages = [
        package("profit-tools", &[("market-tools", DependencyKind::Normal)]),
        package("market-tools", &[]),
    ];

    assert_one_violation(
        &packages,
        &layers,
        &[
            "profit-tools",
            "market-tools",
            "tools depend only on libraries and the tool contract",
        ],
    );
}

#[test]
fn server_must_not_depend_on_a_tool() {
    let layers = [("mcp-server", Layer::Server), ("profit-tools", Layer::Tool)];
    let packages = [
        package("mcp-server", &[("profit-tools", DependencyKind::Normal)]),
        package("profit-tools", &[]),
    ];

    assert_one_violation(
        &packages,
        &layers,
        &[
            "mcp-server",
            "profit-tools",
            "the server depends only on libraries and the tool contract",
        ],
    );
}

#[test]
fn tool_contract_must_not_depend_on_a_workspace_crate() {
    let layers = [
        ("mcp-tool-contract", Layer::ToolContract),
        ("osrs-types", Layer::Library),
    ];
    let packages = [
        package(
            "mcp-tool-contract",
            &[("osrs-types", DependencyKind::Normal)],
        ),
        package("osrs-types", &[]),
    ];

    assert_one_violation(
        &packages,
        &layers,
        &[
            "mcp-tool-contract",
            "osrs-types",
            "the tool contract depends on no workspace crate",
        ],
    );
}

#[test]
fn testkit_must_be_a_development_dependency() {
    let layers = [
        ("osrs-mcp", Layer::Application),
        ("mcp-tool-contract-testkit", Layer::Testkit),
    ];
    let packages = [
        package(
            "osrs-mcp",
            &[("mcp-tool-contract-testkit", DependencyKind::Normal)],
        ),
        package("mcp-tool-contract-testkit", &[]),
    ];

    assert_one_violation(
        &packages,
        &layers,
        &["osrs-mcp", "mcp-tool-contract-testkit", TESTKIT_RULE],
    );
}

#[test]
fn development_dependency_must_not_reach_another_tool() {
    let layers = [("profit-tools", Layer::Tool), ("market-tools", Layer::Tool)];
    let packages = [
        package("profit-tools", &[("market-tools", DependencyKind::Dev)]),
        package("market-tools", &[]),
    ];

    assert_one_violation(
        &packages,
        &layers,
        &["profit-tools", "market-tools", DEV_RULE],
    );
}

#[test]
fn unlisted_workspace_crate_is_a_violation() {
    let layers = [("profit", Layer::Library)];
    let packages = [package("profit", &[]), package("new-crate", &[])];

    assert_one_violation(&packages, &layers, &["new-crate", "has no layer", "LAYERS"]);
}

#[test]
fn layer_entry_without_a_crate_is_a_violation() {
    let layers = [
        ("profit", Layer::Library),
        ("removed-crate", Layer::Library),
    ];
    let packages = [package("profit", &[])];

    assert_one_violation(
        &packages,
        &layers,
        &["removed-crate", "is in LAYERS but is not a workspace crate"],
    );
}

#[test]
fn crate_listed_twice_is_a_violation() {
    let layers = [("profit", Layer::Library), ("profit", Layer::Library)];
    let packages = [package("profit", &[])];

    assert_one_violation(&packages, &layers, &["profit", "listed more than once"]);
}

#[test]
fn allowed_dependencies_pass() {
    let layers = [
        ("osrs-mcp", Layer::Application),
        ("mcp-server", Layer::Server),
        ("profit-tools", Layer::Tool),
        ("mcp-tool-contract", Layer::ToolContract),
        ("mcp-tool-contract-testkit", Layer::Testkit),
        ("osrs-types", Layer::Library),
        ("profit", Layer::Library),
    ];
    let packages = [
        package(
            "osrs-mcp",
            &[
                ("mcp-server", DependencyKind::Normal),
                ("profit-tools", DependencyKind::Normal),
                ("osrs-types", DependencyKind::Normal),
                ("mcp-tool-contract", DependencyKind::Normal),
                ("mcp-tool-contract-testkit", DependencyKind::Dev),
            ],
        ),
        package(
            "mcp-server",
            &[
                ("mcp-tool-contract", DependencyKind::Normal),
                ("osrs-types", DependencyKind::Normal),
            ],
        ),
        package(
            "profit-tools",
            &[
                ("mcp-tool-contract", DependencyKind::Normal),
                ("profit", DependencyKind::Normal),
                ("osrs-types", DependencyKind::Normal),
                ("mcp-tool-contract-testkit", DependencyKind::Dev),
            ],
        ),
        package(
            "mcp-tool-contract",
            &[
                ("rmcp", DependencyKind::Normal),
                ("rmcp", DependencyKind::Dev),
            ],
        ),
        package(
            "mcp-tool-contract-testkit",
            &[("mcp-tool-contract", DependencyKind::Normal)],
        ),
        package(
            "profit",
            &[
                ("osrs-types", DependencyKind::Normal),
                ("serde", DependencyKind::Normal),
            ],
        ),
        package("osrs-types", &[("thiserror", DependencyKind::Normal)]),
    ];

    assert_eq!(violations(&packages, &layers), Vec::<String>::new());
}
