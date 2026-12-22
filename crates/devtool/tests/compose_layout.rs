//! The resolved Compose file keeps the network and isolation rules, and
//! `dev/compose-env.sh` takes its settings from `dev/local.env` only.
//!
//! Needs Docker with the Compose plugin, but no running container.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const SERVICES: [&str; 3] = ["api", "worker", "signer"];

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read(path: &str) -> String {
    std::fs::read_to_string(workspace().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn home() -> String {
    std::env::var("HOME").unwrap()
}

/// A command that sees nothing of the calling environment but `PATH` and `HOME`.
fn clean(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(workspace())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home());
    command
}

fn stdout_of(output: Output) -> String {
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// `docker compose config` of every profile, with `vars` added.
fn resolved(vars: &[(&str, &str)]) -> Value {
    let output = clean("docker")
        .args(["compose", "-f"])
        .arg(workspace().join("dev/compose.yaml"))
        .args(["--profile", "*", "config", "--format", "json"])
        .env("HOST_UID", "1000")
        .env("HOST_GID", "1000")
        .envs(vars.iter().copied())
        .output()
        .unwrap();
    serde_json::from_str(&stdout_of(output)).unwrap()
}

fn services(config: &Value) -> &serde_json::Map<String, Value> {
    config["services"].as_object().unwrap()
}

fn service<'a>(config: &'a Value, name: &str) -> &'a Value {
    services(config)
        .get(name)
        .unwrap_or_else(|| panic!("no service {name}"))
}

/// Container port and host address of every published port. A port without a
/// `host_ip` is published on every interface, so it appears with an empty one.
fn published(config: &Value) -> Vec<(u64, String)> {
    services(config)
        .values()
        .filter_map(|service| service["ports"].as_array())
        .flatten()
        .map(|port| {
            (
                port["target"].as_u64().unwrap(),
                port["host_ip"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect()
}

fn addresses_of(ports: &[(u64, String)], target: u64) -> Vec<&str> {
    ports
        .iter()
        .filter(|(port, _)| *port == target)
        .map(|(_, address)| address.as_str())
        .collect()
}

#[test]
fn only_the_api_and_web_ports_follow_publish_addr() {
    for publish in ["0.0.0.0", "192.0.2.7"] {
        let ports = published(&resolved(&[("PUBLISH_ADDR", publish)]));
        assert_eq!(addresses_of(&ports, 3000), [publish]);
        for (target, address) in &ports {
            let expected = if [3000, 5173].contains(target) {
                publish
            } else {
                "127.0.0.1"
            };
            assert_eq!(address, expected, "container port {target}");
        }
    }
}

#[test]
fn publish_addr_defaults_to_every_interface() {
    let ports = published(&resolved(&[]));
    assert_eq!(addresses_of(&ports, 3000), ["0.0.0.0"]);
}

#[test]
fn a_loopback_publish_addr_keeps_every_port_on_loopback() {
    let ports = published(&resolved(&[("PUBLISH_ADDR", "127.0.0.1")]));
    assert_eq!(addresses_of(&ports, 3000), ["127.0.0.1"]);
    for (target, address) in &ports {
        assert_eq!(address, "127.0.0.1", "container port {target}");
    }
}

#[test]
fn postgres_and_the_emulator_stay_on_loopback() {
    let ports = published(&resolved(&[("PUBLISH_ADDR", "0.0.0.0")]));
    assert_eq!(addresses_of(&ports, 5432), ["127.0.0.1"]);
    assert_eq!(addresses_of(&ports, 9297), ["127.0.0.1"]);
}

#[test]
fn the_emulator_sends_no_telemetry() {
    let config = resolved(&[]);
    let command = service(&config, "emulator")["command"].as_array().unwrap();
    assert!(
        command
            .windows(2)
            .any(|pair| pair[0] == "--telemetry" && pair[1] == "off"),
        "{command:?}"
    );
}

#[test]
fn services_reach_the_emulator_over_its_own_loopback() {
    let config = resolved(&[]);
    for name in SERVICES {
        let service = service(&config, name);
        assert_eq!(service["network_mode"], "service:emulator", "{name}");
        assert!(service.get("ports").is_none(), "{name}");
        assert_eq!(service["environment"]["APP_ENV"], "local", "{name}");
        assert_eq!(
            service["environment"]["AWS_ENDPOINT_URL"], "https://127.0.0.1:9297",
            "{name}"
        );
    }
}

/// What `. dev/emulator.env` exports.
fn emulator_env() -> BTreeMap<String, String> {
    let output = clean("bash")
        .args(["-c", "set -eu; . dev/emulator.env; env -0"])
        .output()
        .unwrap();
    stdout_of(output)
        .split_terminator('\0')
        .filter_map(|pair| pair.split_once('='))
        // Set by the test or by bash itself.
        .filter(|(name, _)| !["PATH", "HOME", "PWD", "SHLVL", "_"].contains(name))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

#[test]
fn service_environment_matches_emulator_env() {
    let expected = emulator_env();
    assert!(expected.contains_key("AWS_ENDPOINT_URL"), "{expected:?}");
    // What the calling shell holds must not reach the services.
    let config = resolved(&[
        ("AWS_ENDPOINT_URL", "https://sqs.us-east-1.amazonaws.com"),
        ("AWS_REGION", "eu-west-1"),
        ("APP_ENV", "production"),
    ]);
    for name in SERVICES {
        let environment = &service(&config, name)["environment"];
        // Nothing beyond these: above all no AWS credentials.
        let mut names: Vec<&str> = expected.keys().map(String::as_str).collect();
        if name == "api" {
            names.push("API_BIND");
        }
        names.sort_unstable();
        let mut set: Vec<&str> = environment
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        set.sort_unstable();
        assert_eq!(set, names, "{name}");
        for (variable, value) in &expected {
            assert_eq!(
                environment[variable].as_str(),
                Some(value.as_str()),
                "{name}: {variable}"
            );
        }
    }
}

#[test]
fn services_are_isolated_from_the_host() {
    let config = resolved(&[]);
    let emulator_home = format!("{}/.aws/emulator", home());
    for name in SERVICES {
        let service = service(&config, name);
        let volumes = service["volumes"].as_array().unwrap();
        assert_eq!(volumes.len(), 1, "{name}");
        assert_eq!(volumes[0]["type"], "bind", "{name}");
        assert_eq!(volumes[0]["source"], emulator_home.as_str(), "{name}");
        assert_eq!(volumes[0]["target"], emulator_home.as_str(), "{name}");
        assert_eq!(volumes[0]["read_only"], true, "{name}");
        assert_eq!(service["user"], "1000:1000", "{name}");
        assert_eq!(service["read_only"], true, "{name}");
        assert_eq!(service["cap_drop"], serde_json::json!(["ALL"]), "{name}");
        assert_eq!(
            service["security_opt"],
            serde_json::json!(["no-new-privileges:true"]),
            "{name}"
        );
    }
    for (name, service) in services(&config) {
        assert_ne!(service["network_mode"], "host", "{name}");
        assert_ne!(service["privileged"], true, "{name}");
        for key in ["pid", "ipc", "cap_add", "devices"] {
            assert!(service.get(key).is_none(), "{name}: {key}");
        }
        for volume in service["volumes"].as_array().into_iter().flatten() {
            assert!(
                !volume.to_string().contains("docker.sock"),
                "{name}: {volume}"
            );
        }
    }
}

#[test]
fn the_service_image_uses_the_pinned_toolchain() {
    let toolchain = read("rust-toolchain.toml");
    let channel = toolchain
        .lines()
        .find_map(|line| line.strip_prefix("channel = "))
        .unwrap()
        .trim_matches('"');
    let dockerfile = read("dev/services/Dockerfile");
    let from = format!("FROM rust:{channel}-");
    assert!(
        dockerfile.lines().any(|line| line.starts_with(&from)),
        "no line starting with {from}"
    );
}

#[test]
fn build_contexts_exclude_secrets() {
    let ignored = read(".dockerignore");
    for line in ["dev/local.env", "**/.env*", "target/", ".git/"] {
        assert!(ignored.lines().any(|l| l == line), "missing {line}");
    }
}

/// Sources `dev/compose-env.sh` with `local_env` as the contents of local.env,
/// then prints the settings. `name` keeps the tests' files apart.
fn source_compose_env(name: &str, local_env: &str, vars: &[(&str, &str)]) -> Output {
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.local.env"));
    std::fs::write(&file, local_env).unwrap();
    clean("bash")
        .args([
            "-c",
            "set -euo pipefail; . dev/compose-env.sh; \
             bash -c 'echo \"$PUBLISH_ADDR|$STACKPORT_PORT|$POSTGRES_PASSWORD|$HOST_UID|$HOST_GID\"'",
        ])
        .envs(vars.iter().copied())
        .env("PATCHFLEET_LOCAL_ENV", &file)
        .output()
        .unwrap()
}

fn settings(name: &str, local_env: &str, vars: &[(&str, &str)]) -> Vec<String> {
    stdout_of(source_compose_env(name, local_env, vars))
        .trim_end()
        .split('|')
        .map(str::to_owned)
        .collect()
}

fn id(flag: &str) -> String {
    stdout_of(clean("id").arg(flag).output().unwrap())
        .trim_end()
        .to_owned()
}

#[test]
fn a_bad_publish_addr_is_refused() {
    let quoted = [
        "",
        "localhost",
        "0.0.0.0/0",
        "1.2.3",
        "256.0.0.1",
        " 0.0.0.0",
        "::",
        "1.2.3.4.5",
        "010.0.0.1",
    ]
    .map(|value| format!("PUBLISH_ADDR='{value}'\n"));
    // Mistyped lines: they must not mean the default, and sourcing them must not
    // print the shell's own errors.
    let mistyped = [
        "PUBLISH_ADDR= 127.0.0.1\n",
        "PUBLISH_ADDR =127.0.0.1\n",
        "export PUBLISH_ADDR= 127.0.0.1\n",
        "PUBLISH_ADDR=127.0.0.1 0.0.0.0\n",
        "PUBLISH_ADDR\n",
    ]
    .map(str::to_owned);
    for local_env in quoted.iter().chain(&mistyped) {
        let output = source_compose_env("bad", local_env, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "accepted {local_env:?}");
        assert_eq!(stderr.lines().count(), 1, "{local_env:?}: {stderr}");
        assert!(stderr.contains("PUBLISH_ADDR"), "{local_env:?}: {stderr}");
        assert!(output.stdout.is_empty(), "{local_env:?}");
    }
}

#[test]
fn the_calling_shell_cannot_override_local_env() {
    let shell = [
        ("PUBLISH_ADDR", "0.0.0.0"),
        ("STACKPORT_PORT", "1"),
        ("POSTGRES_PASSWORD", "from-the-shell"),
        ("HOST_UID", "0"),
        ("HOST_GID", "0"),
    ];
    let set = settings(
        "override",
        "PUBLISH_ADDR=127.0.0.1\nSTACKPORT_PORT=8090\nPOSTGRES_PASSWORD=from-the-file\n",
        &shell,
    );
    assert_eq!(set[..3], ["127.0.0.1", "8090", "from-the-file"]);
    assert_eq!(set[3..], [id("-u"), id("-g")]);

    let defaults = settings("override-defaults", "", &shell);
    assert_eq!(defaults[..3], ["0.0.0.0", "8080", ""]);
}

#[test]
fn a_missing_publish_addr_means_every_interface() {
    let set = settings("missing", "# PUBLISH_ADDR=127.0.0.1\n", &[]);
    assert_eq!(set[0], "0.0.0.0");
}

#[test]
fn a_quoted_exported_and_commented_line_is_accepted() {
    let set = settings(
        "accepted",
        "export PUBLISH_ADDR=\"127.0.0.1\" # not from the network\nPUBLISH_ADDR_OLD= x\n",
        &[],
    );
    assert_eq!(set[0], "127.0.0.1");
}

#[test]
fn compose_variables_of_the_calling_shell_are_dropped() {
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compose-variables.local.env");
    std::fs::write(&file, "").unwrap();
    let names = [
        "COMPOSE_PROJECT_NAME",
        "COMPOSE_PROFILES",
        "COMPOSE_FILE",
        "COMPOSE_PATH_SEPARATOR",
        "COMPOSE_ENV_FILES",
    ];
    let script = format!(
        "set -euo pipefail; . dev/compose-env.sh; \
         for name in {}; do [ -z \"${{!name+set}}\" ] || echo \"still set: $name\" >&2; done; \
         compose config --format json",
        names.join(" ")
    );
    let output = clean("bash")
        .args(["-c", &script])
        .env("PATCHFLEET_LOCAL_ENV", &file)
        .env("COMPOSE_PROJECT_NAME", "other")
        .env("COMPOSE_PROFILES", "app")
        .env("COMPOSE_FILE", "/nonexistent.yaml")
        .env("COMPOSE_PATH_SEPARATOR", ";")
        .env("COMPOSE_ENV_FILES", "/nonexistent.env")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!stderr.contains("still set"), "{stderr}");
    let config: Value = serde_json::from_str(&stdout_of(output)).unwrap();
    assert_eq!(config["name"], "epoch70");
    // Without the `app` profile, a plain `up` leaves these out.
    for name in SERVICES {
        assert!(!services(&config).contains_key(name), "{name}");
    }
}

#[test]
fn the_web_port_is_published_by_the_web_service() {
    let config = resolved(&[("PUBLISH_ADDR", "192.0.2.7")]);
    let ports: Vec<(u64, &str)> = service(&config, "web")["ports"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|port| {
            (
                port["target"].as_u64().unwrap(),
                port["host_ip"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(ports, [(5173, "192.0.2.7")]);
    // And by no other service.
    assert_eq!(addresses_of(&published(&config), 5173), ["192.0.2.7"]);
}

#[test]
fn the_web_container_gets_no_secrets() {
    let config = resolved(&[("POSTGRES_PASSWORD", "from-the-shell")]);
    let web = service(&config, "web");
    for name in web["environment"].as_object().into_iter().flatten() {
        let name = name.0.as_str();
        assert!(
            !["DATABASE_URL", "POSTGRES_PASSWORD"].contains(&name) && !name.starts_with("AWS_"),
            "{name}"
        );
    }
    assert!(web.get("env_file").is_none(), "env_file");
    assert_ne!(web["network_mode"], "service:emulator");
    let sources = workspace().join("web");
    let volumes = web["volumes"].as_array().unwrap();
    assert!(!volumes.is_empty());
    for volume in volumes {
        assert_eq!(volume["type"], "bind", "{volume}");
        let source = Path::new(volume["source"].as_str().unwrap());
        assert!(source.starts_with(&sources), "{volume}");
        assert_ne!(source, Path::new(&home()), "{volume}");
        assert_eq!(volume["read_only"], true, "{volume}");
    }
    assert_eq!(web["user"], "1000:1000");
    assert_eq!(web["read_only"], true);
    assert_eq!(web["cap_drop"], serde_json::json!(["ALL"]));
    assert_eq!(
        web["security_opt"],
        serde_json::json!(["no-new-privileges:true"])
    );
}

#[test]
fn stackport_sees_only_the_local_emulator() {
    let shell = [(
        "STACKPORT_ENDPOINTS",
        "aws=https://sqs.us-east-1.amazonaws.com",
    )];
    let config = resolved(&shell);
    let stackport = service(&config, "stackport");
    assert_eq!(stackport["profiles"], serde_json::json!(["ui"]));
    assert_eq!(stackport["network_mode"], "service:emulator");
    assert!(stackport.get("ports").is_none());
    assert!(stackport.get("env_file").is_none(), "env_file");

    // Exactly these variables: no other endpoint, no credentials, no proxy.
    let mut expected = emulator_env();
    let extra = [
        ("HOME", home()),
        ("STACKPORT_HOST", "0.0.0.0".to_owned()),
        ("STACKPORT_PORT", "8080".to_owned()),
        ("STACKPORT_DATA_DIR", "/tmp/stackport".to_owned()),
        ("NO_PROXY", "127.0.0.1".to_owned()),
        ("no_proxy", "127.0.0.1".to_owned()),
    ];
    expected.extend(extra.map(|(name, value)| (name.to_owned(), value)));
    let environment: BTreeMap<String, String> = stackport["environment"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(environment, expected);
    assert_eq!(
        environment["AWS_ENDPOINT_URL"], "https://127.0.0.1:9297",
        "the shell must not reach it"
    );

    let emulator_home = format!("{}/.aws/emulator", home());
    let volumes = stackport["volumes"].as_array().unwrap();
    assert_eq!(volumes.len(), 1);
    assert_eq!(volumes[0]["type"], "bind");
    assert_eq!(volumes[0]["source"], emulator_home.as_str());
    assert_eq!(volumes[0]["target"], emulator_home.as_str());
    assert_eq!(volumes[0]["read_only"], true);
    // What StackPort saves is gone with the container.
    assert_eq!(stackport["tmpfs"], serde_json::json!(["/tmp"]));
    assert!(!Path::new(&environment["STACKPORT_DATA_DIR"]).starts_with(&emulator_home));

    assert_eq!(stackport["user"], "1000:1000");
    assert_eq!(stackport["read_only"], true);
    assert_eq!(stackport["cap_drop"], serde_json::json!(["ALL"]));
    assert_eq!(
        stackport["security_opt"],
        serde_json::json!(["no-new-privileges:true"])
    );
}

#[test]
fn stackport_is_published_on_loopback_only() {
    for (port, host_port) in [(None, "8080"), (Some("8090"), "8090")] {
        let mut vars = vec![("PUBLISH_ADDR", "0.0.0.0")];
        vars.extend(port.map(|port| ("STACKPORT_PORT", port)));
        let config = resolved(&vars);
        let ports: Vec<(&str, &str)> = service(&config, "emulator")["ports"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|published| published["target"] == 8080)
            .map(|published| {
                (
                    published["host_ip"].as_str().unwrap_or(""),
                    published["published"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(ports, [("127.0.0.1", host_port)]);
        // And by no other service.
        assert_eq!(addresses_of(&published(&config), 8080), ["127.0.0.1"]);
    }
}

#[test]
fn the_stackport_image_installs_the_pinned_requirements() {
    let dockerfile = read("dev/stackport/Dockerfile");
    assert!(
        dockerfile
            .lines()
            .any(|line| line.starts_with("FROM python:3.12-"))
    );
    assert!(
        dockerfile.contains("pip install --no-cache-dir -r requirements.txt"),
        "{dockerfile}"
    );
}

#[test]
fn a_bad_stackport_port_is_refused() {
    let quoted = [
        "",
        "http",
        "80",
        "1023",
        "65536",
        "100000",
        "08090",
        " 8090",
        "8090-8091",
        "127.0.0.1:8090",
        "3000",
        "5173",
        "5432",
        "9297",
    ]
    .map(|value| format!("STACKPORT_PORT='{value}'\n"));
    let mistyped = [
        "STACKPORT_PORT= 8090\n",
        "STACKPORT_PORT =8090\n",
        "STACKPORT_PORT=8090 8091\n",
        "STACKPORT_PORT=\n",
        "STACKPORT_PORT\n",
    ]
    .map(str::to_owned);
    for local_env in quoted.iter().chain(&mistyped) {
        let output = source_compose_env("bad-port", local_env, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "accepted {local_env:?}");
        assert_eq!(stderr.lines().count(), 1, "{local_env:?}: {stderr}");
        assert!(stderr.contains("STACKPORT_PORT"), "{local_env:?}: {stderr}");
        assert!(output.stdout.is_empty(), "{local_env:?}");
    }
}

#[test]
fn a_good_stackport_port_is_accepted() {
    for port in ["1024", "8090", "65535"] {
        let set = settings("good-port", &format!("STACKPORT_PORT={port}\n"), &[]);
        assert_eq!(set[1], port);
    }
    let set = settings(
        "quoted-port",
        "export STACKPORT_PORT=\"8090\" # 8080 is taken\n",
        &[],
    );
    assert_eq!(set[1], "8090");
    let set = settings("no-port", "# STACKPORT_PORT=8090\n", &[]);
    assert_eq!(set[1], "8080");
}

#[test]
fn the_web_container_shares_no_network_with_the_stack() {
    // The dev server is reachable from the local network. On a shared network it
    // would reach Postgres, and the emulator's namespace, where StackPort has no
    // login. It needs none of them: the browser calls the API itself.
    let config = resolved(&[]);
    // The networks' real names: two keys can name the same network.
    let networks = |service: &Value| -> Vec<String> {
        service["networks"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, _)| config["networks"][key]["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let web = service(&config, "web");
    assert!(web.get("network_mode").is_none());
    assert_eq!(networks(web), ["epoch70_web"]);
    for (name, service) in services(&config) {
        if name == "web" {
            continue;
        }
        assert_ne!(service["network_mode"], "service:web", "{name}");
        let others = networks(service);
        assert!(
            !others.iter().any(|network| network == "epoch70_web"),
            "{name}: {others:?}"
        );
    }
    for name in ["emulator", "postgres"] {
        assert_eq!(
            networks(service(&config, name)),
            ["epoch70_default"],
            "{name}"
        );
    }
}

#[test]
fn the_web_image_uses_the_pinned_node() {
    let version = read("web/.nvmrc");
    let major = version.trim().split('.').next().unwrap();
    let dockerfile = read("dev/web/Dockerfile");
    let from = format!("FROM node:{major}.");
    assert!(
        dockerfile.lines().any(|line| line.starts_with(&from)),
        "no line starting with {from}"
    );
}
