//! What the user opened: folders, clips, or both.

use live_photo_merger_core::probe::{self, Skipped};
use std::collections::HashSet;
use std::fs;
use std::path::{self, Path, PathBuf};

const EXTENSION: &str = "mov";
/// The hover text lists at most this many paths.
const LISTED: usize = 10;

/// Folders and files that the user opened. A folder stands for all of its
/// clips.
#[derive(Debug, Clone)]
pub struct Selection {
    paths: Vec<PathBuf>,
    /// The folder that has the clips: the first folder, or the folder of the
    /// first file. Open and Save dialogs start near it.
    folder: Option<PathBuf>,
    /// A short name for the header.
    name: String,
}

impl Selection {
    /// Returns `None` if there are no paths.
    pub fn new(paths: Vec<PathBuf>) -> Option<Self> {
        // A relative path, such as an argument typed in the clip folder, has
        // no folder name for the header and no start folder for the dialogs.
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .map(|path| path::absolute(&path).unwrap_or(path))
            .collect();
        let first = paths.first()?;
        let folder = if first.is_dir() {
            Some(first.clone())
        } else {
            first.parent().map(Path::to_path_buf)
        };
        let name = name(&paths);
        Some(Self {
            paths,
            folder,
            name,
        })
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the full paths, one on each line, for the hover text.
    pub fn description(&self) -> String {
        let mut lines: Vec<String> = self
            .paths
            .iter()
            .take(LISTED)
            .map(|path| path.display().to_string())
            .collect();
        if self.paths.len() > LISTED {
            lines.push(format!("and {} more", self.paths.len() - LISTED));
        }
        lines.join("\n")
    }

    /// Returns the clips to read, sorted and each one time, and the opened
    /// files that are not clips. The files in a folder that are not clips are
    /// not in either list.
    ///
    /// # Errors
    ///
    /// Returns a reason to show the user if a path does not exist or a folder
    /// cannot be read.
    pub fn clips(&self) -> Result<(Vec<PathBuf>, Vec<Skipped>), String> {
        let mut clips = Vec::new();
        let mut skipped = Vec::new();
        for path in &self.paths {
            if path.is_dir() {
                let found = probe::find_files(path, EXTENSION)
                    .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
                clips.extend(found);
            } else if !path.exists() {
                return Err(format!("{} was not found.", path.display()));
            } else if is_clip(path) {
                clips.push(path.clone());
            } else {
                skipped.push(Skipped {
                    file: file_name(path),
                    reason: "not a .mov file".into(),
                });
            }
        }
        // A clip and its folder can both be in the selection, and the two
        // paths can differ in letter case or in `..` parts.
        clips.sort();
        let mut seen = HashSet::new();
        clips.retain(|clip| seen.insert(fs::canonicalize(clip).unwrap_or_else(|_| clip.clone())));
        Ok((clips, skipped))
    }
}

fn is_clip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.display().to_string()
}

/// Returns the name of one folder or file, for example `Phone import`. For
/// files from one folder, returns `3 files from Phone import`, and otherwise,
/// for example, `3 files` or `1 folder and 3 files`.
fn name(paths: &[PathBuf]) -> String {
    if let [path] = paths {
        return file_name(path);
    }
    let folders = paths.iter().filter(|path| path.is_dir()).count();
    let files = paths.len() - folders;
    let parent = paths[0].parent();
    if folders == 0 && paths.iter().all(|path| path.parent() == parent) {
        if let Some(parent) = parent {
            return format!("{files} files from {}", file_name(parent));
        }
    }
    match (folders, files) {
        (0, files) => format!("{files} files"),
        (folders, 0) => format!("{folders} folders"),
        (folders, files) => format!("{} and {}", count(folders, "folder"), count(files, "file")),
    }
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_folder::selection;
    use tempfile::TempDir;

    /// Makes `Phone import/` with two clips and a note, and a clip in a
    /// subfolder, which a scan of the folder does not read.
    fn folder() -> (TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Phone import");
        fs::create_dir_all(folder.join("older")).unwrap();
        for name in ["a.MOV", "b.mov", "notes.txt", "older/c.MOV"] {
            fs::write(folder.join(name), "").unwrap();
        }
        (root, folder)
    }

    #[test]
    fn a_folder_gives_its_clips_and_its_name() {
        let (_root, folder) = folder();
        let selection = selection(&[&folder]);
        let (clips, skipped) = selection.clips().unwrap();
        assert_eq!(clips, [folder.join("a.MOV"), folder.join("b.mov")]);
        assert!(skipped.is_empty());
        assert_eq!(selection.name(), "Phone import");
        assert_eq!(selection.folder(), Some(folder.as_path()));
    }

    #[test]
    fn files_give_themselves_and_skip_files_that_are_not_clips() {
        let (_root, folder) = folder();
        let selection = selection(&[&folder.join("b.mov"), &folder.join("notes.txt")]);
        let (clips, skipped) = selection.clips().unwrap();
        assert_eq!(clips, [folder.join("b.mov")]);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].file, "notes.txt");
        assert_eq!(selection.name(), "2 files from Phone import");
        assert_eq!(selection.folder(), Some(folder.as_path()));
    }

    #[test]
    fn a_clip_and_its_folder_give_the_clip_one_time() {
        let (_root, folder) = folder();
        let older = folder.join("older");
        let selection = selection(&[&folder, &folder.join("a.MOV"), &older]);
        let (clips, _) = selection.clips().unwrap();
        assert_eq!(
            clips,
            [
                folder.join("a.MOV"),
                folder.join("b.mov"),
                older.join("c.MOV")
            ]
        );
        assert_eq!(selection.name(), "2 folders and 1 file");
    }

    #[test]
    fn the_same_clip_written_two_ways_is_read_one_time() {
        let (_root, folder) = folder();
        let roundabout = folder.join("older").join("..").join("a.MOV");
        let mut paths = vec![folder.clone(), roundabout];
        if cfg!(windows) {
            paths.push(folder.join("A.mov"));
        }
        let (clips, _) = Selection::new(paths).unwrap().clips().unwrap();
        assert_eq!(clips.len(), 2, "{clips:?}");
    }

    #[test]
    fn files_from_two_folders_are_counted() {
        let (_root, folder) = folder();
        let selection = selection(&[&folder.join("a.MOV"), &folder.join("older/c.MOV")]);
        assert_eq!(selection.name(), "2 files");
    }

    #[test]
    fn relative_paths_name_their_folder() {
        let selection = Selection::new(vec!["a.MOV".into(), "b.MOV".into()]).unwrap();
        let here = std::env::current_dir().unwrap();
        let name = here.file_name().unwrap().display();
        assert_eq!(selection.name(), format!("2 files from {name}"));
        assert_eq!(selection.folder(), Some(here.as_path()));
    }

    #[test]
    fn a_path_that_is_gone_is_an_error() {
        let (_root, folder) = folder();
        let gone = folder.join("gone.MOV");
        let error = selection(&[&folder, &gone]).clips().unwrap_err();
        assert!(error.contains("gone.MOV"), "{error}");
    }

    #[test]
    fn the_description_lists_ten_paths() {
        let paths: Vec<PathBuf> = (0..12).map(|i| PathBuf::from(format!("{i}.MOV"))).collect();
        let description = Selection::new(paths).unwrap().description();
        assert_eq!(description.lines().count(), 11);
        assert!(description.ends_with("and 2 more"));
    }

    #[test]
    fn no_paths_is_no_selection() {
        assert!(Selection::new(Vec::new()).is_none());
    }
}
