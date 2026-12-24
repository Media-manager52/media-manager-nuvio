//! Finds files on AltMount's read-only mount, and never outside it.
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;

/// What players are known to play.
const PLAYABLE: [&str; 6] = ["mkv", "mp4", "m4v", "avi", "ts", "webm"];
/// Everything AltMount itself offers as a stream.
const VIDEO: [&str; 15] = ["mkv", "mp4", "avi", "ts", "m2ts", "mov", "wmv", "flv", "m4v", "mpeg", "mpg", "vob", "webm", "ogv", "iso"];
const EXTRA_FOLDERS: [&str; 8] = ["sample", "samples", "trailer", "trailers", "extra", "extras", "featurette", "featurettes"];

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("fixed pattern")
}

/// A plain path below the mount: no `..`, no empty part, no control character.
pub fn is_plain(path: &str) -> bool {
    let path = path.strip_prefix('/').unwrap_or(path);
    !path.contains(char::is_control) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// The real path, refused when it (or a link in it) leads out of `root`.
pub fn contained(root: &Path, path: &str) -> Option<PathBuf> {
    if !root.is_absolute() || !is_plain(path) {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let full = root.join(path.strip_prefix('/').unwrap_or(path)).canonicalize().ok()?;
    (full != root && full.starts_with(&root)).then_some(full)
}

/// The size of a readable file.
pub fn size(root: &Path, path: &str) -> Option<u64> {
    let info = contained(root, path)?.metadata().ok()?;
    info.is_file().then_some(info.len())
}

/// A mount that is gone shows an empty folder or cannot be read.
pub fn mount_works(root: &Path) -> bool {
    match std::fs::read_dir(root).map(|mut entries| entries.next()) {
        Ok(Some(entry)) => entry.is_ok(),
        // A new AltMount has no files yet.
        Ok(None) => std::fs::read_to_string("/proc/self/mounts").is_ok_and(|mounts| is_fuse(&mounts, root)),
        Err(_) => false,
    }
}

fn is_fuse(mounts: &str, folder: &Path) -> bool {
    // The last line for a folder is the one in use.
    let here = mounts.lines().rev().find_map(|line| {
        let mut words = line.split(' ').skip(1);
        (Path::new(words.next()?) == folder).then(|| words.next())?
    });
    here.is_some_and(|kind| kind.starts_with("fuse"))
}

pub fn is_extra_folder(name: &str) -> bool {
    EXTRA_FOLDERS.contains(&name.trim().to_lowercase().as_str())
}

pub fn stem(name: &str) -> &str {
    let name = name.rsplit('/').next().unwrap_or(name);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn has_extension(name: &str, known: &[&str]) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| known.contains(&extension.to_lowercase().as_str()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    /// Below the mount, starting with `/`.
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Default)]
pub struct Folder {
    pub files: usize,
    pub videos: Vec<File>,
}

/// Lists one import. `None` when any part could not be read: a half-seen
/// folder must not become proof that something is missing.
pub fn list(root: &Path, folder: &str) -> Option<Folder> {
    let mut found = Folder::default();
    let mut left = 20_000;
    let mut waiting = vec![(contained(root, folder)?, format!("/{}", folder.trim_matches('/')), 0)];
    while let Some((full, path, depth)) = waiting.pop() {
        for entry in std::fs::read_dir(full).ok()? {
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            left -= 1;
            if left == 0 || depth > 8 {
                return None;
            }
            let Ok(name) = entry.file_name().into_string() else {
                found.files += 1;
                continue;
            };
            let path = format!("{path}/{name}");
            if kind.is_dir() {
                waiting.push((entry.path(), path, depth + 1));
                continue;
            }
            found.files += 1;
            if kind.is_file() && has_extension(&name, &VIDEO) {
                found.videos.push(File { path, size: entry.metadata().ok()?.len() });
            }
        }
    }
    Some(found)
}

/// The folder AltMount made for the upload that holds `path`. Never the folder
/// above it: that holds every other upload, and a match there is another show.
pub fn import_folder(path: &str, category: &str) -> Option<String> {
    static OURS: LazyLock<Regex> = LazyLock::new(|| regex(r"\.mm-[0-9a-f]{24}$"));
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let folders = &parts[..parts.len() - 1];
    let last = match folders.iter().position(|part| OURS.is_match(part)) {
        Some(at) => at,
        None if folders.len() >= 2 && folders[0] == category => 1,
        None => return None,
    };
    Some(format!("/{}", folders[..=last].join("/")))
}

/// Every episode a file name states, with where in the name it does so.
/// `S04E19-20`, `S04E19-E20` and `S04E19E20` are both episodes in one file;
/// in `S01E01-264`, `S04E04-30.Days.Without` and `S01E01-12-00.A.M` the second
/// number is no episode.
pub fn episodes_in(stem: &str) -> Vec<(u16, u16, usize)> {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:^|[^a-z0-9])S0*([0-9]{1,3})[.\s_-]?E([0-9]{1,4})((?:[.\s_-]*-[.\s_-]*(?:E[0-9]{1,4}|[0-9]{1,3})|[.\s_-]*E[0-9]{1,4})*)(?:[^a-z0-9]|$)",
        )
    });
    static TAIL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(-[.\s_-]*E?|E)([0-9]{1,4})"));
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| regex(r"^[-.:][0-9]{2}(?:[^0-9]|$)"));
    static COUNTED: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[ ._]+(?:seconds?|minutes?|hours?|days?|nights?|weeks?|months?|years?|miles?|steps?|things?|ways|reasons|angry)(?:[ ._-]|$)",
        )
    });
    let mut found = Vec::new();
    let mut offset = 0;
    // One separator can end one episode and begin the next, so the search
    // starts again right after the digits.
    while let Some(m) = TOKEN.captures(&stem[offset..]) {
        let start = offset + m.get(0).map_or(0, |all| all.start());
        let (Ok(season), Ok(first)) = (m[1].parse::<u16>(), m[2].parse::<u16>()) else { break };
        let tail = offset + m.get(3).map_or(0, |tail| tail.start());
        offset = tail + m[3].len();
        let mut episodes = std::collections::BTreeSet::from([first]);
        for more in TAIL.captures_iter(&m[3]) {
            let Some(last) = more[2].parse::<u16>().ok().filter(|last| *last > first) else { continue };
            let (range, marked) = (more[1].starts_with('-'), more[1].to_lowercase().ends_with('e'));
            if range && !marked {
                let rest = &stem[tail + more.get(0).map_or(0, |all| all.end())..];
                let other_width = m[2].len() > 1 && more[2].len() != m[2].len();
                let in_title = last > first + 1 && COUNTED.is_match(rest);
                if other_width || in_title || last - first > 26 || CLOCK.is_match(rest) {
                    continue;
                }
            }
            if range && last - first <= 200 {
                episodes.extend(first + 1..=last);
            } else if !range {
                episodes.insert(last);
            }
        }
        found.extend(episodes.into_iter().map(|episode| (season, episode, start)));
    }
    found
}

fn is_extra_file(stem: &str, release: &str, episode_at: usize) -> bool {
    static ALWAYS: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?:^|[^a-z0-9])(?:samples?|featurettes?)(?:$|[^a-z0-9])"));
    static NAMED: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?:^|[^a-z0-9])(?:trailers?|extras?)(?:$|[^a-z0-9])"));
    // `Trailer.Park.Boys.S01E02` is no trailer; `Show.S01E02.Trailer` is.
    ALWAYS.is_match(stem) || NAMED.is_match(&stem[episode_at..]) || NAMED.is_match(stem) && !NAMED.is_match(release)
}

/// The best file for each episode of an import, extras left out: one with
/// fewer other episodes in it first, then the largest.
pub fn episodes(folder: &str, videos: &[File], release: &str) -> BTreeMap<(u16, u16), File> {
    let mut best = BTreeMap::<(u16, u16), (Reverse<usize>, &File)>::new();
    for file in videos {
        let inside = file.path.strip_prefix(folder).unwrap_or(&file.path);
        let (folders, name) = inside.rsplit_once('/').unwrap_or(("", inside));
        if folders.split('/').any(is_extra_folder) || !has_extension(name, &PLAYABLE) {
            continue;
        }
        let stated = episodes_in(stem(name));
        let others = Reverse(stated.len());
        for (season, episode, at) in stated {
            let better = best.get(&(season, episode)).is_none_or(|(old, kept)| (others, file.size) > (*old, kept.size));
            if better && !is_extra_file(stem(name), release, at) {
                best.insert((season, episode), (others, file));
            }
        }
    }
    best.into_iter().map(|(key, (_, file))| (key, file.clone())).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn write(root: &Path, path: &str, size: usize) {
        let full = root.join(path.trim_start_matches('/'));
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, vec![0; size]).unwrap();
    }

    #[test]
    fn stays_on_the_mount() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("mount");
        write(&root, "nuvio/Film/film.mkv", 3);
        write(folder.path(), "secret.mkv", 3);
        write(folder.path(), "mount-other/film.mkv", 3);
        std::os::unix::fs::symlink(folder.path().join("secret.mkv"), root.join("nuvio/link.mkv")).unwrap();
        std::os::unix::fs::symlink(folder.path().join("mount-other"), root.join("nuvio/out")).unwrap();
        std::os::unix::fs::symlink("Film/film.mkv", root.join("nuvio/inside.mkv")).unwrap();
        let outside = folder.path().join("secret.mkv").display().to_string();
        for (path, want) in [
            ("/nuvio/Film/film.mkv", true),
            ("nuvio/Film/film.mkv", true),
            ("/nuvio/inside.mkv", true),
            ("/nuvio/Film", false),
            ("/nuvio/gone.mkv", false),
            ("/", false),
            ("", false),
            ("/../secret.mkv", false),
            ("/nuvio/../../secret.mkv", false),
            ("/nuvio/../nuvio/Film/film.mkv", false),
            ("//nuvio/Film/film.mkv", false),
            ("/nuvio/./Film/film.mkv", false),
            ("/nuvio/Film/film.mkv\0", false),
            ("/nuvio/link.mkv", false),
            ("/nuvio/out/film.mkv", false),
            (&outside, false),
            (&format!("/{outside}"), false),
        ] {
            assert_eq!(size(&root, path).is_some(), want, "{path:?}");
        }
        assert!(contained(Path::new(""), "/nuvio/Film/film.mkv").is_none(), "no mount set");
        assert!(mount_works(&root) && !mount_works(&folder.path().join("nothing")));
    }

    #[test]
    fn reads_episodes_from_file_names() {
        for (name, episode, want) in [
            ("Show.S01E02.1080p.mkv", 2, true),
            ("Show.S01.E02.1080p.mkv", 2, true),
            ("Show S01 E02 1080p.mkv", 2, true),
            ("Show_S01_E02_1080p.mkv", 2, true),
            ("Show.S01E01-E02.1080p.mkv", 2, true),
            ("Show.S01E01-03.1080p.mkv", 2, true),
            ("Show.S01E01E02.1080p.mkv", 2, true),
            ("Show.S01E01-E02.1080p.mkv", 3, false),
            ("Show.S01E01E02.1080p.mkv", 3, false),
            ("Show.S01E01-264.1080p.mkv", 2, false),
            ("Show.S01E19-20.1080p.mkv", 19, true),
            ("Show.S01E19-20.1080p.mkv", 20, true),
            ("Show.S01E19-20.1080p.mkv", 21, false),
            ("Show.S01E19-20.mkv", 20, true),
            ("Show.S01E19-E20.mkv", 20, true),
            ("Show.S01E19.E20.mkv", 20, true),
            ("Show.S01E01-02-03.mkv", 3, true),
            ("Show.S01E04-30.Days.Without.an.Accident.mkv", 9, false),
            ("Show.S01E04-037.mkv", 9, false),
            ("24.S01E01-12-00.A.M.mkv", 12, false),
            ("Show.S02E02.1080p.mkv", 2, false),
            ("Show.S01E99999.mkv", 2, false),
            ("Show.S02E01.S01E02.mkv", 2, true),
            ("Episode 2.mkv", 2, false),
        ] {
            assert_eq!(episodes_in(stem(name)).iter().any(|(s, e, _)| (*s, *e) == (1, episode)), want, "{name}");
        }
    }

    #[test]
    fn picks_the_largest_real_episode() {
        let folder = tempfile::tempdir().unwrap();
        for (path, size) in [
            ("Show.S01E01.mkv", 100),
            ("Sample/Show.S01E02.mkv", 5000),
            ("Extras/Show.S01E02.mkv", 5000),
            ("Featurettes/Show.S01E02.mkv", 5000),
            ("Trailers/Show.S01E02.mkv", 5000),
            ("Show.S01E02-sample.mkv", 5000),
            ("Show.S01E02.Trailer.mkv", 5000),
            ("Show.S01E02.Featurette.mkv", 5000),
            ("Show.S01E02.Extras.mkv", 5000),
            ("Show.S01E02.nfo", 9000),
            ("alt/Show.S01E02.720p.mkv", 300),
            ("Season 1/Show.S01E02.1080p.mkv", 2000),
            ("Season 2/Show.S02E03.mkv", 10),
        ] {
            write(folder.path(), &format!("nuvio/Show.S01/{path}"), size);
        }
        let seen = list(folder.path(), "/nuvio/Show.S01").unwrap();
        assert_eq!((seen.files, seen.videos.len()), (13, 12));
        let found = episodes("/nuvio/Show.S01", &seen.videos, "Show.S01.1080p");
        let found: Vec<_> = found.iter().map(|(key, file)| (*key, file.path.as_str(), file.size)).collect();
        assert_eq!(
            found,
            [
                ((1, 1), "/nuvio/Show.S01/Show.S01E01.mkv", 100),
                ((1, 2), "/nuvio/Show.S01/Season 1/Show.S01E02.1080p.mkv", 2000),
                ((2, 3), "/nuvio/Show.S01/Season 2/Show.S02E03.mkv", 10),
            ]
        );
        let file = |name: &str, size| File { path: format!("/nuvio/T/{name}"), size };
        let boys = [file("Trailer.Park.Boys.S01E02.Trailer.mkv", 5000), file("Trailer.Park.Boys.S01E02.1080p.mkv", 1000)];
        assert_eq!(episodes("/nuvio/T", &boys, "Trailer.Park.Boys.S01.1080p")[&(1, 2)].size, 1000);
        let double = [file("Show.S04E19-20.mkv", 9000), file("Show.S04E19.mkv", 1000), file("Show.S04E21.mkv", 1000)];
        let sizes: Vec<_> = episodes("/nuvio/T", &double, "Show.S04").into_iter().map(|(key, file)| (key.1, file.size)).collect();
        assert_eq!(sizes, [(19, 1000), (20, 9000), (21, 1000)]);
    }

    #[test]
    fn the_import_folder_never_holds_other_uploads() {
        let hash = "0123456789abcdef01234567";
        for (path, want) in [
            (format!("/nuvio/Show.S01.mm-{hash}/Season 1/a.mkv"), Some(format!("/nuvio/Show.S01.mm-{hash}"))),
            (format!("/complete/nuvio/Show.S01.mm-{hash}/a.mkv"), Some(format!("/complete/nuvio/Show.S01.mm-{hash}"))),
            ("/nuvio/Show.S01/Season 1/a.mkv".into(), Some("/nuvio/Show.S01".into())),
            ("/complete/nuvio/Show.S01/a.mkv".into(), None),
            ("/nuvio/a.mkv".into(), None),
            (format!("/nuvio/Show.S01.mm-{hash}"), None),
            ("/a.mkv".into(), None),
        ] {
            assert_eq!(import_folder(&path, "nuvio"), want, "{path}");
        }
    }

    #[test]
    fn a_new_altmount_without_files_works() {
        let mounts = "overlay /mnt overlay ro 0 0\naltmount /mnt/altmount fuse.altmount ro 0 0\n";
        assert!(is_fuse(mounts, Path::new("/mnt/altmount")) && !is_fuse(mounts, Path::new("/mnt")));
        assert!(!is_fuse(&format!("{mounts}ext /mnt/altmount ext4 rw 0 0"), Path::new("/mnt/altmount")));
        assert!(!mount_works(tempfile::tempdir().unwrap().path()), "an empty folder without AltMount");
    }
}
