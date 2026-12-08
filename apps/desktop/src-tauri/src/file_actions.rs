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

    let staging = tempfile::Builder::new()
        .prefix(".unisync-download-")
        .tempdir_in(folder)?;
    let name = if paths.len() == 1 {
        copy_contents(first, staging.path())?;
        Path::new(file_name(first)?)
    } else {
        for path in paths {
            copy_entry(path, &staging.path().join(file_name(path)?))?;
        }
        Path::new("UniSync files")
    };
    for index in 0.. {
        let target = destination(folder, name, index);
        match publish_folder(staging.path(), &target) {
            Ok(()) => {
                let _ = staging.keep();
                return Ok(target);
            }
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    || target.symlink_metadata().is_ok() =>
            {
                continue
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("the destination name sequence is unbounded")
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

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn publish_folder(source: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn publish_folder(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::MoveFileW;

    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    unsafe { MoveFileW(PCWSTR(source.as_ptr()), PCWSTR(target.as_ptr())) }.map_err(|error| {
        let code = error.code().0 as u32;
        if code >> 16 == 0x8007 {
            io::Error::from_raw_os_error((code & 0xffff) as i32)
        } else {
            io::Error::other(error)
        }
    })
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

    #[test]
    fn bundle_download_does_not_replace_an_existing_directory_or_expose_a_failed_copy() {
        let staging = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let personal = folder.path().join("UniSync files");
        fs::create_dir(&personal).unwrap();
        fs::write(personal.join("notes.txt"), b"personal notes").unwrap();
        let first = staging.path().join("notes.txt");
        fs::write(&first, b"synced notes").unwrap();
        let second = staging.path().join("another.txt");
        assert!(download(&[first.clone(), second.clone()], &first, folder.path()).is_err());
        assert_eq!(
            fs::read(personal.join("notes.txt")).unwrap(),
            b"personal notes"
        );
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);

        fs::write(&second, b"another file").unwrap();
        let saved = download(&[first.clone(), second], &first, folder.path()).unwrap();
        assert_eq!(saved, folder.path().join("UniSync files (1)"));
        assert_eq!(fs::read(saved.join("notes.txt")).unwrap(), b"synced notes");
        assert_eq!(
            fs::read(personal.join("notes.txt")).unwrap(),
            b"personal notes"
        );
    }
}
