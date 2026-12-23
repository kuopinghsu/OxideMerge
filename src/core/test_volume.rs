//! Volumes for tests: a small one mounted from a disk image, which can be filled up or mounted
//! read-only, on macOS, where no rights are needed for that.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A case-sensitive APFS volume mounted while it lives.
pub struct Mounted(PathBuf);

fn hdiutil(args: &[&str], paths: &[&Path]) -> bool {
    let run = Command::new("/usr/bin/hdiutil")
        .args(args)
        .args(paths)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut run) = run else {
        return false;
    };
    // macOS can stop answering while it formats the volume, which takes a second otherwise.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        match run.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            done => return done.is_ok_and(|status| status.is_some_and(|s| s.success())),
        }
    }
    let _ = run.kill();
    let _ = run.wait();
    false
}

impl Mounted {
    /// A new, small volume in the new file `image`, mounted at `at`; `None` where `hdiutil`
    /// cannot make one.
    pub fn case_sensitive(image: &Path, at: &Path) -> Option<Self> {
        let create = ["create", "-size", "8m", "-fs", "Case-sensitive APFS"];
        let made = hdiutil(&[&create[..], &["-volname", "om"]].concat(), &[image]);
        made.then(|| Self::attach(image, at, false)).flatten()
    }

    /// The volume in the file `image` again, which can only be read.
    pub fn read_only(image: &Path, at: &Path) -> Option<Self> {
        Self::attach(image, at, true)
    }

    fn attach(image: &Path, at: &Path, read_only: bool) -> Option<Self> {
        std::fs::create_dir_all(at).ok()?;
        let mut args = vec!["attach", "-nobrowse"];
        args.extend(read_only.then_some("-readonly"));
        args.push("-mountpoint");
        hdiutil(&args, &[at, image]).then(|| Mounted(at.to_path_buf()))
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        hdiutil(&["detach", "-force"], &[&self.0]);
    }
}
