//! The files a build depended on, including those it looked for and did not find.
use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct Inputs(Option<Mutex<Tracked>>);

#[derive(Default)]
struct Tracked {
    paths: HashMap<PathBuf, State>,
    // A file reached through a relinked directory can keep its inode, as pnpm hard-links packages,
    // but its real path has changed. Files share directories, so each is resolved once.
    directories: HashMap<PathBuf, Option<PathBuf>>,
}

impl Inputs {
    pub(crate) fn is_recording(&self) -> bool {
        self.0.is_some()
    }

    pub(crate) fn recording() -> Self {
        Self(Some(Mutex::default()))
    }

    // The resolver has already canonicalized this path and checks it again on each build.
    pub(crate) fn resolved(&self, path: &Path) {
        if let Some(state) = &self.0 {
            state
                .lock()
                .unwrap()
                .paths
                .insert(path.into(), State::of(path));
        }
    }

    /// Records the state of `path`, which may be missing. Call this before reading or resolving it,
    /// so that a write during the build makes the result stale.
    pub(crate) fn track(&self, path: &Path) {
        // The lock is held while the state is read, and the first state is kept. Otherwise another
        // thread could record a newer state than the one this thread goes on to read.
        let Some(state) = &self.0 else { return };
        let mut tracked = state.lock().unwrap();
        if tracked.paths.contains_key(path) {
            return;
        }
        if let Some(directory) = path.parent()
            && !tracked.directories.contains_key(directory)
        {
            let real = directory.canonicalize().ok();
            tracked.directories.insert(directory.into(), real);
        }
        tracked.paths.insert(path.into(), State::of(path));
    }

    /// Whether every tracked path is as it was when first tracked.
    pub(crate) fn fresh(&self) -> bool {
        let Some(state) = &self.0 else { return false };
        let tracked = state.lock().unwrap();
        tracked
            .paths
            .iter()
            .all(|(path, state)| State::of(path) == *state)
            && tracked
                .directories
                .iter()
                .all(|(path, real)| path.canonicalize().ok() == *real)
    }
}

#[derive(PartialEq)]
struct State {
    own: Result<Stamp, ErrorKind>,
    link: Option<Box<Link>>,
}

/// What a symlink leads to, which can change without the link itself changing.
#[derive(PartialEq)]
struct Link {
    target: Result<Stamp, ErrorKind>,
    real: Option<PathBuf>,
}

impl State {
    fn of(path: &Path) -> Self {
        let own = fs::symlink_metadata(path);
        let is_link = own.as_ref().is_ok_and(Metadata::is_symlink);
        Self {
            own: stamp(own),
            link: is_link.then(|| {
                Box::new(Link {
                    target: stamp(fs::metadata(path)),
                    real: path.canonicalize().ok(),
                })
            }),
        }
    }
}

fn stamp(metadata: io::Result<Metadata>) -> Result<Stamp, ErrorKind> {
    metadata
        .map(|metadata| Stamp::from(&metadata))
        .map_err(|error| error.kind())
}

/// The change time and inode also catch a write that restores the modification time and size.
#[cfg(unix)]
#[derive(PartialEq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
impl From<&Metadata> for Stamp {
    fn from(metadata: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.size(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

#[cfg(not(unix))]
#[derive(PartialEq)]
struct Stamp {
    kind: fs::FileType,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

#[cfg(not(unix))]
impl From<&Metadata> for Stamp {
    fn from(metadata: &Metadata) -> Self {
        Self {
            kind: metadata.file_type(),
            size: metadata.len(),
            modified: metadata.modified().ok(),
        }
    }
}
