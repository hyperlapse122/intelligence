use crate::python_json;
use intelligence_database::{
    orm::{DatabaseConnection, DatabaseTransaction},
    sqlite_connection,
    storage::{begin_write, files as repository},
};
use sha2::{Digest, Sha256};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::{collections::BTreeSet, str::FromStr, time::Duration};

pub struct Files {
    db: DatabaseConnection,
    paths: BTreeSet<String>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub revision: i64,
    pub value: Option<String>,
}
impl Files {
    pub async fn open(
        path: &str,
        paths: impl IntoIterator<Item = String>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let paths: BTreeSet<String> = paths.into_iter().collect();
        if paths.len() > 128
            || paths.iter().any(|p| {
                p.is_empty()
                    || p.len() > 200
                    || p.chars().any(|c| c == '\\' || c == ':' || c.is_control())
                    || p.split('/').any(|s| s.is_empty() || s == "." || s == "..")
            })
        {
            return Err("Invalid file paths".into());
        }
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::from_str(path)?
                .create_if_missing(true)
                .busy_timeout(Duration::from_secs(10)),
        )
        .await?;
        intelligence_database::sqlite(&pool).await?;
        Ok(Self {
            db: sqlite_connection(&pool),
            paths,
        })
    }
    fn allowed(&self, path: &str) -> Result<(), Box<dyn std::error::Error>> {
        if !self.paths.contains(path) {
            return Err("Path unavailable".into());
        }
        Ok(())
    }
    pub async fn read(&self, path: &str) -> Result<Entry, Box<dyn std::error::Error>> {
        self.allowed(path)?;
        let (revision, value) = repository::latest(&self.db, path).await?;
        Ok(Entry { revision, value })
    }
    pub async fn restore(
        &self,
        path: &str,
        revision: i64,
        source: i64,
        operation: &str,
    ) -> Result<i64, Box<dyn std::error::Error>> {
        self.allowed(path)?;
        if revision < 0
            || source < 1
            || operation.trim().is_empty()
            || operation.len() > 1024
            || operation.starts_with("\0batch:")
        {
            return Err("Invalid file request".into());
        }
        let args = format!(
            "{{\"path\": {}, \"revision\": {}, \"source\": {}}}",
            python_json(path),
            python_json(&revision.to_string()),
            python_json(&source.to_string())
        );
        let digest = hex::encode(Sha256::digest(format!(
            "[{}, {}]",
            python_json("file_restore"),
            args
        )));
        let tx = begin_write(&self.db).await?;
        if repository::batch(&tx, operation).await?.is_some() {
            return Err("Operation key conflict".into());
        }
        if let Some(row) = repository::version_by_operation(&tx, operation).await? {
            if row.digest != digest {
                return Err("Operation key conflict".into());
            }
            return Ok(row.revision);
        }
        let (current, _) = repository::latest(&tx, path).await?;
        if current != revision {
            return Err("Stale revision".into());
        }
        let value = repository::checkpoint(&tx, path, source).await?;
        let value = value.ok_or("Checkpoint unavailable")?;
        let next = revision.checked_add(1).ok_or("Invalid revision")?;
        repository::append_version(&tx, path, next, Some(&value), operation, &digest).await?;
        tx.commit().await?;
        Ok(next)
    }
    pub async fn write(
        &self,
        path: &str,
        revision: i64,
        value: Option<&str>,
        operation: &str,
    ) -> Result<i64, Box<dyn std::error::Error>> {
        self.allowed(path)?;
        if revision < 0
            || operation.trim().is_empty()
            || operation.len() > 1024
            || operation.starts_with("\0batch:")
            || value.is_some_and(|s| s.len() > 8192 || s.contains('\0'))
        {
            return Err("Invalid file request".into());
        }
        let name = if value.is_some() {
            "file_write"
        } else {
            "file_delete"
        };
        let args = if let Some(value) = value {
            format!(
                "{{\"path\": {}, \"revision\": {}, \"value\": {}}}",
                python_json(path),
                python_json(&revision.to_string()),
                python_json(value)
            )
        } else {
            format!(
                "{{\"path\": {}, \"revision\": {}}}",
                python_json(path),
                python_json(&revision.to_string())
            )
        };
        let digest = hex::encode(Sha256::digest(format!("[{}, {}]", python_json(name), args)));
        let tx = begin_write(&self.db).await?;
        if repository::batch(&tx, operation).await?.is_some() {
            return Err("Operation key conflict".into());
        }
        if let Some(row) = repository::version_by_operation(&tx, operation).await? {
            if row.digest != digest {
                return Err("Operation key conflict".into());
            }
            return Ok(row.revision);
        }
        let (actual, old) = repository::latest(&tx, path).await?;
        if actual != revision {
            return Err("Stale revision".into());
        }
        if value.is_none() && old.is_none() {
            return Err("Missing file".into());
        }
        let next = revision.checked_add(1).ok_or("Invalid revision")?;
        repository::append_version(&tx, path, next, value, operation, &digest).await?;
        tx.commit().await?;
        Ok(next)
    }
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReviewEdit {
    pub path: String,
    pub revision: i64,
    pub before: Option<String>,
    pub after: Option<String>,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Review {
    tenant: String,
    edits: Vec<ReviewEdit>,
}
impl Files {
    /// Persist an immutable review. Return only the review ID to an approval UI.
    pub async fn stage(
        &self,
        tenant: &str,
        edits: Vec<(String, i64, Option<String>)>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        if tenant.is_empty() || edits.is_empty() || edits.len() > 16 {
            return Err("Invalid selection".into());
        }
        let mut seen = BTreeSet::new();
        let mut reviewed = Vec::new();
        let tx = begin_write(&self.db).await?;
        for (path, revision, after) in edits {
            self.allowed(&path)?;
            if !seen.insert(path.clone())
                || after
                    .as_ref()
                    .is_some_and(|s| s.len() > 8192 || s.contains('\0'))
            {
                return Err("Invalid edit".into());
            }
            let (actual, before) = repository::latest(&tx, &path).await?;
            if actual != revision {
                return Err("Stale revision".into());
            }
            if before == after {
                return Err("No change".into());
            }
            reviewed.push(ReviewEdit {
                path,
                revision,
                before,
                after,
            });
        }
        let raw = serde_json::to_string(&Review {
            tenant: tenant.into(),
            edits: reviewed,
        })?;
        let id = hex::encode(Sha256::digest(raw.as_bytes()));
        repository::insert_review(&tx, &id, raw).await?;
        tx.commit().await?;
        Ok(id)
    }
    /// Apply the approved stored review, rechecking every selected revision.
    pub async fn apply_review(
        &self,
        tenant: &str,
        id: &str,
        operation: &str,
    ) -> Result<std::collections::BTreeMap<String, i64>, Box<dyn std::error::Error>> {
        if tenant.is_empty()
            || operation.trim().is_empty()
            || operation.len() > 1024
            || operation.starts_with("\0batch:")
            || operation.contains('\0')
        {
            return Err("Invalid operation".into());
        }
        let tx = begin_write(&self.db).await?;
        let raw = repository::review(&tx, id).await?;
        if hex::encode(Sha256::digest(raw.as_bytes())) != id {
            return Err("Invalid review".into());
        }
        let value: serde_json::Value = serde_json::from_str(&raw)?;
        let mut selected = Vec::<ReviewEdit>::new();
        let review: Review = if value.get("kind").is_some() {
            if value["kind"] != "draft" || value["tenant"].as_str() != Some(tenant) {
                return Err("Wrong review scope".into());
            }
            let files = value["files"].as_object().ok_or("Invalid review files")?;
            let changes = value["edits"].as_object().ok_or("Invalid review edits")?;
            if files.is_empty()
                || files.len() > 16
                || changes.is_empty()
                || changes.keys().any(|p| !files.contains_key(p))
            {
                return Err("Invalid review".into());
            }
            let results = value["results"].as_object().ok_or("Invalid checks")?;
            if results.values().any(|group| {
                group
                    .as_object()
                    .is_none_or(|g| g.values().any(|v| v.as_bool() != Some(true)))
            }) {
                return Err("Check failed".into());
            }
            let mut edits = Vec::new();
            for (path, entry) in files {
                self.allowed(path)?;
                let revision = entry["revision"]
                    .as_str()
                    .ok_or("Invalid revision")?
                    .parse::<i64>()?;
                let before = match &entry["value"] {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(v) => Some(v.clone()),
                    _ => return Err("Invalid value".into()),
                };
                let after = match changes.get(path) {
                    Some(serde_json::Value::String(v)) => Some(v.clone()),
                    Some(serde_json::Value::Null) => None,
                    Some(_) => return Err("Invalid edit".into()),
                    None => before.clone(),
                };
                let item = ReviewEdit {
                    path: path.clone(),
                    revision,
                    before,
                    after,
                };
                if changes.contains_key(path) {
                    edits.push(item.clone())
                }
                selected.push(item);
            }
            Review {
                tenant: tenant.to_owned(),
                edits,
            }
        } else {
            serde_json::from_value(value)?
        };
        if review.tenant != tenant || review.edits.is_empty() || review.edits.len() > 16 {
            return Err("Wrong review scope".into());
        }
        for entry in &review.edits {
            self.allowed(&entry.path)?;
        }
        if let Some(row) = repository::batch(&tx, operation).await? {
            if row.review != id {
                return Err("Operation key conflict".into());
            }
            let values: serde_json::Value = serde_json::from_str(&row.result)?;
            let values = values.as_object().ok_or("Invalid receipt")?;
            return values
                .iter()
                .map(|(k, v)| {
                    Ok((
                        k.clone(),
                        v.as_i64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                            .ok_or("Invalid revision")?,
                    ))
                })
                .collect();
        }
        if repository::version_by_operation(&tx, operation)
            .await?
            .is_some()
        {
            return Err("Operation key conflict".into());
        }
        for entry in if selected.is_empty() {
            &review.edits
        } else {
            &selected
        } {
            self.allowed(&entry.path)?;
            let (revision, value) = repository::latest(&tx, &entry.path).await?;
            if revision != entry.revision || value != entry.before {
                return Err("Stale revision".into());
            }
        }
        let mut result = std::collections::BTreeMap::new();
        for entry in &review.edits {
            let revision = entry.revision.checked_add(1).ok_or("Invalid revision")?;
            let key = format!(
                "\0batch:[{}, {}]",
                python_json(operation),
                python_json(&entry.path)
            );
            repository::append_version(
                &tx,
                &entry.path,
                revision,
                entry.after.as_deref(),
                &key,
                id,
            )
            .await?;
            result.insert(entry.path.clone(), revision);
        }
        repository::insert_batch(&tx, operation, id, serde_json::to_string(&result)?).await?;
        tx.commit().await?;
        Ok(result)
    }
}
/// Execute a previously authorized file action against its configured tenant store.
pub async fn execute(
    config: &serde_json::Value,
    name: &str,
    args: &serde_json::Value,
    key: &str,
) -> anyhow::Result<String> {
    use anyhow::{anyhow, ensure};
    ensure!(
        !key.trim().is_empty() && key.len() <= 1024 && !key.starts_with("\0batch:"),
        "Invalid operation"
    );
    let database = config["files"]
        .as_str()
        .ok_or_else(|| anyhow!("Missing file store"))?;
    ensure!(
        std::path::Path::new(database).is_absolute(),
        "Expected an absolute file store path"
    );
    let raw = config["file_paths"]
        .as_array()
        .ok_or_else(|| anyhow!("Missing file grants"))?;
    ensure!(raw.len() <= 128, "Too many grants");
    let paths = raw
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("Invalid file path"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let files = Files::open(&format!("sqlite://{database}"), paths)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let fields: Vec<&str> = match name {
        "file_list" => vec![],
        "file_read" => vec!["path"],
        "file_write" => vec!["path", "revision", "value"],
        "file_restore" => vec!["path", "revision", "source"],
        "file_delete" => vec!["path", "revision"],
        _ => return Err(anyhow!("Unknown file tool")),
    };
    let object = args
        .as_object()
        .ok_or_else(|| anyhow!("Expected file arguments"))?;
    ensure!(
        object.len() == fields.len()
            && fields
                .iter()
                .all(|k| object.get(*k).is_some_and(|v| v.is_string())),
        "Invalid file arguments"
    );
    let value = if name == "file_list" {
        let mut rows = Vec::new();
        for path in &files.paths {
            let entry = files.read(path).await.map_err(|e| anyhow!("{e}"))?;
            rows.push(serde_json::json!({"path":path,"revision":entry.revision.to_string()}));
        }
        serde_json::json!(rows)
    } else {
        let path = args["path"].as_str().unwrap();
        if name == "file_read" {
            let entry = files.read(path).await.map_err(|e| anyhow!("{e}"))?;
            serde_json::json!({"path":path,"revision":entry.revision.to_string(),"value":entry.value})
        } else {
            let revision = args["revision"].as_str().unwrap();
            ensure!(
                !revision.is_empty()
                    && (revision == "0"
                        || (!revision.starts_with('0')
                            && revision.bytes().all(|b| b.is_ascii_digit())))
                    && revision.len() <= 18,
                "Invalid revision"
            );
            let revision: i64 = revision.parse()?;
            let next = match name {
                "file_write" => {
                    files
                        .write(path, revision, Some(args["value"].as_str().unwrap()), key)
                        .await
                }
                "file_delete" => files.write(path, revision, None, key).await,
                "file_restore" => {
                    let source = args["source"].as_str().unwrap();
                    ensure!(
                        !source.starts_with('0')
                            && !source.is_empty()
                            && source.len() <= 18
                            && source.bytes().all(|b| b.is_ascii_digit()),
                        "Invalid source"
                    );
                    files.restore(path, revision, source.parse()?, key).await
                }
                _ => unreachable!(),
            }
            .map_err(|e| anyhow!("{e}"))?;
            serde_json::json!({"path":path,"revision":next.to_string()})
        }
    };
    Ok(serde_json::to_string(&value)?)
}

/// Extract bounded visible document text. Archive paths and expanded sizes are checked before parsing.
pub fn extract_text(filename: &str, data: &[u8]) -> anyhow::Result<String> {
    use anyhow::{anyhow, ensure};
    use std::io::{Cursor, Read};
    ensure!(data.len() <= 2 * 1024 * 1024, "Invalid document");
    let extension = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if ["txt", "md", "csv", "tsv", "json"].contains(&extension.as_str()) {
        let text = std::str::from_utf8(data)?.trim_start_matches('\u{feff}');
        ensure!(
            text.len() <= 8192 && !text.contains('\0'),
            "Invalid or oversized text"
        );
        return Ok(text.to_owned());
    }
    ensure!(
        extension == "docx" || extension == "xlsx",
        "Unsupported file type"
    );
    let mut archive = zip::ZipArchive::new(Cursor::new(data))?;
    ensure!(archive.len() <= 256, "Too many archive entries");
    let mut names = BTreeSet::new();
    let mut size = 0u64;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        ensure!(
            names.insert(entry.name().to_owned())
                && !entry.encrypted()
                && !entry.name().contains('\\')
                && !entry.name().starts_with('/')
                && !entry.name().split('/').any(|p| p == ".."),
            "Invalid archive path"
        );
        ensure!(
            matches!(
                entry.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            ),
            "Unsupported compression"
        );
        size = size
            .checked_add(entry.size())
            .ok_or_else(|| anyhow!("Archive overflow"))?;
        ensure!(size <= 8_388_608, "Archive too large");
    }
    let mut consumed = BTreeSet::new();
    let mut xml = |path: &str| -> anyhow::Result<String> {
        ensure!(consumed.insert(path.to_owned()), "Duplicate XML access");
        let mut entry = archive.by_name(path)?;
        let mut text = String::new();
        entry.read_to_string(&mut text)?;
        ensure!(
            !text.contains("<!DOCTYPE") && !text.contains('\0'),
            "Invalid XML"
        );
        Ok(text.trim_start_matches('\u{feff}').to_owned())
    };
    let parse = |text: &str, root: &str| -> anyhow::Result<()> {
        let doc = roxmltree::Document::parse(text)?;
        ensure!(
            doc.root_element().tag_name().name() == root,
            "Invalid XML root"
        );
        let mut count = 0usize;
        for node in doc.descendants() {
            count += 1;
            ensure!(
                count <= 100_000 && node.ancestors().count() <= 65,
                "XML too complex"
            );
        }
        Ok(())
    };
    let mut lines = Vec::<String>::new();
    if extension == "docx" {
        let text = xml("word/document.xml")?;
        parse(&text, "document")?;
        let doc = roxmltree::Document::parse(&text)?;
        let body = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name("body"))
            .ok_or_else(|| anyhow!("Missing body"))?;
        let mut result = String::new();
        for node in body.descendants().filter(|n| n.is_element()) {
            match node.tag_name().name() {
                "p" if !result.is_empty() => result.push('\n'),
                "t" => result.push_str(node.text().unwrap_or("")),
                "tab" => result.push('\t'),
                "br" => result.push('\n'),
                _ => (),
            }
            ensure!(result.len() <= 8192, "Oversized document");
        }
        return Ok(result);
    }
    let workbook = xml("xl/workbook.xml")?;
    parse(&workbook, "workbook")?;
    let rels = xml("xl/_rels/workbook.xml.rels")?;
    parse(&rels, "Relationships")?;
    let doc = roxmltree::Document::parse(&workbook)?;
    let relationships = roxmltree::Document::parse(&rels)?;
    let mut targets = std::collections::BTreeMap::new();
    for rel in relationships
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("Relationship"))
    {
        ensure!(
            rel.attribute("TargetMode").unwrap_or("Internal") == "Internal",
            "External relationship"
        );
        let id = rel
            .attribute("Id")
            .ok_or_else(|| anyhow!("Missing relationship ID"))?;
        let target = rel
            .attribute("Target")
            .ok_or_else(|| anyhow!("Missing relationship target"))?;
        ensure!(
            targets.insert(id, target).is_none(),
            "Duplicate relationship"
        );
    }
    let mut strings = Vec::new();
    if names.contains("xl/sharedStrings.xml") {
        let text = xml("xl/sharedStrings.xml")?;
        parse(&text, "sst")?;
        let strings_doc = roxmltree::Document::parse(&text)?;
        for si in strings_doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("si"))
        {
            ensure!(strings.len() < 4096, "Too many strings");
            strings.push(
                si.descendants()
                    .filter(|n| n.has_tag_name("t"))
                    .map(|n| n.text().unwrap_or(""))
                    .collect::<String>(),
            );
        }
    }
    let sheets: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("sheet") && n.parent().is_some_and(|p| p.has_tag_name("sheets")))
        .collect();
    ensure!(!sheets.is_empty() && sheets.len() <= 32, "Invalid sheets");
    for sheet in sheets {
        if sheet.attribute("state").unwrap_or("visible") != "visible" {
            continue;
        }
        let name = sheet
            .attribute("name")
            .ok_or_else(|| anyhow!("Missing sheet name"))?;
        let id = sheet
            .attributes()
            .find(|a| a.name() == "id")
            .ok_or_else(|| anyhow!("Missing sheet ID"))?
            .value();
        let target = targets
            .get(id)
            .ok_or_else(|| anyhow!("Unknown relationship"))?;
        let path = if let Some(path) = target.strip_prefix('/') {
            path.to_owned()
        } else {
            format!("xl/{target}")
        };
        let file = path
            .strip_prefix("xl/worksheets/")
            .ok_or_else(|| anyhow!("Invalid sheet path"))?;
        ensure!(
            file.ends_with(".xml")
                && file
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'),
            "Invalid sheet path"
        );
        lines.push(format!("[{name}]"));
        let text = xml(&path)?;
        parse(&text, "worksheet")?;
        let sheet_doc = roxmltree::Document::parse(&text)?;
        for row in sheet_doc.descendants().filter(|n| {
            n.has_tag_name("row") && n.parent().is_some_and(|p| p.has_tag_name("sheetData"))
        }) {
            if !["0", "false"].contains(&row.attribute("hidden").unwrap_or("0")) {
                continue;
            }
            for cell in row.children().filter(|n| n.has_tag_name("c")) {
                if cell.children().any(|n| n.has_tag_name("f")) {
                    continue;
                }
                let address = cell
                    .attribute("r")
                    .ok_or_else(|| anyhow!("Missing cell address"))?;
                let letters = address.bytes().take_while(u8::is_ascii_uppercase).count();
                ensure!(
                    (1..=3).contains(&letters)
                        && address.len() > letters
                        && address.len() - letters <= 7
                        && !address[letters..].starts_with('0')
                        && address[letters..].bytes().all(|b| b.is_ascii_digit()),
                    "Invalid address"
                );
                let kind = cell.attribute("t").unwrap_or("");
                let mut value = cell
                    .children()
                    .find(|n| n.has_tag_name("v"))
                    .and_then(|n| n.text())
                    .unwrap_or("")
                    .to_owned();
                if kind == "s" {
                    value = strings
                        .get(value.parse::<usize>()?)
                        .ok_or_else(|| anyhow!("Invalid string index"))?
                        .clone()
                }
                if kind == "inlineStr" {
                    value = cell
                        .descendants()
                        .filter(|n| n.has_tag_name("is"))
                        .flat_map(|n| n.descendants().filter(|n| n.has_tag_name("t")))
                        .map(|n| n.text().unwrap_or(""))
                        .collect()
                }
                if !value.is_empty() {
                    lines.push(format!("{address} {value}"));
                }
                ensure!(
                    lines.iter().map(|s| s.len() + 1).sum::<usize>() <= 8193,
                    "Oversized spreadsheet"
                );
            }
        }
    }
    let out = lines.join("\n");
    ensure!(out.len() <= 8192, "Oversized document");
    Ok(out)
}

fn legacy_json(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::String(s) => python_json(s),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(legacy_json).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(o) => {
            let mut keys: Vec<_> = o.keys().collect();
            keys.sort();
            format!(
                "{{{}}}",
                keys.iter()
                    .map(|k| format!("{}: {}", python_json(k), legacy_json(&o[*k])))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    }
}
impl Files {
    async fn store_review(
        tx: &DatabaseTransaction,
        record: &serde_json::Value,
    ) -> anyhow::Result<String> {
        let raw = legacy_json(record);
        let id = hex::encode(Sha256::digest(raw.as_bytes()));
        repository::insert_review(tx, &id, raw).await?;
        Ok(id)
    }
    async fn snapshot(
        &self,
        tx: &DatabaseTransaction,
        tenant: &str,
        revisions: &serde_json::Map<String, serde_json::Value>,
        checks: &serde_json::Map<String, serde_json::Value>,
    ) -> anyhow::Result<serde_json::Value> {
        use anyhow::{anyhow, ensure};
        ensure!(
            !tenant.is_empty()
                && !revisions.is_empty()
                && revisions.len() <= 16
                && checks.keys().all(|k| revisions.contains_key(k)),
            "Invalid selection"
        );
        let mut files = serde_json::Map::new();
        for (path, version) in revisions {
            self.allowed(path).map_err(|e| anyhow!("{e}"))?;
            let version = version
                .as_str()
                .ok_or_else(|| anyhow!("Invalid revision"))?;
            let (revision, value) = repository::latest(tx, path).await?;
            ensure!(revision.to_string() == version, "Stale revision");
            if let Some(checks) = checks.get(path) {
                let checks = checks.as_array().ok_or_else(|| anyhow!("Invalid checks"))?;
                ensure!(
                    checks.len() <= 3
                        && checks
                            .iter()
                            .all(|c| ["nonempty", "json", "no-trailing-space"]
                                .contains(&c.as_str().unwrap_or(""))),
                    "Invalid checks"
                );
            }
            files.insert(
                path.clone(),
                serde_json::json!({"path":path,"revision":version,"value":value}),
            );
        }
        Ok(serde_json::json!({"tenant":tenant,"files":files,"checks":checks}))
    }
    pub async fn select_files(
        &self,
        tenant: &str,
        revisions: &serde_json::Value,
        checks: &serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        use anyhow::anyhow;
        let tx = begin_write(&self.db).await?;
        let mut record = self
            .snapshot(
                &tx,
                tenant,
                revisions
                    .as_object()
                    .ok_or_else(|| anyhow!("Invalid revisions"))?,
                checks
                    .as_object()
                    .ok_or_else(|| anyhow!("Invalid checks"))?,
            )
            .await?;
        record["kind"] = serde_json::json!("selection");
        let id = Self::store_review(&tx, &record).await?;
        tx.commit().await?;
        record["id"] = serde_json::json!(id);
        Ok(record)
    }
    async fn load_review(
        &self,
        tx: &DatabaseTransaction,
        tenant: &str,
        id: &str,
        kind: &str,
    ) -> anyhow::Result<serde_json::Value> {
        use anyhow::{anyhow, ensure};
        let raw = repository::review(tx, id).await?;
        ensure!(
            hex::encode(Sha256::digest(raw.as_bytes())) == id,
            "Invalid review"
        );
        let record: serde_json::Value = serde_json::from_str(&raw)?;
        ensure!(
            record["tenant"].as_str() == Some(tenant) && record["kind"].as_str() == Some(kind),
            "Wrong review scope"
        );
        for path in record["files"]
            .as_object()
            .ok_or_else(|| anyhow!("Invalid files"))?
            .keys()
        {
            self.allowed(path).map_err(|e| anyhow!("{e}"))?;
        }
        Ok(record)
    }
    async fn draft(
        &self,
        tx: &DatabaseTransaction,
        mut snapshot: serde_json::Value,
        edits: &serde_json::Map<String, serde_json::Value>,
        action: &str,
    ) -> anyhow::Result<serde_json::Value> {
        use anyhow::{anyhow, ensure};
        let files = snapshot["files"]
            .as_object()
            .ok_or_else(|| anyhow!("Invalid snapshot"))?;
        ensure!(
            !edits.is_empty() && edits.keys().all(|k| files.contains_key(k)),
            "Unselected file"
        );
        let mut diffs = serde_json::Map::new();
        for (path, value) in edits {
            ensure!(
                value.is_string() || (value.is_null() && action == "move"),
                "Invalid value"
            );
            if let Some(text) = value.as_str() {
                ensure!(text.len() <= 8192 && !text.contains('\0'), "Invalid value")
            }
            ensure!(&files[path]["value"] != value, "No change");
            let before = files[path]["value"].as_str().unwrap_or("");
            let after = value.as_str().unwrap_or("");
            let diff = similar::TextDiff::from_lines(before, after)
                .unified_diff()
                .header(path, path)
                .to_string();
            diffs.insert(path.clone(), serde_json::json!(diff));
        }
        let mut results = serde_json::Map::new();
        for (path, names) in snapshot["checks"]
            .as_object()
            .ok_or_else(|| anyhow!("Invalid checks"))?
        {
            let text = edits.get(path).unwrap_or(&files[path]["value"]).as_str();
            let mut result = serde_json::Map::new();
            for name in names.as_array().ok_or_else(|| anyhow!("Invalid checks"))? {
                let name = name.as_str().ok_or_else(|| anyhow!("Invalid check"))?;
                let passed = match name {
                    "nonempty" => text.is_some_and(|s| !s.trim().is_empty()),
                    "json" => {
                        text.is_some_and(|s| serde_json::from_str::<serde_json::Value>(s).is_ok())
                    }
                    "no-trailing-space" => {
                        text.is_some_and(|s| s.lines().all(|line| line == line.trim_end()))
                    }
                    _ => return Err(anyhow!("Unknown check")),
                };
                result.insert(name.into(), serde_json::json!(passed));
            }
            results.insert(path.clone(), serde_json::json!(result));
        }
        snapshot["kind"] = serde_json::json!("draft");
        snapshot["action"] = serde_json::json!(action);
        snapshot["edits"] = serde_json::json!(edits);
        snapshot["diffs"] = serde_json::json!(diffs);
        snapshot["results"] = serde_json::json!(results);
        let id = Self::store_review(tx, &snapshot).await?;
        snapshot["id"] = serde_json::json!(id);
        Ok(snapshot)
    }
    pub async fn stage_draft(
        &self,
        tenant: &str,
        selection: &str,
        edits: &serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        use anyhow::{anyhow, ensure};
        let tx = begin_write(&self.db).await?;
        let snapshot = self
            .load_review(&tx, tenant, selection, "selection")
            .await?;
        for (path, entry) in snapshot["files"]
            .as_object()
            .ok_or_else(|| anyhow!("Invalid snapshot"))?
        {
            let (revision, value) = repository::latest(&tx, path).await?;
            ensure!(
                entry["revision"].as_str() == Some(revision.to_string().as_str())
                    && entry["value"] == serde_json::json!(value),
                "Stale revision"
            );
        }
        let result = self
            .draft(
                &tx,
                snapshot,
                edits.as_object().ok_or_else(|| anyhow!("Invalid edits"))?,
                "replace",
            )
            .await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn stage_move(
        &self,
        tenant: &str,
        source: &str,
        destination: &str,
        source_revision: &str,
        destination_revision: &str,
    ) -> anyhow::Result<serde_json::Value> {
        use anyhow::{anyhow, ensure};
        ensure!(source != destination, "Invalid move");
        let tx = begin_write(&self.db).await?;
        let revisions =
            serde_json::json!({source:source_revision,destination:destination_revision});
        let snapshot = self
            .snapshot(
                &tx,
                tenant,
                revisions.as_object().unwrap(),
                &serde_json::Map::new(),
            )
            .await?;
        let value = snapshot["files"][source]["value"]
            .as_str()
            .ok_or_else(|| anyhow!("Missing source"))?
            .to_owned();
        ensure!(
            snapshot["files"][destination]["value"].is_null(),
            "Occupied destination"
        );
        let edits = serde_json::json!({source:null,destination:value});
        let result = self
            .draft(&tx, snapshot, edits.as_object().unwrap(), "move")
            .await?;
        tx.commit().await?;
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn approved_tool_contract_executes_and_limits_grants() {
        let path = std::env::temp_dir().join(format!("files-contract-{}.db", std::process::id()));
        let config = serde_json::json!({"files":path,"file_paths":["note"]});
        // Use individual calls to retain independent idempotency keys.
        let written = execute(
            &config,
            "file_write",
            &serde_json::json!({"path":"note","revision":"0","value":"hello"}),
            "write",
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&written).unwrap()["revision"],
            "1"
        );
        let got = execute(
            &config,
            "file_read",
            &serde_json::json!({"path":"note"}),
            "read",
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&got).unwrap()["value"],
            "hello"
        );
        assert!(
            execute(
                &config,
                "file_read",
                &serde_json::json!({"path":"other"}),
                "read"
            )
            .await
            .is_err()
        );
        assert!(
            execute(
                &config,
                "file_write",
                &serde_json::json!({"path":"note","revision":"1","value":"x","extra":"bad"}),
                "op"
            )
            .await
            .is_err()
        );
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn office_extracts_visible_cells_and_rejects_unsafe_archives() {
        use std::io::{Cursor, Write};
        let build = |parts: Vec<(&str, &str)>| {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (name, content) in parts {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(content.as_bytes()).unwrap();
            }
            zip.finish().unwrap().into_inner()
        };
        let doc = build(vec![(
            "word/document.xml",
            r#"<w:document xmlns:w="word"><w:body><w:p><w:t>Hello</w:t><w:tab/><w:t>world</w:t></w:p></w:body></w:document>"#,
        )]);
        assert_eq!(extract_text("a.docx", &doc).unwrap(), "Hello\tworld");
        let sheet = build(vec![
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="rel"><sheets><sheet name="Sheet" r:id="r1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="r1" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row><c r="A1" t="inlineStr"><is><t>value</t></is></c><c r="B1"><f>2+2</f><v>4</v></c></row><row hidden="1"><c r="A2"><v>secret</v></c></row></sheetData></worksheet>"#,
            ),
        ]);
        assert_eq!(extract_text("a.xlsx", &sheet).unwrap(), "[Sheet]\nA1 value");
        assert!(extract_text("a.docx", &build(vec![("../unsafe", "bad")])).is_err());
        assert!(
            extract_text(
                "a.docx",
                &build(vec![("word/document.xml", "<!DOCTYPE x><document/>")])
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn selection_draft_checks_and_move() {
        let f = Files::open("sqlite::memory:", ["a".into(), "b".into()])
            .await
            .unwrap();
        f.write("a", 0, Some("hello"), "start").await.unwrap();
        let selected = f
            .select_files(
                "tenant",
                &serde_json::json!({"a":"1"}),
                &serde_json::json!({"a":["nonempty"]}),
            )
            .await
            .unwrap();
        let selection = selected["id"].as_str().unwrap();
        assert_eq!(
            selection,
            "5eba7e813d0e8c6ab6b1bc30faa6ddaad535339f2f3ca41085d2a5befec68afa"
        );
        assert!(
            f.stage_draft("other", selection, &serde_json::json!({"a":"new"}))
                .await
                .is_err()
        );
        let empty = f
            .stage_draft("tenant", selection, &serde_json::json!({"a":""}))
            .await
            .unwrap();
        assert!(
            f.apply_review("tenant", empty["id"].as_str().unwrap(), "fail")
                .await
                .is_err()
        );
        let draft = f
            .stage_draft("tenant", selection, &serde_json::json!({"a":"new"}))
            .await
            .unwrap();
        f.apply_review("tenant", draft["id"].as_str().unwrap(), "apply")
            .await
            .unwrap();
        assert!(
            f.stage_draft("tenant", selection, &serde_json::json!({"a":"later"}))
                .await
                .is_err()
        );
        let move_review = f.stage_move("tenant", "a", "b", "2", "0").await.unwrap();
        let id = move_review["id"].as_str().unwrap();
        f.apply_review("tenant", id, "move").await.unwrap();
        assert_eq!(f.read("b").await.unwrap().value.as_deref(), Some("new"));
    }
    #[tokio::test]
    async fn applies_python_draft_and_replays_python_receipt() {
        let f = Files::open("sqlite::memory:", ["a".into(), "b".into()])
            .await
            .unwrap();
        f.write("a", 0, Some("hello"), "start").await.unwrap();
        let raw = r#"{"action": "replace", "checks": {"a": ["nonempty"]}, "diffs": {}, "edits": {"a": "new"}, "files": {"a": {"path": "a", "revision": "1", "value": "hello"}, "b": {"path": "b", "revision": "0", "value": null}}, "kind": "draft", "results": {"a": {"nonempty": true}}, "tenant": "tenant"}"#;
        let id = hex::encode(Sha256::digest(raw));
        sqlx::query("INSERT INTO file_reviews VALUES(?,?)")
            .bind(&id)
            .bind(raw)
            .execute(f.db.get_sqlite_connection_pool())
            .await
            .unwrap();
        f.write("b", 0, Some("changed"), "b-write").await.unwrap();
        assert!(f.apply_review("tenant", &id, "stale").await.is_err());
        f.write("b", 1, None, "b-delete").await.unwrap();
        // The revision change still invalidates the pinned, unedited input.
        assert!(f.apply_review("tenant", &id, "stale").await.is_err());
        let receipt = r#"{"a": "2"}"#;
        sqlx::query("INSERT INTO file_batches VALUES(?,?,?)")
            .bind("done")
            .bind(&id)
            .bind(receipt)
            .execute(f.db.get_sqlite_connection_pool())
            .await
            .unwrap();
        assert_eq!(
            f.apply_review("tenant", &id, "done")
                .await
                .unwrap()
                .get("a"),
            Some(&2)
        );
        assert!(f.apply_review("other", &id, "done").await.is_err());
    }
    #[tokio::test]
    async fn reviewed_move_is_atomic_and_rechecks_scope() {
        let f = Files::open("sqlite::memory:", ["a".into(), "b".into()])
            .await
            .unwrap();
        f.write("a", 0, Some("hello"), "start").await.unwrap();
        let id = f
            .stage(
                "tenant",
                vec![("a".into(), 1, None), ("b".into(), 0, Some("hello".into()))],
            )
            .await
            .unwrap();
        assert!(f.apply_review("other", &id, "move").await.is_err());
        let result = f.apply_review("tenant", &id, "move").await.unwrap();
        assert_eq!(result, f.apply_review("tenant", &id, "move").await.unwrap());
        assert_eq!(f.read("a").await.unwrap().value, None);
        assert_eq!(f.read("b").await.unwrap().value.as_deref(), Some("hello"));
        let stale = f
            .stage("tenant", vec![("b".into(), 1, Some("new".into()))])
            .await
            .unwrap();
        f.write("b", 1, Some("other"), "new-write").await.unwrap();
        assert!(f.apply_review("tenant", &stale, "other").await.is_err());
    }
    #[tokio::test]
    async fn failed_batch_insert_rolls_back_and_can_be_retried() {
        let files = Files::open("sqlite::memory:", ["a".into(), "b".into()])
            .await
            .unwrap();
        files
            .write("a", 0, Some("original"), "write")
            .await
            .unwrap();
        let review = files
            .stage(
                "tenant",
                vec![
                    ("a".into(), 1, None),
                    ("b".into(), 0, Some("original".into())),
                ],
            )
            .await
            .unwrap();
        let pool = files.db.get_sqlite_connection_pool();
        sqlx::query(
            "CREATE TRIGGER block_destination BEFORE INSERT ON file_versions
             WHEN NEW.path = 'b' BEGIN SELECT RAISE(ABORT, 'destination blocked'); END",
        )
        .execute(pool)
        .await
        .unwrap();
        let error = files
            .apply_review("tenant", &review, "move")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("destination blocked"));
        assert_eq!(
            files.read("a").await.unwrap(),
            Entry {
                revision: 1,
                value: Some("original".into())
            },
        );
        assert_eq!(
            files.read("b").await.unwrap(),
            Entry {
                revision: 0,
                value: None
            }
        );

        sqlx::query("DROP TRIGGER block_destination")
            .execute(pool)
            .await
            .unwrap();
        let receipt = files.apply_review("tenant", &review, "move").await.unwrap();
        assert_eq!(receipt, [("a".into(), 2), ("b".into(), 1)].into());
    }
    #[tokio::test]
    async fn concurrent_writes_replay_the_same_operation() {
        let path = std::env::temp_dir().join(format!("file-replay-{}.sqlite", std::process::id()));
        let files = Files::open(&format!("sqlite://{}", path.display()), ["note".into()])
            .await
            .unwrap();
        let (first, second) = tokio::join!(
            files.write("note", 0, Some("first"), "operation"),
            files.write("note", 0, Some("first"), "operation"),
        );
        assert_eq!(first.unwrap(), 1);
        assert_eq!(second.unwrap(), 1);
        assert_eq!(files.read("note").await.unwrap().revision, 1);
        files.db.get_sqlite_connection_pool().close().await;
        std::fs::remove_file(path).unwrap();
    }
    #[tokio::test]
    async fn optimistic_and_idempotent_writes() {
        let f = Files::open("sqlite::memory:", ["note".into()])
            .await
            .unwrap();
        assert_eq!(f.write("note", 0, Some("hi"), "key").await.unwrap(), 1);
        let digest: String =
            sqlx::query_scalar("SELECT digest FROM file_versions WHERE operation='key'")
                .fetch_one(f.db.get_sqlite_connection_pool())
                .await
                .unwrap();
        assert_eq!(
            digest,
            "2b643ddef9a59f1cf498dc47a4cf5db70a86acf3d07f99b8c0ef985d584e41f1"
        );
        assert_eq!(f.write("note", 0, Some("hi"), "key").await.unwrap(), 1);
        assert!(f.write("note", 0, Some("no"), "key").await.is_err());
        assert!(f.write("note", 0, Some("hi"), "other").await.is_err());
        assert!(f.read("secret").await.is_err());
        assert_eq!(f.write("note", 1, None, "delete").await.unwrap(), 2);
        assert_eq!(f.restore("note", 2, 1, "restore").await.unwrap(), 3);
        assert_eq!(f.restore("note", 2, 1, "restore").await.unwrap(), 3);
        assert_eq!(
            f.read("note").await.unwrap(),
            Entry {
                revision: 3,
                value: Some("hi".into())
            }
        );
    }
}
