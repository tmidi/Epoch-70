//! Which crates may depend on which, checked on the resolved dependency graph.
//! Needs no local services.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::process::Command;

use serde_json::Value;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

/// The string at `value`.
fn text(value: &Value) -> TestResult<&str> {
    Ok(value.as_str().ok_or("expected a string")?)
}

/// The array at `value`.
fn list(value: &Value) -> TestResult<&[Value]> {
    Ok(value.as_array().ok_or("expected an array")?)
}

/// What `cargo metadata` says about the workspace and everything it depends on.
fn metadata() -> TestResult<Value> {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--locked", "--format-version", "1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo metadata failed: {stderr}").into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// The names of every package `root` depends on, directly or not, leaving out
/// development dependencies.
fn dependencies_of(root: &str) -> TestResult<BTreeSet<String>> {
    let metadata = metadata()?;
    let mut names = BTreeMap::new();
    for package in list(&metadata["packages"])? {
        names.insert(text(&package["id"])?, text(&package["name"])?);
    }
    let mut nodes = BTreeMap::new();
    for node in list(&metadata["resolve"]["nodes"])? {
        nodes.insert(text(&node["id"])?, node);
    }

    let (root_id, _) = names
        .iter()
        .find(|(_, name)| **name == root)
        .ok_or_else(|| format!("no package is named {root}"))?;
    let mut seen = BTreeSet::new();
    let mut pending = vec![*root_id];
    while let Some(id) = pending.pop() {
        let node = nodes.get(id).ok_or("a package has no node")?;
        for dependency in list(&node["deps"])? {
            let shipped = list(&dependency["dep_kinds"])?
                .iter()
                .any(|kind| kind["kind"].as_str() != Some("dev"));
            let id = text(&dependency["pkg"])?;
            if shipped && seen.insert(id) {
                pending.push(id);
            }
        }
    }
    seen.into_iter()
        .map(|id| {
            let name = names.get(id).ok_or("a dependency has no package")?;
            Ok((*name).to_owned())
        })
        .collect()
}

#[test]
fn the_api_cannot_sign() -> TestResult {
    let dependencies = dependencies_of("patchfleet-api")?;
    // The walk reaches indirect dependencies, so finding nothing means something.
    assert!(dependencies.contains("axum") && dependencies.contains("hyper"));
    for forbidden in ["patchfleet-signer", "aws-sdk-kms"] {
        assert!(
            !dependencies.contains(forbidden),
            "patchfleet-api depends on {forbidden}"
        );
    }
    Ok(())
}

#[test]
fn protocol_has_no_server_dependencies() -> TestResult {
    let dependencies = dependencies_of("patchfleet-protocol")?;
    assert!(dependencies.contains("p256") && dependencies.contains("ecdsa"));
    let forbidden: Vec<_> = dependencies
        .iter()
        .filter(|name| {
            ["patchfleet-appenv", "sqlx", "axum", "aws-config"].contains(&name.as_str())
                || name.starts_with("aws-sdk-")
        })
        .collect();
    assert!(
        forbidden.is_empty(),
        "patchfleet-protocol depends on {forbidden:?}"
    );
    Ok(())
}

/// The agent runs on customers' machines: nothing of the server is in it.
#[test]
fn the_agent_has_no_server_dependencies() -> TestResult {
    let dependencies = dependencies_of("patchfleet-agent")?;
    assert!(dependencies.contains("reqwest") && dependencies.contains("rustls"));
    // The TLS provider: cryptography, not a client of AWS.
    let provider = ["aws-lc-rs", "aws-lc-sys"];
    let forbidden: Vec<_> = dependencies
        .iter()
        .filter(|name| {
            [
                "sqlx",
                "axum",
                "patchfleet-db",
                "patchfleet-api",
                "patchfleet-appenv",
                "patchfleet-signer",
            ]
            .contains(&name.as_str())
                || (name.starts_with("aws-") && !provider.contains(&name.as_str()))
        })
        .collect();
    assert!(
        forbidden.is_empty(),
        "patchfleet-agent depends on {forbidden:?}"
    );
    Ok(())
}

/// Whatever builds an AWS configuration of its own goes around the guard of
/// `appenv`. The tests of a crate may depend on `aws-config`; none does.
#[test]
fn only_appenv_depends_on_aws_config() -> TestResult {
    let metadata = metadata()?;
    let members = list(&metadata["workspace_members"])?;
    let mut dependents = Vec::new();
    for package in list(&metadata["packages"])? {
        if !members.contains(&package["id"]) {
            continue;
        }
        for dependency in list(&package["dependencies"])? {
            if text(&dependency["name"])? == "aws-config"
                && dependency["kind"].as_str() != Some("dev")
            {
                dependents.push(text(&package["name"])?);
            }
        }
    }
    assert_eq!(dependents, ["patchfleet-appenv"]);
    Ok(())
}
