use monocode_core::{
    local_models::{self, Config, Endpoint, Source},
    provider::Kind,
};
use std::{fs, process::Command};

fn server(name: &str) -> Endpoint {
    Endpoint {
        base_url: format!("https://{name}.invalid/v1"),
        label: name.into(),
        source: Source::Manual,
        models: vec!["model".into()],
        api_key: Some(format!("dummy-{name}")),
        enabled: true,
    }
}

fn launch(kind: Kind) -> Command {
    let mut cmd = Command::new("unused");
    local_models::apply(kind, &mut cmd);
    cmd
}

// Separate test process because init sets a process-wide data directory.
#[test]
fn credentials_follow_servers_across_saves() {
    let data = tempfile::tempdir().unwrap();
    local_models::init(data.path());
    let dir = data.path().join("local-models");
    let mut config = Config {
        endpoints: vec![server("first"), server("second")],
        ..Config::default()
    };
    local_models::save(&config).unwrap();
    let pending = launch(Kind::Pi);
    let path = dir.join("pi-extension.mjs");
    let original = fs::read_to_string(&path).unwrap();

    // Fail the extension write after config.json has been replaced.
    let block = path.with_extension("tmp");
    fs::create_dir(&block).unwrap();
    config.endpoints[0].enabled = false;
    assert!(local_models::save(&config).is_err());
    assert_eq!(local_models::load(), config);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let stale = launch(Kind::Omp);
    assert_eq!(stale.get_args().count(), 0, "stale extension attached");
    assert!(stale.get_envs().all(|(_, value)| value.is_none()));
    fs::remove_dir(block).unwrap();

    // A command prepared before a save may read the replacement file later.
    for change in 0..3 {
        match change {
            0 => (), // first disabled
            1 => {
                config.endpoints[0].enabled = true;
                config.endpoints.swap(0, 1);
            }
            _ => config.endpoints[0] = server("third"),
        }
        local_models::save(&config).unwrap();
        let current = launch(Kind::Omp);
        assert_eq!(current.get_args().nth(1).unwrap(), path.as_os_str());
        let js = fs::read_to_string(&path).unwrap();
        assert!(!js.contains("dummy-"));
        let json = js
            .split_once("const providers = ")
            .unwrap()
            .1
            .split_once(';')
            .unwrap()
            .0;
        let providers: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert_eq!(
            providers.len(),
            config.endpoints.iter().filter(|e| e.enabled).count()
        );
        for provider in providers {
            let name = provider["keyEnv"].as_str().unwrap();
            let expected = config
                .endpoints
                .iter()
                .find(|e| e.enabled && e.base_url == provider["baseUrl"])
                .unwrap();
            let lookup = |cmd: &Command| {
                cmd.get_envs()
                    .find(|(k, _)| *k == name)
                    .and_then(|(_, v)| v)
                    .map(|v| v.to_owned())
            };
            assert_eq!(
                lookup(&current).as_deref(),
                expected.api_key.as_deref().map(std::ffi::OsStr::new)
            );
            if let Some(value) = lookup(&pending) {
                assert_eq!(
                    Some(value),
                    lookup(&current),
                    "pending command exposed the wrong key"
                );
            }
        }
    }
    config.endpoints.clear();
    local_models::save(&config).unwrap();
    assert_eq!(launch(Kind::Pi).get_args().count(), 0);
}
