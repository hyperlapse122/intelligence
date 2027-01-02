//! Stage the Cloudflare migrations without replacing previously generated SQL.
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

fn stage(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let versions: Vec<_> = intelligence_database::d1_migrations()
        .into_iter()
        .enumerate()
        .map(|(index, (version, sql))| (dir.join(format!("{:04}_{version}.sql", index + 1)), sql))
        .collect();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sql"))
            && (versions.iter().all(|(known, _)| *known != path) || !entry.file_type()?.is_file())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Unexpected migration {}. Use a clean staging directory.",
                    path.display()
                ),
            ));
        }
    }
    versions
        .iter()
        .try_for_each(|(path, sql)| write(dir, path, sql))
}

fn write(dir: &Path, path: &Path, sql: &str) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(sql.as_bytes())?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::read(path)? == sql.as_bytes() {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Migration {} differs from the released version. Original file preserved.",
                        path.display()
                    ),
                ))
            }
        }
        Err(err) => Err(err.error),
    }
}

fn main() -> io::Result<()> {
    let dir = std::env::args_os().nth(1).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a migration directory",
        )
    })?;
    stage(Path::new(&dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staging_is_repeatable_and_preserves_conflicting_files() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        stage(dir)?;
        stage(dir)?;
        let file = fs::read_dir(dir)?.next().unwrap()?.path();
        fs::write(&file, "changed")?;
        assert_eq!(stage(dir).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read_to_string(file)?, "changed");
        Ok(())
    }
    #[test]
    fn stale_migration_blocks_staging() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        fs::write(tmp.path().join("0001_harness.sql"), "old")?;
        assert_eq!(
            stage(tmp.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_dir(tmp.path())?.count(), 1);
        Ok(())
    }
}
