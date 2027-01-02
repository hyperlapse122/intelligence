//! Run reviewed JavaScript in a disposable, pre-provisioned container.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
const OUTPUT: usize = 8192;
const CONTROL: usize = 65536;
const PATH: &str = "/bin:/usr/bin:/usr/local/bin:/opt/homebrew/bin";

struct Cli<'a> {
    program: &'a str,
    prefix: Vec<&'a str>,
    deadline: Instant,
}
impl Cli<'_> {
    fn run(&self, args: &[&str], input: &str, limit: usize) -> Result<String> {
        let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|p| p.join(self.program))
            .find(|p| p.is_file())
            .context("Required sandbox executable is unavailable")?;
        let (mut reader, writer) = std::io::pipe()?;
        ensure!(Instant::now() < self.deadline, "Sandbox command timed out");
        let mut child = Command::new(executable)
            .args(&self.prefix)
            .args(args)
            .env_clear()
            .env("PATH", PATH)
            .stdin(if input.is_empty() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .spawn()?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = (&mut reader)
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes);
            let _ = tx.send(result);
        });
        let sender = child.stdin.take().map(|mut stdin| {
            let data = input.to_owned();
            thread::spawn(move || stdin.write_all(data.as_bytes()))
        });
        let remaining = || self.deadline.saturating_duration_since(Instant::now());
        let result = (|| {
            let bytes = rx
                .recv_timeout(remaining())
                .context("Sandbox command timed out")??;
            let output = String::from_utf8_lossy(&bytes).into_owned();
            ensure!(
                output.len() <= limit,
                "Sandbox output exceeded its byte limit"
            );
            loop {
                if let Some(status) = child.try_wait()? {
                    ensure!(
                        status.success(),
                        "Sandbox command exited with {status}: {}",
                        output.trim()
                    );
                    if let Some(handle) = sender {
                        handle
                            .join()
                            .map_err(|_| anyhow::anyhow!("Sandbox input failed"))??;
                    }
                    return Ok(output);
                }
                ensure!(!remaining().is_zero(), "Sandbox command timed out");
                thread::park_timeout(remaining().min(Duration::from_millis(10)));
            }
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
    fn cleanup(mut self, args: &[&str]) -> Result<()> {
        self.deadline = Instant::now() + Duration::from_secs(5);
        if let Err(e) = self.run(args, "", CONTROL)
            && !["No such container", "NotFound", "is already in progress"]
                .iter()
                .any(|msg| e.to_string().contains(msg))
        {
            return Err(e).context("Sandbox cleanup did not complete");
        }
        Ok(())
    }
}
fn label(s: &str) -> Result<&str> {
    ensure!(
        (1..=63).contains(&s.len())
            && s.starts_with(|c: char| c.is_ascii_alphanumeric())
            && s.ends_with(|c: char| c.is_ascii_alphanumeric())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b)),
        "Invalid sandbox label"
    );
    Ok(s)
}
fn deny_only(list: &Value) -> bool {
    let Some([item]) = list["items"].as_array().map(Vec::as_slice) else {
        return false;
    };
    let p = &item["spec"];
    p["podSelector"] == json!({})
        && (p["policyTypes"] == json!(["Ingress", "Egress"])
            || p["policyTypes"] == json!(["Egress", "Ingress"]))
        && ["ingress", "egress"]
            .iter()
            .all(|key| p[*key].is_null() || p[*key] == json!([]))
}
fn guest(cpu: &str) -> [&str; 9] {
    [
        "prlimit",
        cpu,
        "--nproc=32",
        "--nofile=64",
        "--fsize=16777216",
        "--core=0",
        "--",
        "node",
        "--max-old-space-size=48",
    ]
}

fn job(name: &str, ns: &str, image: &str, runtime: &str, script: &str, seconds: u64) -> Value {
    let cpu = format!("--cpu={seconds}");
    let mut command = guest(&cpu).to_vec();
    // Kubernetes expands $(VAR) in command arguments. Preserve reviewed source verbatim.
    let source = script.replace('$', "$$");
    command.extend(["-e", &source]);
    let limits = json!({"cpu": "500m", "memory": "128Mi"});
    let container = json!({
        "name": "sandbox", "image": image, "imagePullPolicy": "Never",
        "workingDir": "/tmp", "command": command,
        "securityContext": {
            "allowPrivilegeEscalation": false, "readOnlyRootFilesystem": true,
            "capabilities": {"drop": ["ALL"]}
        },
        "resources": {"requests": limits, "limits": limits},
        "volumeMounts": [{"name": "scratch", "mountPath": "/tmp"}]
    });
    let pod = json!({
        "runtimeClassName": runtime, "restartPolicy": "Never",
        "automountServiceAccountToken": false, "enableServiceLinks": false,
        "terminationGracePeriodSeconds": 0,
        "securityContext": {
            "runAsNonRoot": true, "runAsUser": 65532, "runAsGroup": 65532,
            "fsGroup": 65532, "seccompProfile": {"type": "RuntimeDefault"}
        },
        "containers": [container],
        "volumes": [{"name": "scratch", "emptyDir": {"medium": "Memory", "sizeLimit": "16Mi"}}]
    });
    json!({
        "apiVersion": "batch/v1", "kind": "Job",
        "metadata": {"name": name, "namespace": ns},
        "spec": {
            "backoffLimit": 0, "activeDeadlineSeconds": seconds,
            "ttlSecondsAfterFinished": 60, "template": {"spec": pod}
        }
    })
}
fn option<'a>(c: &'a Value, k: &str, default: &'a str) -> Result<&'a str> {
    match c.get(k) {
        None => Ok(default),
        Some(v) => v
            .as_str()
            .context("Expected a sandbox configuration string"),
    }
}
pub fn execute(config: &Value, name: &str, arguments: &Value, key: &str) -> Result<String> {
    let script = arguments["script"].as_str().unwrap_or_default();
    ensure!(
        name == "sandbox_exec"
            && arguments.as_object().is_some_and(|o| o.len() == 1)
            && !script.trim().is_empty()
            && script.len() <= 16384
            && !script.contains('\0'),
        "Expected sandbox_exec with one bounded JavaScript script"
    );
    ensure!(
        (1..=256).contains(&key.chars().count()),
        "Invalid sandbox effect key"
    );
    let seconds = config
        .get("timeout")
        .map_or(Some(15), Value::as_u64)
        .filter(|s| (1..=30).contains(s))
        .context("Sandbox timeout must be between 1 and 30 seconds")?;
    let image = option(config, "image", "")?;
    ensure!(
        image.len() <= 255
            && image.starts_with(|c: char| c.is_ascii_alphanumeric())
            && image
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"./_:@-".contains(&b)),
        "Expected a locally provisioned sandbox image name"
    );
    let id = format!("intelligence-sandbox-{}", uuid::Uuid::new_v4().simple());
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let output = match option(config, "backend", "docker")? {
        "docker" => {
            let socket = option(config, "docker_socket", "/var/run/docker.sock")?;
            ensure!(
                Path::new(socket).is_absolute(),
                "Docker socket must be an absolute local path"
            );
            let host = format!("unix://{socket}");
            let dir = tempfile::tempdir()?;
            let cli = Cli {
                program: "docker",
                prefix: vec![
                    "--config",
                    dir.path().to_str().context("Invalid config path")?,
                    "--host",
                    &host,
                ],
                deadline,
            };
            let mut args = vec![
                "create",
                "--name",
                &id,
                "--pull",
                "never",
                "--interactive",
                "--rm",
                "--network",
                "none",
                "--ipc",
                "none",
                "--read-only",
                "--cap-drop",
                "ALL",
                "--security-opt",
                "no-new-privileges:true",
                "--pids-limit",
                "32",
                "--log-driver",
                "none",
                "--memory",
                "128m",
                "--memory-swap",
                "128m",
                "--cpus",
                "0.5",
                "--user",
                "65532:65532",
                "--tmpfs",
                "/tmp:rw,noexec,nosuid,nodev,size=16m",
                "--workdir",
                "/tmp",
            ];
            if config.get("runtime").is_some() {
                args.extend(["--runtime", label(option(config, "runtime", "")?)?]);
            }
            let duration = format!("{seconds}s");
            let cpu = format!("--cpu={seconds}");
            args.extend(["--entrypoint", "timeout", image, "--signal=KILL", &duration]);
            args.extend(guest(&cpu));
            args.push("-");
            let result = cli.run(&args, "", CONTROL).and_then(|_| {
                cli.run(&["start", "--attach", "--interactive", &id], script, OUTPUT)
            });
            cli.cleanup(&["rm", "--force", &id])?;
            result?
        }
        "kubernetes" => {
            let ns = label(option(config, "namespace", "")?)?;
            let runtime = label(option(config, "runtime_class", "gvisor")?)?;
            let context = option(config, "context", "")?;
            let path = option(config, "kubeconfig", "")?;
            ensure!(
                !context.is_empty() && Path::new(path).is_absolute(),
                "Kubernetes requires a context and absolute kubeconfig path"
            );
            let deadline = deadline + Duration::from_secs(10);
            let cli = Cli {
                program: "kubectl",
                prefix: vec![
                    "--kubeconfig",
                    path,
                    "--context",
                    context,
                    "--namespace",
                    ns,
                ],
                deadline,
            };
            let policies = cli.run(&["get", "networkpolicy", "-o", "json"], "", CONTROL)?;
            ensure!(
                deny_only(&serde_json::from_str(&policies)?),
                "Sandbox namespace must have exactly one deny-all NetworkPolicy"
            );
            let result = (|| {
                cli.run(
                    &["create", "-f", "-", "-o", "name"],
                    &job(&id, ns, image, runtime, script, seconds).to_string(),
                    CONTROL,
                )?;
                loop {
                    let status: Value = serde_json::from_str(&cli.run(
                        &["get", "job", &id, "-o", "json"],
                        "",
                        CONTROL,
                    )?)?;
                    let has = |kind: &str| {
                        status["status"]["conditions"]
                            .as_array()
                            .is_some_and(|items| {
                                items
                                    .iter()
                                    .any(|i| i["type"] == kind && i["status"] == "True")
                            })
                    };
                    ensure!(!has("Failed"), "Sandbox Job failed or reached its deadline");
                    if has("Complete") {
                        return cli.run(
                            &[
                                "logs",
                                &format!("job/{id}"),
                                &format!("--limit-bytes={}", OUTPUT + 1),
                            ],
                            "",
                            OUTPUT,
                        );
                    }
                    thread::park_timeout(
                        deadline
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(250)),
                    );
                }
            })();
            cli.cleanup(&[
                "delete",
                "job",
                &id,
                "--ignore-not-found",
                "--cascade=foreground",
                "--wait=false",
            ])?;
            result?
        }
        _ => bail!("Unknown sandbox backend"),
    };
    Ok(if output.is_empty() {
        "(no output)".into()
    } else {
        output
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deny_all_is_exclusive() {
        let deny = json!({"spec":{"podSelector":{},"policyTypes":["Egress","Ingress"]}});
        let mut allow = deny.clone();
        allow["spec"]["egress"] = json!([{}]);
        assert!(deny_only(&json!({"items":[deny]})));
        for items in [json!([]), json!([allow]), json!([deny, allow])] {
            assert!(!deny_only(&json!({"items":items})))
        }
    }
    #[test]
    fn rejects_invalid_requests() {
        let config = json!({"image":"node:24-bookworm-slim"});
        for args in [
            json!({"script":""}),
            json!({"script":"x".repeat(16385)}),
            json!({"script":"1","image":"other"}),
        ] {
            assert!(
                execute(&config, "sandbox_exec", &args, "key")
                    .unwrap_err()
                    .to_string()
                    .contains("Expected sandbox_exec")
            );
        }
        let args = json!({"script":"1"});
        assert!(execute(&config, "browse", &args, "key").is_err());
        for (k, v) in [
            ("timeout", json!(31)),
            ("docker_socket", json!("tcp://remote")),
        ] {
            let mut c = config.clone();
            c[k] = v;
            assert!(
                execute(&c, "sandbox_exec", &args, "key")
                    .unwrap_err()
                    .to_string()
                    .contains(if k == "timeout" { "timeout" } else { "socket" })
            )
        }
    }
    #[test]
    fn bounded_merged_output_and_deadline() {
        let cli = Cli {
            program: "sh",
            prefix: vec!["-c"],
            deadline: Instant::now() + Duration::from_secs(2),
        };
        assert_eq!(
            cli.run(
                &[r#"IFS= read -r line && printf '%s' "$line" && printf err >&2"#],
                "input\n",
                8
            )
            .unwrap(),
            "inputerr"
        );
        assert!(
            cli.run(&["printf 12345"], "", 4)
                .unwrap_err()
                .to_string()
                .contains("exceeded")
        );
        let cli = Cli {
            deadline: Instant::now() + Duration::from_millis(100),
            ..cli
        };
        assert!(
            cli.run(&["while :; do :; done"], "", 8)
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }
    #[test]
    fn gvisor_job_is_isolated() {
        let j = job("sample", "ns", "node", "gvisor", "1", 12);
        let pod = &j["spec"]["template"]["spec"];
        assert_eq!(pod["runtimeClassName"], "gvisor");
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["securityContext"]["runAsUser"], 65532);
        assert_eq!(pod["containers"][0]["imagePullPolicy"], "Never");
        assert_eq!(
            pod["containers"][0]["securityContext"]["capabilities"]["drop"],
            json!(["ALL"])
        );
    }
    #[test]
    #[ignore = "requires TEST_DOCKER_SOCKET and a preloaded Node image"]
    fn docker_isolation_and_limits() -> Result<()> {
        let socket = std::env::var("TEST_DOCKER_SOCKET")?;
        let image = std::env::var("TEST_SANDBOX_IMAGE").unwrap_or("node:24-bookworm-slim".into());
        let run = |script: &str, timeout: u64| {
            execute(
                &json!({"docker_socket":socket,"image":image,"timeout":timeout}),
                "sandbox_exec",
                &json!({"script":script}),
                "fixture",
            )
        };
        assert_eq!(
            run(
                r#"const fs=require('fs'), assert=require('assert');
assert.equal(process.getuid(),65532);
assert.deepEqual(Object.keys(require('os').networkInterfaces()),['lo']);
assert(!process.env.AWS_ACCESS_KEY_ID && !fs.existsSync('/var/run/docker.sock'));
fs.writeFileSync('/tmp/result','isolated');console.log(fs.readFileSync('/tmp/result','utf8'));"#,
                15
            )?,
            "isolated\n"
        );
        assert_eq!(run("void 0", 15)?, "(no output)");
        assert!(
            run("console.log('x'.repeat(9000))", 15)
                .unwrap_err()
                .to_string()
                .contains("exceeded")
        );
        assert!(
            run("for(;;){}", 1)
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
        Ok(())
    }
}
