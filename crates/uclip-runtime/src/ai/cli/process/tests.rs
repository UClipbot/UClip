use super::discovery::{
    codex_vendor_target, matches_adapter_name, needs_node_shebang, parse_node_version,
};

#[test]
fn manual_adapter_paths_support_windows_launchers_and_match_exact_names() {
    for name in [
        "codex-acp",
        "codex-acp.exe",
        "codex-acp.cmd",
        "CODEX-ACP.BAT",
    ] {
        assert!(matches_adapter_name(name, "codex-acp"));
    }
    for name in [
        "codex",
        "codex.exe",
        "claude-agent-acp",
        "my-codex-acp",
        "codex-acp.sh",
    ] {
        assert!(!matches_adapter_name(name, "codex-acp"));
    }
}

#[test]
fn parses_nvm_versions_and_node_shebangs() {
    assert_eq!(parse_node_version("v22.22.0"), Some((22, 22, 0)));
    assert_eq!(parse_node_version("v9.9.9"), Some((9, 9, 9)));
    assert_eq!(parse_node_version("v10.0.0"), Some((10, 0, 0)));
    assert_eq!(parse_node_version("v22.12"), None);
    assert_eq!(parse_node_version("v22.12.0-rc.1"), None);
    assert_eq!(parse_node_version("v+22.0.0"), None);
    assert_eq!(parse_node_version("latest"), None);

    assert!(needs_node_shebang(b"#!/usr/bin/env node\nconsole.log(1)\n"));
    assert!(needs_node_shebang(b"#!/usr/bin/env node\r\n"));
    assert!(needs_node_shebang(
        b"#! /usr/bin/env -S node --no-warnings\n"
    ));
    assert!(needs_node_shebang(b"#!/usr/bin/env NODE_ENV=1 node\n"));
    assert!(!needs_node_shebang(b"#!/bin/sh\nexec node \"$@\"\n"));
    assert!(!needs_node_shebang(b"#!/usr/bin/env bash\n"));
    assert!(!needs_node_shebang(b"#!/usr/bin/node\n"));
    assert!(!needs_node_shebang(b"\x7fELF\x02\x01\x01\x00"));
}

#[test]
fn maps_codex_vendor_targets_by_platform_and_arch() {
    assert_eq!(
        codex_vendor_target("linux", "x86_64"),
        Some(("codex-linux-x64", "x86_64-unknown-linux-musl"))
    );
    assert_eq!(
        codex_vendor_target("linux", "aarch64"),
        Some(("codex-linux-arm64", "aarch64-unknown-linux-musl"))
    );
    assert_eq!(
        codex_vendor_target("macos", "x86_64"),
        Some(("codex-darwin-x64", "x86_64-apple-darwin"))
    );
    assert_eq!(
        codex_vendor_target("macos", "aarch64"),
        Some(("codex-darwin-arm64", "aarch64-apple-darwin"))
    );
    assert_eq!(
        codex_vendor_target("windows", "x86_64"),
        Some(("codex-win32-x64", "x86_64-pc-windows-msvc"))
    );
    assert_eq!(
        codex_vendor_target("windows", "aarch64"),
        Some(("codex-win32-arm64", "aarch64-pc-windows-msvc"))
    );
    assert_eq!(codex_vendor_target("freebsd", "x86_64"), None);
}

#[cfg(windows)]
mod windows {
    use super::super::{
        discovery::{codex_vendor_target, resolve_with, Env, Protocol},
        AiError, AiProvider,
    };
    use std::{env, fs, path::Path};

    fn copy_exe(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(env::current_exe().unwrap(), path).unwrap();
    }

    #[test]
    fn broken_npm_codex_does_not_mask_the_desktop_cli() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let npm = home.join("AppData/Roaming/npm");
        let Some((pkg, target)) = codex_vendor_target("windows", env::consts::ARCH) else {
            return;
        };
        let vendor = npm
            .join("node_modules/@openai/codex/node_modules/@openai")
            .join(pkg)
            .join("vendor")
            .join(target)
            .join("bin/codex.exe");
        fs::create_dir_all(vendor.parent().unwrap()).unwrap();
        // Keep a real PE header but truncate the executable in the middle of a section.
        let mut header = [0; 4096];
        fs::File::open(env::current_exe().unwrap())
            .unwrap()
            .read_exact(&mut header)
            .unwrap();
        fs::write(&vendor, header).unwrap();
        let env = Env {
            home: Some(home.to_owned()),
            data_dir: Some(home.join("AppData/Roaming")),
            ..Env::default()
        };
        assert_eq!(
            resolve_with(AiProvider::Codex, "", &env),
            Err(AiError::CliNotFound)
        );
        let desktop = home.join(".codex/packages/app-server-daemon/current/bin/codex.exe");
        copy_exe(&desktop);
        let launch = resolve_with(AiProvider::Codex, "", &env).unwrap();
        assert_eq!(launch.executable, desktop);
        assert_eq!(launch.protocol, Protocol::Legacy);
        // Never silently replace a user-selected path.
        assert_eq!(
            resolve_with(AiProvider::Codex, vendor.to_str().unwrap(), &env),
            Err(AiError::CliNotFound)
        );

        copy_exe(&vendor);
        assert_eq!(
            resolve_with(AiProvider::Codex, "", &env)
                .unwrap()
                .executable,
            vendor
        );
    }

    #[test]
    fn codex_honors_custom_home_and_preserves_launcher_priority() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bin = home.join("bin");
        let custom = home.join("custom codex");
        let desktop = custom.join("packages/app-server-daemon/current/bin/codex.exe");
        copy_exe(&desktop);
        let env = Env {
            home: Some(home.to_owned()),
            codex_home: Some(custom.into_os_string()),
            path: Some(bin.clone().into_os_string()),
            ..Env::default()
        };
        let resolve = || resolve_with(AiProvider::Codex, "", &env).unwrap();
        assert_eq!(resolve().executable, desktop);
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("codex.exe"), b"invalid").unwrap();
        let launcher = bin.join("codex.cmd");
        fs::write(&launcher, b"@echo off").unwrap();
        assert_eq!(resolve().executable, launcher);
        fs::write(bin.join("codex-acp.bat"), b"@echo off").unwrap();
        assert_eq!(resolve().protocol, Protocol::Acp);
    }
}

#[cfg(unix)]
mod unix {
    use super::super::{
        discovery::{resolve_with, Env, Protocol},
        spawn, AiError, AiProvider,
    };
    use super::*;
    use std::{
        env,
        ffi::OsString,
        fs,
        os::unix::fs::{symlink, PermissionsExt},
        path::{Path, PathBuf},
    };
    use tokio::io::AsyncReadExt;

    fn write_exec(path: &Path, content: &str) -> PathBuf {
        write_file(path, content);
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        path.to_owned()
    }

    fn write_file(path: &Path, content: &str) -> PathBuf {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        path.to_path_buf()
    }

    fn base_env(home: &Path) -> Env {
        Env {
            home: Some(home.to_path_buf()),
            ..Env::default()
        }
    }

    #[test]
    fn sorts_nvm_versions_numerically_descending_and_prefers_nvm_bin_then_current() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let versions = home.join(".nvm/versions/node");
        for ver in ["v9.9.9", "v10.0.0", "v22.2.0", "v22.10.0", "v22.10.12"] {
            let bin = versions.join(ver).join("bin");
            write_exec(&bin.join("node"), "#!/bin/sh\nexit 0\n");
            write_exec(&bin.join("claude"), "#!/usr/bin/env node\n");
        }
        // Non-matching entries and regular files in versions/node are ignored.
        write_file(&versions.join("v99.0.0"), "not a directory");
        write_exec(&versions.join("latest/bin/claude"), "#!/bin/sh\nexit 0\n");

        let launch = resolve_with(AiProvider::ClaudeCode, "", &base_env(home)).unwrap();
        assert_eq!(launch.executable, versions.join("v22.10.12/bin/claude"));

        // current/bin takes precedence over versions/node/*.
        let current_target = versions.join("v22.2.0");
        symlink(&current_target, home.join(".nvm/current")).unwrap();
        let launch = resolve_with(AiProvider::ClaudeCode, "", &base_env(home)).unwrap();
        assert_eq!(launch.executable, home.join(".nvm/current/bin/claude"));

        // NVM_BIN takes precedence over NVM_DIR/current and ~/.nvm.
        let mut env = base_env(home);
        env.nvm_bin = Some(versions.join("v10.0.0/bin").into_os_string());
        let launch = resolve_with(AiProvider::ClaudeCode, "", &env).unwrap();
        assert_eq!(launch.executable, versions.join("v10.0.0/bin/claude"));

        // Custom NVM_DIR takes precedence over ~/.nvm when NVM_BIN is unset.
        let custom_nvm = home.join("custom-nvm");
        let custom_bin = custom_nvm.join("versions/node/v18.20.0/bin");
        write_exec(&custom_bin.join("node"), "#!/bin/sh\nexit 0\n");
        let custom_cli = write_exec(&custom_bin.join("claude"), "#!/usr/bin/env node\n");
        let mut env = base_env(home);
        env.nvm_dir = Some(custom_nvm.into_os_string());
        let launch = resolve_with(AiProvider::ClaudeCode, "", &env).unwrap();
        assert_eq!(launch.executable, custom_cli);
    }

    #[test]
    fn preserves_path_priority_and_supports_npm_prefix_and_homebrew() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let path_dir = home.join("path-bin");
        let npm_prefix = home.join("npm-prefix");
        let npm_upper = home.join("npm-upper");
        let brew = home.join("brew");

        let brew_agy = write_exec(&brew.join("bin/agy"), "#!/bin/sh\nexit 0\n");
        let mut env = base_env(home);
        env.homebrew_prefix = Some(brew.into_os_string());
        assert_eq!(
            resolve_with(AiProvider::Antigravity, "", &env)
                .unwrap()
                .executable,
            brew_agy
        );

        let upper_agy = write_exec(&npm_upper.join("bin/agy"), "#!/bin/sh\nexit 0\n");
        env.npm_config_prefix_upper = Some(npm_upper.into_os_string());
        assert_eq!(
            resolve_with(AiProvider::Antigravity, "", &env)
                .unwrap()
                .executable,
            upper_agy
        );

        let lower_agy = write_exec(&npm_prefix.join("bin/agy"), "#!/bin/sh\nexit 0\n");
        env.npm_config_prefix = Some(npm_prefix.into_os_string());
        assert_eq!(
            resolve_with(AiProvider::Antigravity, "", &env)
                .unwrap()
                .executable,
            lower_agy
        );

        let path_agy = write_exec(&path_dir.join("agy"), "#!/bin/sh\nexit 0\n");
        env.path = Some(path_dir.into_os_string());
        assert_eq!(
            resolve_with(AiProvider::Antigravity, "", &env)
                .unwrap()
                .executable,
            path_agy
        );
    }

    #[test]
    fn manual_path_wins_and_never_falls_back_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let path_dir = home.join("path-bin");
        write_exec(&path_dir.join("codex"), "#!/bin/sh\nexit 0\n");
        write_exec(&path_dir.join("codex-acp"), "#!/bin/sh\nexit 0\n");
        let nvm_bin = home.join(".nvm/versions/node/v22.22.0/bin");
        write_exec(&nvm_bin.join("node"), "#!/bin/sh\nexit 0\n");
        write_exec(&nvm_bin.join("codex"), "#!/usr/bin/env node\n");

        let mut env = base_env(home);
        env.path = Some(path_dir.into_os_string());

        // Manual legacy CLI path overrides discovered ACP adapter.
        let manual = write_exec(&home.join("manual/codex"), "#!/usr/bin/env node\n");
        let found = resolve_with(AiProvider::Codex, manual.to_str().unwrap(), &env).unwrap();
        assert_eq!(found.executable, manual);
        assert_eq!(found.protocol, Protocol::Legacy);

        fs::remove_file(nvm_bin.join("node")).unwrap();
        let broken_manual_acp = write_exec(
            &home.join("manual/broken/codex-acp"),
            "#!/usr/bin/env node\n",
        );
        for invalid in [
            home.join("missing"),
            PathBuf::from("codex"),
            PathBuf::from("codex-acp"),
            home.join("manual"),
            write_file(&home.join("manual/non-exec"), "#!/bin/sh\n"),
            manual,            // Missing interpreter
            broken_manual_acp, // Missing interpreter; must not fall back to PATH codex-acp
        ] {
            assert_eq!(
                resolve_with(AiProvider::Codex, invalid.to_str().unwrap(), &env),
                Err(AiError::CliNotFound)
            );
        }
    }

    #[test]
    fn prefers_acp_adapters_across_path_and_install_dirs_before_legacy_cli() {
        for (provider, adapter, legacy) in [
            (AiProvider::Codex, "codex-acp", "codex"),
            (AiProvider::ClaudeCode, "claude-agent-acp", "claude"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let path_dir = home.join("path-bin");
            let local_bin = home.join(".local/bin");
            let legacy_path = write_exec(&path_dir.join(legacy), "#!/bin/sh\nexit 0\n");

            let mut env = base_env(home);
            env.path = Some(path_dir.clone().into_os_string());

            // Without adapter, falls back to legacy CLI.
            let found = resolve_with(provider, "", &env).unwrap();
            assert_eq!(found.executable, legacy_path);
            assert_eq!(found.protocol, Protocol::Legacy);

            // Broken adapter in PATH must not mask working legacy CLI.
            write_exec(&path_dir.join(adapter), "#!/usr/bin/env node\n");
            let found = resolve_with(provider, "", &env).unwrap();
            assert_eq!(found.executable, legacy_path);
            assert_eq!(found.protocol, Protocol::Legacy);

            // Working adapter in install dir takes precedence over legacy CLI in PATH.
            let install_adapter = write_exec(&local_bin.join(adapter), "#!/bin/sh\nexit 0\n");
            let found = resolve_with(provider, "", &env).unwrap();
            assert_eq!(found.executable, install_adapter);
            assert_eq!(found.protocol, Protocol::Acp);

            // Working adapter in PATH takes precedence over install dir adapter.
            let path_adapter = write_exec(&path_dir.join(adapter), "#!/bin/sh\nexit 0\n");
            let found = resolve_with(provider, "", &env).unwrap();
            assert_eq!(found.executable, path_adapter);
            assert_eq!(found.protocol, Protocol::Acp);
        }
    }

    #[test]
    fn codex_discovers_install_dir_standalone_and_matching_nvm_vendor_binary() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();

        // NVM bin/codex is missing (and even a broken symlink), while vendor binary exists.
        let nvm_prefix = home.join(".nvm/versions/node/v22.22.0");
        fs::create_dir_all(nvm_prefix.join("bin")).unwrap();
        symlink(
            nvm_prefix.join("lib/node_modules/@openai/codex/bin/missing.js"),
            nvm_prefix.join("bin/codex"),
        )
        .unwrap();

        let (pkg, triple) = codex_vendor_target(env::consts::OS, env::consts::ARCH).unwrap();
        let vendor_bin = nvm_prefix
            .join("lib/node_modules/@openai/codex/node_modules/@openai")
            .join(pkg)
            .join("vendor")
            .join(triple)
            .join("bin/codex");
        write_exec(&vendor_bin, "#!/bin/sh\nexit 0\n");

        // Another platform's vendor binary must not match.
        let wrong_vendor = nvm_prefix.join(
            "lib/node_modules/@openai/codex/node_modules/@openai/codex-darwin-arm64/vendor/aarch64-apple-darwin/bin/codex",
        );
        if wrong_vendor != vendor_bin {
            write_exec(&wrong_vendor, "#!/bin/sh\nexit 0\n");
        }

        let env = base_env(home);
        let launch = resolve_with(AiProvider::Codex, "", &env).unwrap();
        assert_eq!(launch.executable, vendor_bin);

        // CODEX_HOME standalone binary wins over NVM vendor fallback.
        let codex_home = home.join("custom-codex-home");
        let standalone = write_exec(
            &codex_home.join("packages/standalone/current/bin/codex"),
            "#!/bin/sh\nexit 0\n",
        );
        let mut env = base_env(home);
        env.codex_home = Some(codex_home.into_os_string());
        assert_eq!(
            resolve_with(AiProvider::Codex, "", &env)
                .unwrap()
                .executable,
            standalone
        );

        // CODEX_INSTALL_DIR wins over CODEX_HOME standalone.
        let install_dir = home.join("codex-install");
        let installed = write_exec(&install_dir.join("codex"), "#!/bin/sh\nexit 0\n");
        env.codex_install_dir = Some(install_dir.into_os_string());
        assert_eq!(
            resolve_with(AiProvider::Codex, "", &env)
                .unwrap()
                .executable,
            installed
        );
        // Codex-only locations do not affect other providers.
        write_exec(&home.join("codex-install/claude"), "#!/bin/sh\nexit 0\n");
        assert_eq!(
            resolve_with(AiProvider::ClaudeCode, "", &env),
            Err(AiError::CliNotFound)
        );
    }

    #[test]
    fn invalid_automatic_candidates_do_not_mask_working_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();

        // Earlier directory has an npm script, but no node exists anywhere -> must fall back to native vendor.
        let npm_global = home.join(".npm-global/bin");
        write_exec(&npm_global.join("codex"), "#!/usr/bin/env node\n");
        // Non-executable node in PATH must not count as valid node.
        let bad_path = home.join("bad-path");
        write_file(&bad_path.join("node"), "#!/bin/sh\n");
        // Directory named codex in PATH must be skipped.
        fs::create_dir_all(bad_path.join("codex")).unwrap();

        let (pkg, triple) = codex_vendor_target(env::consts::OS, env::consts::ARCH).unwrap();
        let vendor = write_exec(
            &home
                .join(".nvm/versions/node/v22.0.0/lib/node_modules/@openai/codex/node_modules/@openai")
                .join(pkg)
                .join("vendor")
                .join(triple)
                .join("bin/codex"),
            "#!/bin/sh\nexit 0\n",
        );

        let mut env = base_env(home);
        env.path = Some(OsString::from(format!(
            "relative/bin:{}",
            bad_path.display()
        )));
        env.nvm_dir = Some(OsString::from("relative-nvm"));

        let launch = resolve_with(AiProvider::Codex, "", &env).unwrap();
        assert_eq!(launch.executable, vendor);
        assert_eq!(launch.path, None);

        // Workbuddy: broken/unrunnable codebuddy does not mask working cbc.
        write_exec(&npm_global.join("codebuddy"), "#!/usr/bin/env node\n");
        let cbc = write_exec(&npm_global.join("cbc"), "#!/bin/sh\nexit 0\n");
        let launch = resolve_with(AiProvider::Workbuddy, "", &env).unwrap();
        assert_eq!(launch.executable, cbc);
    }

    #[tokio::test]
    async fn spawns_npm_scripts_for_all_providers_and_manual_path_without_node_in_gui_path() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let nvm_bin = home.join(".nvm/versions/node/v22.22.0/bin");
        write_exec(
            &nvm_bin.join("node"),
            "#!/bin/sh\nwhile [ \"$#\" -gt 0 ]; do case \"$1\" in -*) shift;; *) break;; esac; done\nprintf 'FAKE_NODE:%s\\n' \"$1\"\n",
        );

        let env_before = env::var_os("PATH");
        let mut env = base_env(home);
        for (provider, name) in [
            (AiProvider::Codex, "codex"),
            (AiProvider::Codex, "codex-acp"),
            (AiProvider::ClaudeCode, "claude"),
            (AiProvider::ClaudeCode, "claude-agent-acp"),
            (AiProvider::Antigravity, "agy"),
            (AiProvider::Workbuddy, "cbc"),
            (AiProvider::Workbuddy, "codebuddy"),
        ] {
            let cli = write_exec(&nvm_bin.join(name), "#!/usr/bin/env node\n");
            check_launch(provider, "", &env, &cli).await;
        }

        let manual = write_exec(
            &home.join("custom path/codex"),
            "#!/usr/bin/env -S node --no-warnings\n",
        );
        check_launch(AiProvider::Codex, manual.to_str().unwrap(), &env, &manual).await;

        let old = home.join("old-path");
        write_exec(&old.join("node"), "#!/bin/sh\nexit 1\n");
        env.path = Some(old.into_os_string());
        check_launch(
            AiProvider::ClaudeCode,
            "",
            &env,
            &nvm_bin.join("claude-agent-acp"),
        )
        .await;
        assert_eq!(env::var_os("PATH"), env_before);
    }

    async fn check_launch(provider: AiProvider, path: &str, env: &Env, cli: &Path) {
        let launch = resolve_with(provider, path, env).unwrap();
        assert_eq!(launch.executable, cli);
        let mut proc = spawn(
            provider,
            launch,
            &Default::default(),
            env.home.as_ref().unwrap(),
            0,
        )
        .unwrap();
        let mut out = String::new();
        proc.child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .await
            .unwrap();
        assert!(proc.child.wait().await.unwrap().success());
        assert_eq!(out, format!("FAKE_NODE:{}\n", cli.display()));
    }
}
