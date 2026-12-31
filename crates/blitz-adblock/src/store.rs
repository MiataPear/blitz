//! Filter lists on disk: the text as downloaded, and its compiled form for a fast start.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::list::{CompiledList, FilterList};

/// The folder in the user's profile that holds the filter lists.
#[derive(Debug, Clone)]
pub struct FilterStore {
    dir: PathBuf,
}

impl FilterStore {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn text_path(&self, list: FilterList) -> PathBuf {
        self.dir.join(format!("{}.txt", list.file_stem()))
    }

    /// The compiled format depends on the processor and the engine does not check that, so a
    /// profile moved to another computer must not find it.
    fn compiled_path(&self, list: FilterList) -> PathBuf {
        let arch = std::env::consts::ARCH;
        self.dir.join(format!("{}.{arch}.dat", list.file_stem()))
    }

    /// Read a saved list and when it was downloaded. `None` if it is missing or unreadable.
    #[must_use]
    pub fn load(&self, list: FilterList) -> Option<(CompiledList, SystemTime)> {
        let text_path = self.text_path(list);
        let downloaded = fs::metadata(&text_path).ok()?.modified().ok()?;
        if let Ok(data) = fs::read(self.compiled_path(list)) {
            let compiled = CompiledList { list, data };
            if compiled.engine().is_ok() {
                return Some((compiled, downloaded));
            }
        }
        // Damaged, or written by another version of the engine.
        let compiled = CompiledList::compile(list, fs::read_to_string(text_path).ok()?);
        // Without the cache the next start is slower, nothing else.
        let _ = write_atomically(&self.compiled_path(list), &compiled.data);
        Some((compiled, downloaded))
    }

    /// Save a freshly downloaded list.
    pub fn save(&self, text: &str, compiled: &CompiledList) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let compiled_path = self.compiled_path(compiled.list);
        // Remove the old cache first: if Blitz stops halfway, it is rebuilt from the new text
        // instead of being mistaken for it.
        match fs::remove_file(&compiled_path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        write_atomically(&self.text_path(compiled.list), text.as_bytes())?;
        write_atomically(&compiled_path, &compiled.data)
    }
}

/// Readers see the old file or the new one, never half of it.
fn write_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    // The process id keeps two running copies of Blitz out of each other's way.
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, data)
        .and_then(|()| fs::rename(&temporary, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A store in its own temporary folder, removed afterwards.
    pub struct TempStore {
        pub store: FilterStore,
    }

    impl TempStore {
        pub fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("blitz-adblock-test-{}-{id}", std::process::id());
            Self {
                store: FilterStore::new(std::env::temp_dir().join(name)),
            }
        }

        pub fn files(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.store.dir)
                .expect("read folder")
                .map(|entry| {
                    entry
                        .expect("entry")
                        .file_name()
                        .into_string()
                        .expect("name")
                })
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.store.dir);
        }
    }

    const RULES: &str = "||ads.example^";

    fn saved() -> (TempStore, CompiledList) {
        let temp = TempStore::new();
        let compiled = CompiledList::compile(FilterList::Ads, RULES.to_string());
        temp.store.save(RULES, &compiled).expect("save");
        (temp, compiled)
    }

    #[test]
    fn saved_lists_load_again_and_leave_no_temporary_files() {
        let (temp, compiled) = saved();
        let (loaded, downloaded) = temp.store.load(FilterList::Ads).expect("load");
        assert_eq!(loaded, compiled);
        assert!(downloaded.elapsed().expect("in the past").as_secs() < 60);
        assert!(temp.store.load(FilterList::Trackers).is_none());

        let arch = std::env::consts::ARCH;
        // Which name sorts first depends on the processor.
        let mut expected = [format!("easylist.{arch}.dat"), "easylist.txt".to_string()];
        expected.sort();
        assert_eq!(temp.files(), expected);
    }

    #[test]
    fn a_damaged_cache_is_rebuilt_from_the_text() {
        let (temp, compiled) = saved();
        let path = temp.store.compiled_path(FilterList::Ads);
        let mut damaged = compiled.data.clone();
        *damaged.last_mut().expect("not empty") ^= 0xFF;
        for bad in [Vec::new(), b"garbage".to_vec(), damaged] {
            fs::write(&path, bad).expect("damage the cache");
            let (loaded, _) = temp.store.load(FilterList::Ads).expect("load");
            assert_eq!(loaded, compiled);
            assert_eq!(fs::read(&path).expect("read cache"), compiled.data);
        }
    }

    #[test]
    fn a_new_download_replaces_the_cache() {
        let (temp, _) = saved();
        let text = "||other.example^";
        let newer = CompiledList::compile(FilterList::Ads, text.to_string());
        temp.store.save(text, &newer).expect("save");
        let (loaded, _) = temp.store.load(FilterList::Ads).expect("load");
        assert_eq!(loaded, newer);
    }

    #[test]
    fn saving_where_a_folder_cannot_be_made_is_an_error() {
        let (temp, compiled) = saved();
        let inside_a_file = FilterStore::new(temp.store.text_path(FilterList::Ads).join("x"));
        assert!(inside_a_file.save(RULES, &compiled).is_err());
        assert!(inside_a_file.load(FilterList::Ads).is_none());
    }
}
