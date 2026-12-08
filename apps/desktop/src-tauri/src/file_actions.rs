use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FileAction {
    Open,
    Download,
}

pub(super) fn apply(
    action: FileAction,
    paths: &[PathBuf],
    download_dir: &Path,
) -> Result<Option<String>, String> {
    let first = paths.first().ok_or("This clip has no files")?;
    match action {
        FileAction::Open => {
            let target = if paths.len() == 1 {
                first
            } else {
                first.parent().ok_or("Missing file bundle folder")?
            };
            super::open_in_os(target, false)?;
            Ok(None)
        }
        FileAction::Download => download(paths, first, download_dir)
            .map(|path| Some(path.to_string_lossy().into_owned()))
            .map_err(|error| error.to_string()),
    }
}

fn download(paths: &[PathBuf], first: &Path, folder: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    if paths.len() == 1 && first.is_file() {
        let name = file_name(first)?;
        let mut temp = tempfile::NamedTempFile::new_in(folder)?;
        io::copy(&mut File::open(first)?, &mut temp)?;
        temp.as_file().sync_all()?;
        for index in 0.. {
            let target = destination(folder, Path::new(name), index);
            match temp.persist_noclobber(&target) {
                Ok(_) => return Ok(target),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    temp = error.file;
                }
                Err(error) => return Err(error.error),
            }
        }
    }

    if paths.len() == 1 {
        let target = create_folder(folder, Path::new(file_name(first)?))?;
        return clean_on_error(target, |target| copy_contents(first, target));
    }
    let target = create_folder(folder, Path::new("UniSync files"))?;
    clean_on_error(target, |target| {
        for path in paths {
            copy_entry(path, &target.join(file_name(path)?))?;
        }
        Ok(())
    })
}

fn file_name(path: &Path) -> io::Result<&std::ffi::OsStr> {
    path.file_name()
        .ok_or_else(|| io::Error::other("Missing file name"))
}

fn destination(folder: &Path, name: &Path, index: usize) -> PathBuf {
    if index == 0 {
        return folder.join(name);
    }
    let mut numbered = name.file_stem().unwrap_or_default().to_os_string();
    numbered.push(format!(" ({index})"));
    if let Some(extension) = name.extension() {
        numbered.push(".");
        numbered.push(extension);
    }
    folder.join(numbered)
}

fn create_folder(folder: &Path, name: &Path) -> io::Result<PathBuf> {
    for index in 0.. {
        let target = destination(folder, name, index);
        match fs::create_dir(&target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("the destination name sequence is unbounded")
}

fn clean_on_error(
    target: PathBuf,
    copy: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    if let Err(error) = copy(&target) {
        let _ = fs::remove_dir_all(&target);
        return Err(error);
    }
    Ok(target)
}

fn copy_contents(source: &Path, target: &Path) -> io::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        copy_entry(&entry.path(), &target.join(entry.file_name()))?;
    }
    Ok(())
}

fn copy_entry(source: &Path, target: &Path) -> io::Result<()> {
    let entry = fs::symlink_metadata(source)?.file_type();
    if entry.is_dir() {
        fs::create_dir(target)?;
        copy_contents(source, target)
    } else if entry.is_file() {
        let mut output = File::create_new(target)?;
        io::copy(&mut File::open(source)?, &mut output)?;
        output.sync_all()
    } else {
        Err(io::Error::other("Unsupported entry in file bundle"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_preserves_an_existing_file_and_saves_exact_bytes() {
        let staging = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let name = "README.md";
        let source = staging.path().join(name);
        fs::write(&source, b"synced bytes").unwrap();
        fs::write(folder.path().join(name), b"existing bytes").unwrap();

        let path = download(std::slice::from_ref(&source), &source, folder.path()).unwrap();
        assert_eq!(path, folder.path().join("README (1).md"));
        assert_eq!(fs::read(path).unwrap(), b"synced bytes");
        assert_eq!(
            fs::read(folder.path().join(name)).unwrap(),
            b"existing bytes"
        );
    }

    #[test]
    fn bundle_download_preserves_nested_files_and_empty_folders() {
        let staging = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let tree = staging.path().join("Project");
        let document = staging.path().join("README.md");
        fs::create_dir_all(tree.join("empty")).unwrap();
        fs::write(tree.join("nested.txt"), b"nested bytes").unwrap();
        fs::write(&document, b"synced bytes").unwrap();

        let path = download(&[tree.clone(), document], &tree, folder.path()).unwrap();
        assert_eq!(fs::read(path.join("README.md")).unwrap(), b"synced bytes");
        assert_eq!(
            fs::read(path.join("Project/nested.txt")).unwrap(),
            b"nested bytes"
        );
        assert!(path.join("Project/empty").is_dir());
    }
}
