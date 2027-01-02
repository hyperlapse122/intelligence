use std::{error::Error, fs, path::Path, process::Command};

fn table(path: &Path) -> Result<toml::Table, Box<dyn Error>> {
    Ok(fs::read_to_string(path)?.parse()?)
}
fn check(root: &Path) -> Result<(), Box<dyn Error>> {
    let metadata = Command::new("cargo")
        .current_dir(root)
        .args(["metadata", "--format-version", "1", "--locked", "--no-deps"])
        .output()?;
    if !metadata.status.success() {
        return Err(String::from_utf8_lossy(&metadata.stderr)
            .into_owned()
            .into());
    }
    let data: serde_json::Value = serde_json::from_slice(&metadata.stdout)?;
    let root = Path::new(data["workspace_root"].as_str().ok_or("Missing workspace")?);
    for file in ["config", "config.toml"] {
        let path = root.join(".cargo").join(file);
        if !path.is_file() {
            continue;
        }
        let cfg = table(&path)?;
        let targets = cfg
            .get("target")
            .and_then(toml::Value::as_table)
            .into_iter()
            .flat_map(|t| t.values());
        for section in cfg.get("build").into_iter().chain(targets) {
            if section
                .get("rustflags")
                .is_some_and(|flags| flags.to_string().contains("--cap-lints"))
            {
                return Err(format!("{}: remove --cap-lints", path.display()).into());
            }
        }
    }
    let members = data["workspace_members"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("Expected workspace members")?;
    for package in data["packages"].as_array().ok_or("Missing package list")? {
        if !members.contains(&package["id"]) {
            continue;
        }
        let path = Path::new(
            package["manifest_path"]
                .as_str()
                .ok_or("Missing manifest")?,
        );
        if package["publish"] != serde_json::json!([]) {
            return Err(format!("{}: inherit publish.workspace = true", path.display()).into());
        }
        if table(path)?
            .get("lints")
            .and_then(|x| x.get("workspace"))
            .and_then(toml::Value::as_bool)
            != Some(true)
        {
            return Err(format!("{}: set [lints] workspace = true", path.display()).into());
        }
    }
    Ok(())
}
fn main() -> Result<(), Box<dyn Error>> {
    check(Path::new("."))
}

#[test]
fn policy_for_new_member() {
    let root = std::env::temp_dir().join(format!("intelligence-policy-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let member = root.join("crates/example");
    fs::create_dir_all(member.join("src")).unwrap();
    fs::create_dir(root.join(".cargo")).unwrap();
    fs::write(member.join("src/lib.rs"), "").unwrap();
    fs::write(root.join("Cargo.toml"), include_str!("../../../Cargo.toml")).unwrap();
    // Cargo refuses a member pattern that matches nothing.
    let app = root.join("apps/example/crates/app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(app.join("src/lib.rs"), "").unwrap();
    fs::write(
        app.join("Cargo.toml"),
        "[package]\nname='app'\nedition.workspace=true\npublish.workspace=true\n[lints]\nworkspace=true",
    )
    .unwrap();
    let package = "[package]\nname='example'\nversion='0.1.0'\nedition.workspace=true\n";
    for (private, lint, flags, expected) in [
        (true, true, "", ""),
        (
            true,
            true,
            "[build]\nrustflags=['--cap-lints','allow']",
            "--cap-lints",
        ),
        (
            true,
            true,
            "[target.abc]\nrustflags='--cap-lints=allow'",
            "--cap-lints",
        ),
        (false, true, "", "publish.workspace"),
        (true, false, "", "[lints]"),
    ] {
        let manifest = format!(
            "{package}{}{}",
            if private {
                "publish.workspace=true\n"
            } else {
                ""
            },
            if lint { "[lints]\nworkspace=true" } else { "" }
        );
        fs::write(member.join("Cargo.toml"), manifest).unwrap();
        fs::write(root.join(".cargo/config.toml"), flags).unwrap();
        assert!(
            Command::new("cargo")
                .current_dir(&root)
                .args(["generate-lockfile", "--offline"])
                .status()
                .unwrap()
                .success()
        );
        let result = check(&root);
        if expected.is_empty() {
            result.unwrap()
        } else {
            assert!(result.unwrap_err().to_string().contains(expected))
        }
    }
    fs::remove_dir_all(root).unwrap();
}
