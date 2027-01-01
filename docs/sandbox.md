# Sandbox execution

The runner accepts the `sandbox_exec` tool after explicit operator approval.
The only tool argument is `script`, a JavaScript source string. It runs one
attempt in a disposable container. The operator configures the image and
backend. The model cannot supply either.

## Docker

Use a trusted Linux image with Node.js, util-linux `prlimit`, and GNU `timeout`. Provision it on
the local Docker daemon.
Configure `backend` as `docker` and set `image` to the locally available
image reference. Use an image digest for a fixed environment. The default
daemon socket is `/var/run/docker.sock`. Set `docker_socket` to an absolute
Unix socket path to use a different local daemon. Set `runtime` when your
daemon exposes a separate sandbox runtime.

The container has its own network namespace with loopback only. It runs as
UID 65532, with a read-only root, a bounded temporary filesystem, and no
capabilities, host mounts, or forwarded credentials. Docker runs with an
empty client configuration. The adapter removes the container on exit. An
in-container deadline also stops execution if the client disconnects.

## Kubernetes

Use a dedicated namespace and a gVisor RuntimeClass whose runsc handler
disables networking with `--network=none`. The adapter defaults to the
`gvisor` RuntimeClass name. Set `runtime_class` to the name registered for
this handler. Use a CNI that enforces NetworkPolicy. Configure the runtime
without networking because Kubernetes NetworkPolicy permits node traffic.

Preload the trusted Node.js image with `prlimit` on eligible nodes. Grant the operator's
kubeconfig identity permission to list NetworkPolicies, create, get and
delete Jobs, and read the Jobs' Pods and logs in this namespace. Use a
namespace with exactly one NetworkPolicy, with an empty Pod selector and
both traffic directions denied. The adapter checks the namespace's policies
before creating a Job.

```yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: deny-all
  namespace: intelligence-sandbox
spec:
  podSelector: {}
  policyTypes:
    - Ingress
    - Egress
```

Set `backend` to `kubernetes`, then set `image`, `namespace`, `context`,
and the absolute `kubeconfig` path. Jobs disable service account token
mounting, use a read-only root, and set resource and lifetime limits. The
adapter requests foreground deletion at the end. The Job's TTL also makes
finished Jobs eligible for collection. Kubernetes stores the approved script
in the Job and Pod specification while those objects exist.

## Limits

The adapter accepts 16 KiB of UTF-8 source and returns up to 8 KiB of combined
standard output and error. A successful script with no output returns
`(no output)`. Set `timeout` to a whole number of seconds between
1 and 30. The default is 15 seconds. Kubernetes adds up to 10 seconds for
API operations, and cleanup has a separate five-second request deadline. The
container has 128 MiB of memory, half a CPU, and 16 MiB of temporary storage.

## JavaScript programs

The operator can run a separate Node.js program through `intelligence_integrations::programs::Programs`.
Use a private SQLite connection per tenant and an isolated sandbox image with
Node.js, `prlimit`, and GNU timeout. Pin the image by digest. Runtime configuration and
the tool catalog are part of the persisted approval. A changed configuration
stops a parked program. Changing the contents of a mutable tag is undetectable.

```rust
let programs = intelligence_integrations::programs::Programs::new(
    db, tenant, node_config, serde_json::json!({"file_read": "Read an approved file"}),
).await?;
programs.start("read1", r#"
if (!history.length) return {tool: search("Read")[0], args: {path: "report.txt"}};
return {done: history[0].result};
"#).await?;
let review = programs.advance("read1", intelligence_integrations::sandbox).await?;
```

The guest can search the supplied catalog and consume earlier results. It
returns one proposed tool with final arguments, or a final value. Treat both
as untrusted. No adapter runs in the guest. Review the source and arguments,
validate the target and check current permissions independently. Reserve the
approved dispatch with `programs.claim(&review).await?` and use its `claim`
field as the external operation key. Only the successful claimant may execute.
Record a bounded, sanitized result with `programs.record(&claim, result).await?`, then
call `advance` again. If a recovered review already contains a claim, reconcile
the original operation before recording its outcome. Never redispatch it.

Each step starts a fresh container. Programs allow eight calls, 4 KiB of
source, 4 KiB per serialized proposal and 8 KiB of serialized history. The
whole generated script including catalog must fit the sandbox's 16 KiB limit.
Use only non-sensitive input. The Kubernetes Job command includes the script
and previous results. Cluster administrators may be able to read them.

## Pinned JavaScript plugins

The operator supplies the manifest bytes, source bytes, input object and a
trusted expected SHA-256 digest to `intelligence_integrations::plugins::prepare`. Compute the digest
over the four-byte big-endian manifest length followed by the manifest and
source bytes. Keep the expected digest outside the submitted files.

```json
{"version":1,"name":"scale","input":{"n":"integer"},"output":{"value":"integer"}}
```

The source defines `main(inputs)` and returns an object. Every declared field
is required. The supported types are string, integer and boolean. Unknown
fields, duplicate JSON keys, extra output and changed source are rejected.
Review the generated script and inputs. On approval, pass the
reviewed plan, original four arguments and a closure that calls
`intelligence_integrations::sandbox` with the approved configuration and operation key
to `intelligence_integrations::plugins::execute`. Use the operator receipt journal for replay control.
The plugin runs in the same isolated container as other sandbox jobs.
