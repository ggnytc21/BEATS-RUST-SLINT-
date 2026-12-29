use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Audio extensions counted when scanning the music folder (case-insensitive).
/// Note: `.opus` is counted here per spec; playback still reports unsupported format.
const MUSIC_EXTENSIONS: &[&str] = &["mp3", "flac", "m4a", "wav", "ogg", "opus"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderScanResult {
    pub exists: bool,
    pub count: usize,
}

/// Recursively counts supported audio files in `root`.
/// Skips symlink directories and unreadable entries so a scan never loops or crashes.
pub fn scan_music_folder(root: &Path) -> FolderScanResult {
    if !root.exists() || !root.is_dir() {
        return FolderScanResult {
            exists: false,
            count: 0,
        };
    }

    let mut count = 0usize;
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };

            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() && is_audio_file(&entry.path()) {
                count += 1;
            }
        }
    }

    FolderScanResult {
        exists: true,
        count,
    }
}

/// Counts `.lrc` files directly inside `root` only (flat, non-recursive).
pub fn scan_lyrics_folder(root: &Path) -> FolderScanResult {
    if !root.exists() || !root.is_dir() {
        return FolderScanResult {
            exists: false,
            count: 0,
        };
    }

    let mut count = 0usize;
    let Ok(entries) = fs::read_dir(root) else {
        return FolderScanResult {
            exists: true,
            count: 0,
        };
    };

    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        if file_type.is_file() && is_lrc_file(&entry.path()) {
            count += 1;
        }
    }

    FolderScanResult {
        exists: true,
        count,
    }
}

fn is_audio_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    MUSIC_EXTENSIONS
        .iter()
        .any(|supported| ext.eq_ignore_ascii_case(supported))
}

fn is_lrc_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lrc"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateEntry {
    pub file_name: String,
    pub size_bytes: u64,
    pub keep: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub base_name: String,
    pub entries: Vec<DuplicateEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateScanResult {
    pub exists: bool,
    pub groups: Vec<DuplicateGroup>,
    pub extra_count: usize,
}

/// Read-only duplicate scan over the saved music folder.
/// Groups audio files whose base names match after stripping trailing copy tags
/// (`" (1)"`, `" (2)"`, `" copy"`, `" - Copy"`, case-insensitive, trimmed).
/// Marks the largest file in each group with `keep = true`. Never deletes or moves files.
pub fn find_duplicate_groups(root: &Path) -> DuplicateScanResult {
    if !root.exists() || !root.is_dir() {
        return DuplicateScanResult {
            exists: false,
            groups: Vec::new(),
            extra_count: 0,
        };
    }

    let mut buckets: BTreeMap<String, Vec<DuplicateEntry>> = BTreeMap::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };

            let path = entry.path();
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file() && is_audio_file(&path) {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let key = normalize_duplicate_key(stem);
                if key.is_empty() {
                    continue;
                }
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                buckets.entry(key).or_default().push(DuplicateEntry {
                    file_name,
                    size_bytes,
                    keep: false,
                });
            }
        }
    }

    let mut groups = Vec::new();
    let mut extra_count = 0usize;

    for (base_name, mut entries) in buckets {
        if entries.len() < 2 {
            continue;
        }
        // Largest file first; tie-break by filename for deterministic output.
        entries.sort_by(|a, b| {
            b.size_bytes
                .cmp(&a.size_bytes)
                .then_with(|| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
        });
        entries[0].keep = true;
        extra_count += entries.len() - 1;
        groups.push(DuplicateGroup { base_name, entries });
    }

    DuplicateScanResult {
        exists: true,
        groups,
        extra_count,
    }
}

/// Strips trailing copy tags (`" - copy"`, `" copy"`, `" (1)"`..`" (99)"`),
/// case-insensitive and trimmed, returning a lowercase grouping key.
pub fn normalize_duplicate_key(stem: &str) -> String {
    let mut current = stem.trim();

    loop {
        let lower = current.to_ascii_lowercase();
        if lower.ends_with(" - copy") {
            current = current[..current.len() - " - copy".len()].trim_end();
            continue;
        }
        if lower.ends_with(" copy") {
            current = current[..current.len() - " copy".len()].trim_end();
            continue;
        }
        if let Some(open_idx) = current.rfind(" (") {
            let suffix = &current[open_idx + 2..];
            if let Some(digits) = suffix.strip_suffix(')') {
                if !digits.is_empty()
                    && digits.len() <= 2
                    && digits.bytes().all(|b| b.is_ascii_digit())
                {
                    current = current[..open_idx].trim_end();
                    continue;
                }
            }
        }
        break;
    }

    current.to_lowercase()
}

pub fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "beats_scan_test_{}_{}_{}_{}",
                label,
                std::process::id(),
                nanos,
                seq
            ));
            fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn music_scan_finds_files_three_folders_deep_and_ignores_non_audio() {
        let dir = TempDir::new("music_deep");
        let deep = dir.path.join("a").join("b").join("c");
        fs::create_dir_all(&deep).expect("create nested dirs");

        // Supported audio files at multiple depths (including uppercase extension and opus)
        fs::write(dir.path.join("root.mp3"), b"").unwrap();
        fs::write(dir.path.join("a").join("one.FLAC"), b"").unwrap();
        fs::write(dir.path.join("a").join("b").join("two.m4a"), b"").unwrap();
        fs::write(deep.join("three.wav"), b"").unwrap();
        fs::write(deep.join("four.ogg"), b"").unwrap();
        fs::write(deep.join("five.opus"), b"").unwrap();

        // Non-audio files that must be ignored
        fs::write(dir.path.join("cover.jpg"), b"").unwrap();
        fs::write(dir.path.join("notes.txt"), b"").unwrap();
        fs::write(deep.join("lyrics.lrc"), b"").unwrap();
        fs::write(deep.join("playlist.m3u"), b"").unwrap();

        let result = scan_music_folder(&dir.path);
        assert_eq!(
            result,
            FolderScanResult {
                exists: true,
                count: 6
            }
        );
    }

    #[test]
    fn lyrics_scan_is_flat_and_ignores_subfolders() {
        let dir = TempDir::new("lyrics_flat");
        let sub = dir.path.join("nested");
        fs::create_dir_all(&sub).expect("create nested dir");

        fs::write(dir.path.join("song1.lrc"), b"").unwrap();
        fs::write(dir.path.join("song2.LRC"), b"").unwrap();
        fs::write(dir.path.join("song3.txt"), b"").unwrap();
        fs::write(dir.path.join("beats-playlists.json"), b"{}").unwrap();
        fs::write(dir.path.join("beats-playlists.bak.json"), b"{}").unwrap();
        fs::write(sub.join("ignored_nested.lrc"), b"").unwrap();

        let result = scan_lyrics_folder(&dir.path);
        assert_eq!(
            result,
            FolderScanResult {
                exists: true,
                count: 2
            }
        );
    }

    #[test]
    fn missing_folder_reports_exists_false() {
        let missing = PathBuf::from("beats_definitely_missing_folder_123456789");
        assert_eq!(
            scan_music_folder(&missing),
            FolderScanResult {
                exists: false,
                count: 0
            }
        );
        assert_eq!(
            scan_lyrics_folder(&missing),
            FolderScanResult {
                exists: false,
                count: 0
            }
        );
    }

    #[test]
    fn duplicates_group_copy_tags_and_keep_largest_without_deleting() {
        let dir = TempDir::new("duplicates");
        fs::write(dir.path.join("song.mp3"), vec![1u8; 2048]).unwrap();
        fs::write(dir.path.join("song (1).mp3"), vec![2u8; 512]).unwrap();
        fs::write(dir.path.join("Song (2).mp3"), vec![3u8; 4096]).unwrap();
        fs::write(dir.path.join("song - Copy.mp3"), vec![4u8; 1024]).unwrap();
        fs::write(dir.path.join("song copy.mp3"), vec![5u8; 256]).unwrap();
        fs::write(dir.path.join("other.mp3"), vec![6u8; 100]).unwrap();
        // Year tag must not be stripped as a copy number.
        fs::write(dir.path.join("track (2024).mp3"), vec![7u8; 100]).unwrap();
        fs::write(dir.path.join("track.mp3"), vec![8u8; 100]).unwrap();

        let result = find_duplicate_groups(&dir.path);
        assert!(result.exists);
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.extra_count, 4);

        let group = &result.groups[0];
        assert_eq!(group.base_name, "song");
        assert_eq!(group.entries.len(), 5);
        assert_eq!(group.entries[0].file_name, "Song (2).mp3");
        assert!(group.entries[0].keep);
        assert!(group.entries[1..].iter().all(|e| !e.keep));

        // Verify nothing was deleted.
        assert!(dir.path.join("song.mp3").exists());
        assert!(dir.path.join("song (1).mp3").exists());
    }
}
