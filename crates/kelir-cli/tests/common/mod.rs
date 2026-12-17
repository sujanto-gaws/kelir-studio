//! The `kelir` binary in an app folder, against the stub Kelir.
#![allow(dead_code)] // each test file uses its own part

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use kelir_stub::{State, Stub, TEST_TOKEN};
use serde_json::{Value, json};

pub struct World {
    pub stub: Stub,
    pub app: tempfile::TempDir,
}

impl World {
    pub fn new(state: State) -> World {
        let stub = Stub::start(state);
        let app = tempfile::tempdir().unwrap();
        let out = kelir(
            app.path(),
            &[
                "init",
                "--id",
                "purchase-requisition",
                "--publisher",
                "GAWS IT",
            ],
            true,
        );
        assert!(out.status.success(), "init: {}", text(&out.stderr));
        fs::write(
            app.path().join("kelir.envs.json"),
            studio_core::canonical::to_bytes(
                None,
                &json!({ "environments": { "dev": { "baseUrl": stub.url, "tenant": "ACME" } }, "version": 1 }),
            ),
        )
        .unwrap();
        World { stub, app }
    }

    pub fn run(&self, args: &[&str]) -> Output {
        kelir(self.app.path(), args, true)
    }

    pub fn file(&self, path: &str) -> String {
        fs::read_to_string(self.app.path().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    pub fn json_file(&self, path: &str) -> Value {
        serde_json::from_str(&self.file(path)).unwrap()
    }

    pub fn adopt(&self) -> Output {
        let out = self.run(&["pull", "--env", "dev", "--from-document-type", "PR"]);
        assert!(out.status.success(), "adopt: {}", text(&out.stderr));
        out
    }
}

pub fn kelir(dir: &Path, args: &[&str], with_token: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kelir"));
    cmd.current_dir(dir).args(args);
    for var in [
        "KELIR_ENV",
        "KELIR_ROOT",
        "KELIR_FORMAT",
        "KELIR_TOKEN",
        "KELIR_TOKEN_DEV",
        "KELIR_USERNAME",
        "KELIR_PASSWORD",
        "CI",
    ] {
        cmd.env_remove(var);
    }
    if with_token {
        cmd.env("KELIR_TOKEN", TEST_TOKEN);
    }
    cmd.output().expect("the kelir binary runs")
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
