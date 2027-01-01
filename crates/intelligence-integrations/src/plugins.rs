//! Digest-pinned JavaScript plugins executed by the caller's isolated Node sandbox.
use super::*;
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u64,
    name: String,
    input: Unique,
    output: Unique,
}
struct Unique(BTreeMap<String, V>);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Unique;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object with unique keys")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut values = BTreeMap::new();
                while let Some((k, v)) = map.next_entry()? {
                    if values.insert(k, v).is_some() {
                        return Err(A::Error::custom("duplicate key"));
                    }
                }
                Ok(Unique(values))
            }
        }
        d.deserialize_map(Object)
    }
}
fn valid(s: &str) -> bool {
    identifier(s, 64) && !s.contains('-') && !s.starts_with(|c: char| c.is_ascii_digit())
}
fn validate(schema: &V, value: &V) -> Result<()> {
    let fields = schema.as_object().context("invalid schema")?;
    ensure!(value.as_object().is_some_and(|v| v.len() == fields.len()));
    for (k, kind) in fields {
        let v = &value[k];
        ensure!(
            match string(kind)? {
                "integer" => v
                    .as_i64()
                    .is_some_and(|n| n.unsigned_abs() <= 9_007_199_254_740_991),
                "boolean" => v.is_boolean(),
                "string" => v.is_string(),
                _ => false,
            },
            "invalid plugin payload"
        )
    }
    Ok(())
}
pub fn digest(manifest: &[u8], source: &[u8]) -> String {
    hex::encode(
        Sha256::new()
            .chain_update((manifest.len() as u32).to_be_bytes())
            .chain_update(manifest)
            .chain_update(source)
            .finalize(),
    )
}
pub fn prepare(manifest: &[u8], source: &[u8], inputs: &V, expected: &str) -> Result<V> {
    ensure!(
        manifest.len() <= 4096
            && (1..=8192).contains(&source.len())
            && digest(manifest, source) == expected
    );
    let spec: Manifest = serde_json::from_slice(manifest)?;
    ensure!(spec.version == 1 && valid(&spec.name));
    for schema in [&spec.input, &spec.output] {
        ensure!(
            schema.0.len() <= 32
                && schema.0.iter().all(|(k, v)| valid(k)
                    && matches!(v.as_str(), Some("integer" | "boolean" | "string")))
        );
    }
    validate(&json!(spec.input.0), inputs)?;
    let payload = inputs.to_string();
    ensure!(payload.len() <= 4096);
    let script = format!(
        "'use strict';\nconst inputs = JSON.parse({});\n{}\nprocess.stdout.write(JSON.stringify(main(inputs)));\n",
        json!(payload),
        std::str::from_utf8(source)?
    );
    ensure!(script.len() <= 16384);
    Ok(json!({"plugin":spec.name,"digest":expected,"script":script,"output":spec.output.0}))
}
pub fn execute(
    reviewed: &V,
    manifest: &[u8],
    source: &[u8],
    inputs: &V,
    expected: &str,
    run: impl FnOnce(&str) -> Result<String>,
) -> Result<V> {
    let plan = prepare(manifest, source, inputs, expected)?;
    ensure!(&plan == reviewed);
    let raw = run(string(&plan["script"])?)?;
    ensure!(raw.len() <= 8192);
    let result = json!(serde_json::from_str::<Unique>(&raw)?.0);
    validate(&plan["output"], &result)?;
    Ok(result)
}
