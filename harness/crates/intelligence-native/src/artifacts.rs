use std::{env, time::Duration};

use super::ToolStore;
use futures_util::TryStreamExt;
use object_store::{
    ObjectStore,
    aws::{AmazonS3, AmazonS3Builder},
    path::Path,
};
use serde_json::Value;
use tokio::time::timeout;

const ARTIFACT_LIMIT: usize = 16_384;
const OBJECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub(super) struct Artifacts {
    s3: Option<AmazonS3>,
}

impl Artifacts {
    pub(super) fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let s3 = match env::var("INTELLIGENCE_S3_BUCKET") {
            Ok(bucket) if !bucket.trim().is_empty() => Some(
                AmazonS3Builder::from_env()
                    .with_bucket_name(bucket)
                    .build()?,
            ),
            Ok(_) => return Err("INTELLIGENCE_S3_BUCKET must specify a bucket name".into()),
            Err(env::VarError::NotPresent) => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Self { s3 })
    }

    pub(super) async fn put(
        &self,
        db: &ToolStore<'_>,
        (run_id, version): (&str, i64),
        key: &str,
        value: Value,
    ) -> Result<(), String> {
        let bytes = value.to_string().into_bytes();
        if bytes.len() > ARTIFACT_LIMIT {
            return Err("Artifact exceeds the size limit".into());
        }
        let (value, object_key) = if let Some(store) = &self.s3 {
            let tenant = db.tenant();
            let path = Path::from(format!(
                "artifacts/tenant-{tenant}/run-{run_id}/{version}.json"
            ));
            timeout(OBJECT_TIMEOUT, store.put(&path, bytes.into()))
                .await
                .map_err(|_| "Artifact storage write timed out")?
                .map_err(storage_error)?;
            (Value::Null, Some(path.to_string()))
        } else {
            (value, None)
        };
        db.put_artifact(key, value, object_key)
            .await
            .map_err(storage_error)?;
        Ok(())
    }

    pub(super) async fn get(&self, db: &ToolStore<'_>, key: &str) -> Result<Option<Value>, String> {
        let record = db.artifact(key).await.map_err(storage_error)?;
        match record {
            None => Ok(None),
            Some((value, None)) => Ok(Some(value)),
            Some((_, Some(object_key))) => {
                let store = self
                    .s3
                    .as_ref()
                    .ok_or("S3 artifact storage is not configured")?;
                let path = Path::parse(object_key).map_err(|_| "Invalid stored artifact path")?;
                timeout(OBJECT_TIMEOUT, read_object(store, &path))
                    .await
                    .map_err(|_| "Artifact storage read timed out")?
                    .map(Some)
            }
        }
    }
}

async fn read_object(store: &dyn ObjectStore, path: &Path) -> Result<Value, String> {
    let result = store.get(path).await.map_err(storage_error)?;
    if result.meta.size > ARTIFACT_LIMIT as u64 {
        return Err("Artifact exceeds the size limit".into());
    }
    let mut stream = result.into_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.try_next().await.map_err(storage_error)? {
        if chunk.len() > ARTIFACT_LIMIT - bytes.len() {
            return Err("Artifact exceeds the size limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid stored artifact value".into())
}

fn storage_error(_: impl std::fmt::Display) -> String {
    "Artifact storage operation failed".into()
}
