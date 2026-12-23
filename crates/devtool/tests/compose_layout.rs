//! The resolved Compose file keeps the network and isolation rules,
//! `dev/compose-env.sh` takes its settings from `dev/local.env` only, and the
//! checks the recipes make on Docker's answers decide as they should.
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
        ("APP_DATABASE_URL", "postgres://from-the-shell"),
        ("SESSION_KEY_SECRET_ID", "from-the-shell"),
        ("APP_DATABASE_PASSWORD", "abc123"),
    ]);
    for name in SERVICES {
        let environment = &service(&config, name)["environment"];
        // Nothing beyond these: above all no AWS credentials.
        let mut names: Vec<&str> = expected.keys().map(String::as_str).collect();
        if name == "api" {
            names.extend(["API_BIND", "APP_DATABASE_URL", "SESSION_KEY_SECRET_ID"]);
            assert_eq!(
                environment["APP_DATABASE_URL"],
                "postgres://patchfleet_app:abc123@postgres:5432/patchfleet"
            );
            assert_eq!(
                environment["SESSION_KEY_SECRET_ID"],
                "patchfleet-local/session-key"
            );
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
fn only_the_api_gets_the_database_url() {
    let config = resolved(&[
        ("APP_DATABASE_PASSWORD", "app-password"),
        ("POSTGRES_PASSWORD", "owner-password"),
    ]);
    for (name, service) in services(&config) {
        let text = service.to_string();
        assert_eq!(text.contains("app-password"), name == "api", "{name}");
        assert_eq!(text.contains("APP_DATABASE"), name == "api", "{name}");
        assert_eq!(text.contains("SESSION_KEY"), name == "api", "{name}");
        // The owner's stays where it is needed.
        assert_eq!(
            text.contains("owner-password"),
            name == "postgres",
            "{name}"
        );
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
    // `dev/keys/` whole: a crash can leave a temporary file with the private key.
    for line in ["dev/local.env", "dev/keys/", "**/.env*", "target/", ".git/"] {
        assert!(ignored.lines().any(|l| l == line), "missing {line}");
    }
}

#[test]
fn git_ignores_the_local_secrets() {
    let ignored = read(".gitignore");
    for line in ["dev/local.env", "dev/keys/"] {
        assert!(ignored.lines().any(|l| l == line), "missing {line}");
    }
}

/// A directory with a copy of the parts of `dev/` that the scripts need, so that
/// a test can write `dev/local.env` and `dev/.env` without touching the
/// checkout's. `name` keeps the tests' directories apart.
fn scratch_checkout(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    if root.exists() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    std::fs::create_dir_all(root.join("dev")).unwrap();
    for file in ["compose-env.sh", "compose.yaml"] {
        std::fs::copy(
            workspace().join("dev").join(file),
            root.join("dev").join(file),
        )
        .unwrap();
    }
    root
}

/// Sources `dev/compose-env.sh` as the recipes do, in the checkout `root`, then
/// prints the settings.
fn load_settings(root: &Path, vars: &[(&str, &str)]) -> Output {
    clean("bash")
        .current_dir(root)
        .args([
            "-c",
            "set -euo pipefail; . dev/compose-env.sh; \
             bash -c 'echo \"$PUBLISH_ADDR|$STACKPORT_PORT|$POSTGRES_PASSWORD|$HOST_UID|$HOST_GID|$APP_DATABASE_PASSWORD\"'",
        ])
        .envs(vars.iter().copied())
        .output()
        .unwrap()
}

/// `load_settings` with `local_env` as the contents of `dev/local.env`.
fn source_compose_env(name: &str, local_env: &str, vars: &[(&str, &str)]) -> Output {
    let root = scratch_checkout(name);
    std::fs::write(root.join("dev/local.env"), local_env).unwrap();
    load_settings(&root, vars)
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
        ("APP_DATABASE_PASSWORD", "from-the-shell"),
    ];
    let password = "0123456789abcdef".repeat(3);
    let set = settings(
        "override",
        &format!(
            "PUBLISH_ADDR=127.0.0.1\nSTACKPORT_PORT=8090\nPOSTGRES_PASSWORD=from-the-file\n\
             APP_DATABASE_PASSWORD={password}\n"
        ),
        &shell,
    );
    assert_eq!(set[..3], ["127.0.0.1", "8090", "from-the-file"]);
    assert_eq!(set[3..], [id("-u"), id("-g"), password]);

    let defaults = settings("override-defaults", "", &shell);
    assert_eq!(defaults[..3], ["0.0.0.0", "8080", ""]);
    assert_eq!(defaults[5], "");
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
        "export PUBLISH_ADDR=\"127.0.0.1\" # not from the network\nPUBLISH_ADDR_OLD= true\n",
        &[],
    );
    assert_eq!(set[0], "127.0.0.1");
}

#[test]
fn compose_variables_of_the_calling_shell_are_dropped() {
    let root = scratch_checkout("compose-variables");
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
        .current_dir(&root)
        .args(["-c", &script])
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
            !["DATABASE_URL", "POSTGRES_PASSWORD"].contains(&name)
                && !name.starts_with("AWS_")
                && !name.starts_with("APP_DATABASE_"),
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
fn a_bad_app_database_password_is_refused() {
    let good = "0123456789abcdef".repeat(3);
    let quoted = [
        String::new(),
        "secret/pw".to_owned(),
        // It would end the password inside the URL.
        format!("{good}@secret.example"),
        format!(" {good}"),
        good.to_uppercase(),
        // Too short and too long.
        "0123456789abcdef".to_owned(),
        good.repeat(3),
    ]
    .map(|value| format!("APP_DATABASE_PASSWORD='{value}'\n"));
    let mistyped = [
        format!("APP_DATABASE_PASSWORD= {good}\n"),
        format!("APP_DATABASE_PASSWORD ={good}\n"),
        format!("APP_DATABASE_PASSWORD={good} {good}\n"),
        "APP_DATABASE_PASSWORD=\n".to_owned(),
        "APP_DATABASE_PASSWORD\n".to_owned(),
    ];
    for local_env in quoted.iter().chain(&mistyped) {
        let output = source_compose_env("bad-app-password", local_env, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "accepted {local_env:?}");
        assert_eq!(stderr.lines().count(), 1, "{local_env:?}: {stderr}");
        assert!(
            stderr.contains("APP_DATABASE_PASSWORD"),
            "{local_env:?}: {stderr}"
        );
        // Unlike the other settings, the value is not shown.
        for part in ["secret", "0123456789"] {
            assert!(!stderr.contains(part), "{local_env:?}: {stderr}");
        }
        assert!(output.stdout.is_empty(), "{local_env:?}");
    }

    let line = format!("export APP_DATABASE_PASSWORD=\"{good}\" # kept\n");
    assert_eq!(settings("good-app-password", &line, &[])[5], good);
    // `just up` adds it to a file without one, so that is no error here.
    let set = settings("no-app-password", "# APP_DATABASE_PASSWORD=x\n", &[]);
    assert_eq!(set[5], "");
}

/// Runs `just dev` and `just dev-check` with a running stack played by stubs, and
/// a `dev/local.env` from before the role `patchfleet_app`.
#[test]
fn dev_without_the_app_role_settings_says_to_run_just_up() {
    use std::os::unix::fs::PermissionsExt;

    for script in ["dev.sh", "dev-check.sh"] {
        let root = scratch_checkout(&format!("old-env-{script}"));
        for file in [script, "preflight.sh", "app-containers.sh", "port.sh"] {
            std::fs::copy(
                workspace().join("dev").join(file),
                root.join("dev").join(file),
            )
            .unwrap();
        }
        std::fs::write(root.join("dev/local.env"), "POSTGRES_PASSWORD=old\n").unwrap();
        let emulator = root.join(".aws/emulator/9297");
        std::fs::create_dir_all(&emulator).unwrap();
        for file in ["ca.pem", "emulator_credentials"] {
            std::fs::write(emulator.join(file), "").unwrap();
        }
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let calls = root.join("docker-calls");
        for (name, body) in [
            ("docker", format!("echo \"$*\" >>'{}'", calls.display())),
            ("curl", "printf ok".to_owned()),
        ] {
            std::fs::write(bin.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(bin.join(name), PermissionsExt::from_mode(0o755)).unwrap();
        }

        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let output = clean("bash")
            .arg(root.join("dev").join(script))
            .env("PATH", path)
            .env("HOME", &root)
            .output()
            .unwrap();

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{script}: {stderr}");
        assert_eq!(stderr.lines().count(), 1, "{script}: {stderr}");
        assert!(
            stderr.contains("APP_DATABASE_PASSWORD"),
            "{script}: {stderr}"
        );
        assert!(stderr.contains("run `just up`"), "{script}: {stderr}");
        // Docker was asked whether Postgres answers, and nothing else.
        let calls = std::fs::read_to_string(&calls).unwrap();
        assert!(!calls.is_empty(), "{script}");
        for call in calls.lines() {
            assert!(call.contains("pg_isready"), "{script}: docker {call}");
        }
    }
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

#[test]
fn a_local_env_that_cannot_be_read_is_refused() {
    let refused = |what: &str, root: &Path| -> String {
        let output = load_settings(root, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success(), "accepted: {what}");
        assert_eq!(stderr.lines().count(), 1, "{what}: {stderr}");
        assert!(stderr.starts_with("dev/local.env: "), "{what}: {stderr}");
        // Above all not 0.0.0.0, the default.
        assert!(output.stdout.is_empty(), "{what}");
        stderr
    };
    let root = scratch_checkout("unreadable");
    let file = root.join("dev/local.env");
    for (what, contents) in [
        (
            "an unterminated quote",
            "NAME='value\nPUBLISH_ADDR=127.0.0.1\n",
        ),
        ("a syntax error", "if then\nPUBLISH_ADDR=127.0.0.1\n"),
        (
            "a failing last line",
            "PUBLISH_ADDR=127.0.0.1\nNAME= no-such-command\n",
        ),
        (
            "a failing line",
            "NAME= no-such-command\nPUBLISH_ADDR=127.0.0.1\n",
        ),
        ("an early exit", "exit 0\nPUBLISH_ADDR=127.0.0.1\n"),
        (
            "a quote that swallows the line",
            "NAME='value\nPUBLISH_ADDR=127.0.0.1\nOTHER=value'\n",
        ),
    ] {
        std::fs::write(&file, contents).unwrap();
        refused(what, &root);
    }

    std::fs::write(&file, "PUBLISH_ADDR=127.0.0.1\r\nSTACKPORT_PORT=8090\r\n").unwrap();
    let stderr = refused("Windows line endings", &root);
    assert!(stderr.contains("Windows line endings"), "{stderr}");
    assert!(!stderr.contains('\r'), "{stderr:?}");

    // Root can read any file.
    if id("-u") != "0" {
        std::fs::write(&file, "PUBLISH_ADDR=127.0.0.1\n").unwrap();
        let status = clean("chmod").arg("000").arg(&file).status().unwrap();
        assert!(status.success());
        refused("no read permission", &root);
    }
}

#[test]
fn a_missing_local_env_means_the_defaults() {
    // `just up` creates it; `just down` works without it.
    let root = scratch_checkout("no-local-env");
    let output = stdout_of(load_settings(&root, &[]));
    assert!(output.starts_with("0.0.0.0|8080||"), "{output}");
}

#[test]
fn no_variable_names_another_settings_file() {
    let root = scratch_checkout("other-settings");
    std::fs::write(root.join("dev/local.env"), "PUBLISH_ADDR=127.0.0.1\n").unwrap();
    let other = root.join("other.env");
    std::fs::write(&other, "PUBLISH_ADDR=0.0.0.0\n").unwrap();
    let vars = [("PATCHFLEET_LOCAL_ENV", other.to_str().unwrap())];
    let output = stdout_of(load_settings(&root, &vars));
    assert!(output.starts_with("127.0.0.1|"), "{output}");
}

#[test]
fn a_dot_env_file_does_not_configure_compose() {
    let root = scratch_checkout("dot-env");
    std::fs::write(
        root.join("dev/.env"),
        "COMPOSE_PROJECT_NAME=other\nCOMPOSE_PROFILES=app\n",
    )
    .unwrap();
    let output = clean("bash")
        .current_dir(&root)
        .args([
            "-c",
            "set -euo pipefail; . dev/compose-env.sh; compose config --format json",
        ])
        .env("COMPOSE_DISABLE_ENV_FILE", "0")
        .output()
        .unwrap();
    let config: Value = serde_json::from_str(&stdout_of(output)).unwrap();
    assert_eq!(config["name"], "epoch70");
    let names: Vec<&str> = services(&config).keys().map(String::as_str).collect();
    assert_eq!(names, ["emulator", "postgres"]);
}

/// Runs `dev/up.sh` in a scratch checkout whose `dev/local.env` is `local_env`,
/// with a `docker` that always fails: the script stops before it would touch the
/// stack. Returns the script's output and the file it leaves.
fn up_without_docker(name: &str, local_env: Option<&str>) -> (Output, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let root = scratch_checkout(name);
    for file in ["up.sh", "preflight.sh", "app-containers.sh"] {
        std::fs::copy(
            workspace().join("dev").join(file),
            root.join("dev").join(file),
        )
        .unwrap();
    }
    let file = root.join("dev/local.env");
    if let Some(local_env) = local_env {
        std::fs::write(&file, local_env).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
    }
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(bin.join("docker"), "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(bin.join("docker"), PermissionsExt::from_mode(0o755)).unwrap();

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let output = clean("bash")
        .arg(root.join("dev/up.sh"))
        .env("PATH", path)
        .env("HOME", &root)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    (output, file)
}

/// The value of the only line of `local_env` that sets `name`.
fn setting<'a>(local_env: &'a str, name: &str) -> &'a str {
    let values: Vec<_> = local_env
        .lines()
        .filter_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        .collect();
    assert_eq!(values.len(), 1, "{name}");
    values[0]
}

/// Fails unless `local_env` has a usable password for `patchfleet_app` and the
/// URL that goes with it.
fn assert_app_role_settings(local_env: &str) {
    let password = setting(local_env, "APP_DATABASE_PASSWORD");
    assert_eq!(password.len(), 48);
    assert!(password.bytes().all(|b| b"0123456789abcdef".contains(&b)));
    assert_eq!(
        setting(local_env, "APP_DATABASE_URL"),
        format!("postgres://patchfleet_app:{password}@127.0.0.1:5432/patchfleet")
    );
}

#[test]
fn up_adds_the_app_role_settings_once() {
    let old = "POSTGRES_PASSWORD=old\n# kept\nSTACKPORT_PORT=8090";
    // With and without a newline at the end of the file.
    for (name, before) in [
        ("up-old-env", format!("{old}\n")),
        ("up-old-env-no-newline", old.to_owned()),
    ] {
        let (output, file) = up_without_docker(name, Some(&before));
        let after = std::fs::read_to_string(&file).unwrap();
        assert!(after.starts_with(&format!("{old}\nAPP_")), "{name}");
        assert_app_role_settings(&after);
        let password = setting(&after, "APP_DATABASE_PASSWORD");
        for shown in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(shown).contains(password), "{name}");
        }

        let (_, file) = up_without_docker(name, Some(&after));
        assert!(std::fs::read_to_string(file).unwrap() == after, "{name}");
    }
}

#[test]
fn up_creates_a_local_env_with_the_app_role_settings() {
    let (_, file) = up_without_docker("up-new-env", None);
    let created = std::fs::read_to_string(file).unwrap();
    assert_app_role_settings(&created);
    assert_ne!(
        setting(&created, "APP_DATABASE_PASSWORD"),
        setting(&created, "POSTGRES_PASSWORD")
    );
}

#[test]
fn up_completes_or_refuses_half_of_the_app_role_settings() {
    let password = "0123456789abcdef".repeat(3);
    let line = format!("APP_DATABASE_PASSWORD={password}\n");
    let (_, file) = up_without_docker("up-password-only", Some(&line));
    let after = std::fs::read_to_string(file).unwrap();
    assert!(after.starts_with(&line));
    assert_app_role_settings(&after);

    for before in [
        "APP_DATABASE_PASSWORD=secret/pw\n",
        "APP_DATABASE_URL=postgres://patchfleet_app:secret/pw@127.0.0.1/patchfleet\n",
    ] {
        let (output, file) = up_without_docker("up-half", Some(before));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("APP_DATABASE_PASSWORD"), "{stderr}");
        assert!(!stderr.contains("secret"), "{stderr}");
        assert_eq!(std::fs::read_to_string(file).unwrap(), before);
    }
}

const ADMIN_EMAIL_LINE: &str = "DEV_ADMIN_EMAIL=admin@patchfleet.test";

/// Fails unless `local_env` has the admin's address and a generated password,
/// which `output` does not show. Returns the password.
#[track_caller]
fn assert_admin_settings<'a>(local_env: &'a str, output: &Output) -> &'a str {
    assert_eq!(
        setting(local_env, "DEV_ADMIN_EMAIL"),
        "admin@patchfleet.test"
    );
    let password = setting(local_env, "DEV_ADMIN_PASSWORD");
    assert_eq!(password.len(), 32);
    assert!(password.bytes().all(|b| b"0123456789abcdef".contains(&b)));
    for shown in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(shown).contains(password));
    }
    password
}

#[test]
fn up_adds_the_admin_settings_once() {
    let password = "0123456789abcdef".repeat(3);
    // A file from before the admin user, with and without a last newline.
    let old = format!(
        "# kept\nAPP_DATABASE_PASSWORD={password}\n\
         APP_DATABASE_URL=postgres://patchfleet_app:{password}@127.0.0.1:5432/patchfleet"
    );
    for (name, before) in [
        ("up-no-admin", format!("{old}\n")),
        ("up-no-admin-no-newline", old.clone()),
    ] {
        let (output, file) = up_without_docker(name, Some(&before));
        let after = std::fs::read_to_string(&file).unwrap();
        assert!(
            after.starts_with(&format!("{old}\n{ADMIN_EMAIL_LINE}\n")),
            "{name}"
        );
        assert_admin_settings(&after, &output);

        let (_, file) = up_without_docker(name, Some(&after));
        assert!(std::fs::read_to_string(file).unwrap() == after, "{name}");
    }
}

#[test]
fn up_creates_a_local_env_with_a_random_admin_password() {
    let (output, file) = up_without_docker("up-new-admin", None);
    let first = std::fs::read_to_string(file).unwrap();
    let (other_output, file) = up_without_docker("up-new-admin-again", None);
    let second = std::fs::read_to_string(file).unwrap();

    assert!(
        assert_admin_settings(&first, &output) != assert_admin_settings(&second, &other_output),
        "two machines got one password"
    );
}

#[test]
fn up_completes_half_of_the_admin_settings() {
    let kept = "DEV_ADMIN_PASSWORD=ffffffffffffffffffffffffffffffff\n";
    let (_, file) = up_without_docker("up-admin-password-only", Some(kept));
    let after = std::fs::read_to_string(file).unwrap();
    assert!(after.starts_with(kept));
    assert_eq!(
        setting(&after, "DEV_ADMIN_PASSWORD"),
        "ffffffffffffffffffffffffffffffff"
    );
    assert_eq!(setting(&after, "DEV_ADMIN_EMAIL"), "admin@patchfleet.test");

    let kept = "export DEV_ADMIN_EMAIL=me@example.test\n";
    let (_, file) = up_without_docker("up-admin-email-only", Some(kept));
    let after = std::fs::read_to_string(file).unwrap();
    assert!(after.starts_with(kept));
    assert!(!after.contains(ADMIN_EMAIL_LINE));
    assert_eq!(setting(&after, "DEV_ADMIN_PASSWORD").len(), 32);
}

/// The recipes that source `dev/local.env` themselves.
const SOURCING_RECIPES: [&str; 3] = ["seed", "test-db", "test-emulator"];

/// Runs a recipe of the `justfile` in a scratch checkout with `local_env` as its
/// `dev/local.env`. `docker` and `curl` are stubs that satisfy the preflight
/// checks, and `cargo` only says which admin settings it got.
fn run_recipe(name: &str, recipe: &str, local_env: &str, vars: &[(&str, &str)]) -> Output {
    use std::os::unix::fs::PermissionsExt;

    let root = scratch_checkout(name);
    for file in ["justfile", "dev/preflight.sh", "dev/emulator.env"] {
        std::fs::copy(workspace().join(file), root.join(file)).unwrap();
        std::fs::set_permissions(root.join(file), PermissionsExt::from_mode(0o755)).unwrap();
    }
    std::fs::write(root.join("dev/local.env"), local_env).unwrap();
    let emulator = root.join(".aws/emulator/9297");
    std::fs::create_dir_all(&emulator).unwrap();
    for file in ["ca.pem", "emulator_credentials"] {
        std::fs::write(emulator.join(file), "").unwrap();
    }
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    for (tool, script) in [
        ("docker", "exit 0"),
        ("curl", "printf ok"),
        (
            "cargo",
            "echo \"cargo ran: ${DEV_ADMIN_EMAIL-unset} ${DEV_ADMIN_PASSWORD-unset}\"",
        ),
    ] {
        std::fs::write(bin.join(tool), format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(bin.join(tool), PermissionsExt::from_mode(0o755)).unwrap();
    }

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    clean("just")
        .current_dir(&root)
        .arg(recipe)
        .env("PATH", path)
        .env("HOME", &root)
        .envs(vars.iter().copied())
        .output()
        .unwrap()
}

#[test]
fn a_recipe_does_not_echo_a_mistyped_line() {
    for recipe in SOURCING_RECIPES {
        for name in ["DEV_ADMIN_PASSWORD", "DEV_ADMIN_EMAIL"] {
            let local_env = format!("{name}= mistyped-value\n");
            let output = run_recipe(&format!("mistyped-{recipe}"), recipe, &local_env, &[]);

            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{recipe}: {stdout}");
            assert!(stderr.contains("dev/local.env"), "{recipe}: {stderr}");
            for shown in [&stdout, &stderr] {
                assert!(!shown.contains("mistyped-value"), "{recipe}: {shown}");
            }
            assert!(!stdout.contains("cargo ran"), "{recipe}: {stdout}");
        }
    }
}

#[test]
fn a_recipe_takes_the_admin_settings_from_local_env_only() {
    let shell = [
        ("DEV_ADMIN_EMAIL", "shell@example.test"),
        ("DEV_ADMIN_PASSWORD", "from-the-shell"),
    ];
    let file = "DEV_ADMIN_EMAIL=me@example.test\nexport DEV_ADMIN_PASSWORD=from-the-file\n";
    for recipe in SOURCING_RECIPES {
        for (local_env, expected) in [
            ("", "cargo ran: unset unset\n"),
            (file, "cargo ran: me@example.test from-the-file\n"),
        ] {
            let output = run_recipe(&format!("shell-{recipe}"), recipe, local_env, &shell);

            assert_eq!(stdout_of(output), expected, "{recipe}");
        }
    }
}

#[test]
fn an_old_or_unknown_docker_engine_is_refused() {
    let check = |version: &str| {
        clean("bash")
            .args(["dev/preflight.sh", "engine", version])
            .output()
            .unwrap()
    };
    for version in ["28.0.0", "28.5.2", "29.10.2", "29.0.0-rc.1", "28.1.1+1"] {
        stdout_of(check(version));
    }
    for version in [
        "27.5.1",
        "20.10.24+dfsg1",
        "9.0.0",
        // It may have been built before the fix.
        "28.0.0-rc.1",
        "",
        "garbage",
        "28",
        "28.garbage",
    ] {
        let output = check(version);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "accepted {version:?}");
        assert_eq!(stderr.lines().count(), 1, "{version:?}: {stderr}");
        assert!(stderr.contains("28.0.0"), "{version:?}: {stderr}");
    }
}

/// Runs `script` after sourcing `dev/app-containers.sh`, with `stubs` in place of
/// `compose` and `docker`.
fn with_stubs(stubs: &str, script: &str) -> Output {
    clean("bash")
        .args([
            "-c",
            &format!(
                "set -euo pipefail; recipe='just dev'; \
                 fail() {{ echo \"$recipe: $1\" >&2; exit 1; }}; \
                 . dev/app-containers.sh; {stubs}\n{script}"
            ),
        ])
        .output()
        .unwrap()
}

#[test]
fn a_port_published_elsewhere_is_noticed() {
    let check = |compose: &str| {
        let output = with_stubs(
            &format!("compose() {{ [ \"$*\" = 'port emulator 3000' ] || exit 9; {compose}; }}"),
            "check_published 3000 127.0.0.1:3000 PUBLISH_ADDR; echo passed",
        );
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    assert_eq!(
        check("echo 127.0.0.1:3000"),
        (true, "passed\n".to_owned(), String::new())
    );
    // A warning is not an address.
    let (passed, _, _) = check("echo a warning >&2; echo 127.0.0.1:3000");
    assert!(passed);
    for elsewhere in [
        "echo 0.0.0.0:3000",
        "echo 'no port 3000/tcp for container epoch70-emulator-1: 9297/tcp' >&2; return 1",
    ] {
        let (passed, stdout, stderr) = check(elsewhere);
        assert!(!passed && stdout.is_empty(), "{elsewhere}");
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        assert!(
            stderr.contains("run `just up` after changing PUBLISH_ADDR"),
            "{stderr}"
        );
    }
    // Not the same thing: `just up` is not the remedy.
    let (passed, stdout, stderr) =
        check("echo 'failed to connect to the docker API' >&2; return 1");
    assert!(!passed && stdout.is_empty());
    assert!(
        stderr.contains("failed to connect to the docker API"),
        "{stderr}"
    );
    assert!(!stderr.contains("just up"), "{stderr}");
}

#[test]
fn a_replaced_or_restarted_emulator_is_noticed() {
    let replaced = |before: &str, after: &str| {
        let script =
            format!("if emulator_replaced '{before}' '{after}'; then echo yes; else echo no; fi");
        stdout_of(with_stubs("", &script))
    };
    // There was none before: nothing can have been cut off.
    assert_eq!(replaced("", "aaa 10:00"), "no\n");
    assert_eq!(replaced("aaa 10:00", "aaa 10:00"), "no\n");
    assert_eq!(replaced("aaa 10:00", "bbb 10:05"), "yes\n");
    assert_eq!(replaced("aaa 10:00", "aaa 10:05"), "yes\n");
    assert_eq!(replaced("aaa stopped", "aaa 10:05"), "yes\n");
    assert_eq!(replaced("aaa 10:00", ""), "yes\n");
}

#[test]
fn the_foreground_loop_notices_a_lost_emulator() {
    let lost = |inspect: &str, ps: &str| {
        let stubs = format!(
            "docker() {{ case $1 in inspect) {inspect} ;; ps) {ps} ;; *) exit 9 ;; esac; }}"
        );
        stdout_of(with_stubs(
            &stubs,
            "if emulator_lost 'aaa 10:00'; then echo yes; else echo no; fi",
        ))
    };
    assert_eq!(lost("echo 'aaa 10:00'", "exit 9"), "no\n");
    assert_eq!(lost("echo 'aaa 10:05'", "exit 9"), "yes\n");
    assert_eq!(lost("echo 'aaa stopped'", "exit 9"), "yes\n");
    // Gone: a new container has another id.
    assert_eq!(lost("return 1", "return 0"), "yes\n");
    // Docker does not answer: not known, so try again.
    assert_eq!(lost("return 1", "return 1"), "no\n");
}
