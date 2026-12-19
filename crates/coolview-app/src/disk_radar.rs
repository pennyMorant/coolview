//! Disk Space Radar Engine: parallel, same-filesystem, symlink-safe directory size scanner.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use coolview_core::model::DiskSnapshot;
use serde::{Deserialize, Serialize};

/// Maximum direct children retained per directory node before aggregating into `"Other"`.
const MAX_CHILDREN_PER_NODE: usize = 32;
/// Maximum tree depth materialized into `DiskRadarNode::children`.
/// Entries deeper than this still contribute to their ancestor's `size_bytes` and `file_count`.
const MAX_TREE_DEPTH: usize = 10;
/// Maximum number of concurrent worker threads for top-level subdirectory scanning.
const MAX_SCAN_WORKERS: usize = 6;
/// Minimum mount size (64 MiB) to be offered as a radar root option.
const MIN_MOUNT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskRadarNode {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
    pub is_dir: bool,
    /// Sorted descending by `size_bytes`. Capped to top 32 direct children per directory
    /// (plus an aggregated synthetic "Other" node if more children exist, with `is_dir: false` and empty path).
    pub children: Vec<DiskRadarNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskRadarScan {
    pub root: DiskRadarNode,
    pub scanned_files: u64,
    pub skipped_entries: u64,
    pub elapsed_ms: u64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskRadarRootOption {
    pub label: String,
    pub path: PathBuf,
    pub total_bytes: u64,
    pub used_bytes: u64,
}

struct ScanCounters {
    scanned_files: AtomicU64,
    skipped_entries: AtomicU64,
}

impl ScanCounters {
    fn new() -> Self {
        Self {
            scanned_files: AtomicU64::new(0),
            skipped_entries: AtomicU64::new(0),
        }
    }

    fn add_files(&self, count: u64) {
        if count > 0 {
            self.scanned_files.fetch_add(count, Ordering::Relaxed);
        }
    }

    fn add_skipped(&self, count: u64) {
        if count > 0 {
            self.skipped_entries.fetch_add(count, Ordering::Relaxed);
        }
    }
}

/// Scans `root` and produces a size-sorted directory tree without following symlinks
/// or crossing filesystem boundaries (on Unix).
pub fn scan_directory(root: &Path, cancel: &AtomicBool) -> io::Result<DiskRadarScan> {
    let started = Instant::now();
    let root_meta = fs::symlink_metadata(root)?;
    let root_name = display_name(root);

    if cancel.load(Ordering::Relaxed) {
        return Ok(DiskRadarScan {
            root: DiskRadarNode {
                name: root_name,
                path: root.to_path_buf(),
                size_bytes: 0,
                file_count: 0,
                is_dir: root_meta.is_dir(),
                children: Vec::new(),
            },
            scanned_files: 0,
            skipped_entries: 0,
            elapsed_ms: elapsed_ms(started),
            cancelled: true,
        });
    }

    let root_ft = root_meta.file_type();
    if root_ft.is_symlink() || !root_ft.is_dir() {
        let (size_bytes, file_count) = if root_ft.is_file() {
            (root_meta.len(), 1)
        } else {
            (0, 0)
        };
        return Ok(DiskRadarScan {
            root: DiskRadarNode {
                name: root_name,
                path: root.to_path_buf(),
                size_bytes,
                file_count,
                is_dir: false,
                children: Vec::new(),
            },
            scanned_files: file_count,
            skipped_entries: 0,
            elapsed_ms: elapsed_ms(started),
            cancelled: cancel.load(Ordering::Relaxed),
        });
    }

    #[cfg(unix)]
    let root_dev = {
        use std::os::unix::fs::MetadataExt;
        root_meta.dev()
    };

    let counters = ScanCounters::new();
    let read_dir = match fs::read_dir(root) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            return Ok(DiskRadarScan {
                root: DiskRadarNode {
                    name: root_name,
                    path: root.to_path_buf(),
                    size_bytes: 0,
                    file_count: 0,
                    is_dir: true,
                    children: Vec::new(),
                },
                scanned_files: 0,
                skipped_entries: 1,
                elapsed_ms: elapsed_ms(started),
                cancelled: cancel.load(Ordering::Relaxed),
            });
        }
        Err(err) => return Err(err),
    };

    let mut direct_children = Vec::new();
    let mut top_subdirs: Vec<(String, PathBuf)> = Vec::new();

    for entry_res in read_dir {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = entry_res else {
            counters.add_skipped(1);
            continue;
        };
        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            counters.add_skipped(1);
            continue;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.dev() != root_dev {
                    continue;
                }
            }
            top_subdirs.push((name, entry_path));
        } else if ft.is_file() {
            let size = meta.len();
            counters.add_files(1);
            direct_children.push(DiskRadarNode {
                name,
                path: entry_path,
                size_bytes: size,
                file_count: 1,
                is_dir: false,
                children: Vec::new(),
            });
        }
    }

    if !top_subdirs.is_empty() && !cancel.load(Ordering::Relaxed) {
        let worker_count = top_subdirs.len().min(MAX_SCAN_WORKERS);
        if worker_count <= 1 {
            for (name, path) in top_subdirs {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let node = scan_subdir(
                    name,
                    path,
                    1,
                    #[cfg(unix)]
                    root_dev,
                    cancel,
                    &counters,
                );
                direct_children.push(node);
            }
        } else {
            let next_idx = AtomicUsize::new(0);
            let subdirs_ref = &top_subdirs;
            let counters_ref = &counters;
            let scanned_subdirs: Vec<DiskRadarNode> = std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(worker_count);
                for _ in 0..worker_count {
                    handles.push(scope.spawn(|| {
                        let mut local = Vec::new();
                        while !cancel.load(Ordering::Relaxed) {
                            let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                            let Some((name, path)) = subdirs_ref.get(idx) else {
                                break;
                            };
                            let node = scan_subdir(
                                name.clone(),
                                path.clone(),
                                1,
                                #[cfg(unix)]
                                root_dev,
                                cancel,
                                counters_ref,
                            );
                            local.push(node);
                        }
                        local
                    }));
                }

                let mut merged = Vec::with_capacity(top_subdirs.len());
                for handle in handles {
                    if let Ok(mut batch) = handle.join() {
                        merged.append(&mut batch);
                    }
                }
                merged
            });
            direct_children.extend(scanned_subdirs);
        }
    }

    let (total_size, total_files) = sum_children(&direct_children);
    let children = finalize_children(direct_children);

    Ok(DiskRadarScan {
        root: DiskRadarNode {
            name: root_name,
            path: root.to_path_buf(),
            size_bytes: total_size,
            file_count: total_files,
            is_dir: true,
            children,
        },
        scanned_files: counters.scanned_files.load(Ordering::Relaxed),
        skipped_entries: counters.skipped_entries.load(Ordering::Relaxed),
        elapsed_ms: elapsed_ms(started),
        cancelled: cancel.load(Ordering::Relaxed),
    })
}

fn scan_subdir(
    name: String,
    path: PathBuf,
    depth: usize,
    #[cfg(unix)] root_dev: u64,
    cancel: &AtomicBool,
    counters: &ScanCounters,
) -> DiskRadarNode {
    if cancel.load(Ordering::Relaxed) {
        return DiskRadarNode {
            name,
            path,
            size_bytes: 0,
            file_count: 0,
            is_dir: true,
            children: Vec::new(),
        };
    }

    if depth >= MAX_TREE_DEPTH {
        let (size_bytes, file_count) = accumulate_deep(
            &path,
            #[cfg(unix)]
            root_dev,
            cancel,
            counters,
        );
        return DiskRadarNode {
            name,
            path,
            size_bytes,
            file_count,
            is_dir: true,
            children: Vec::new(),
        };
    }

    let Ok(read_dir) = fs::read_dir(&path) else {
        counters.add_skipped(1);
        return DiskRadarNode {
            name,
            path,
            size_bytes: 0,
            file_count: 0,
            is_dir: true,
            children: Vec::new(),
        };
    };

    let mut raw_children = Vec::new();
    for entry_res in read_dir {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = entry_res else {
            counters.add_skipped(1);
            continue;
        };
        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            counters.add_skipped(1);
            continue;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        let child_name = entry.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.dev() != root_dev {
                    continue;
                }
            }
            raw_children.push(scan_subdir(
                child_name,
                entry_path,
                depth + 1,
                #[cfg(unix)]
                root_dev,
                cancel,
                counters,
            ));
        } else if ft.is_file() {
            let size = meta.len();
            counters.add_files(1);
            raw_children.push(DiskRadarNode {
                name: child_name,
                path: entry_path,
                size_bytes: size,
                file_count: 1,
                is_dir: false,
                children: Vec::new(),
            });
        }
    }

    let (size_bytes, file_count) = sum_children(&raw_children);
    let children = finalize_children(raw_children);

    DiskRadarNode {
        name,
        path,
        size_bytes,
        file_count,
        is_dir: true,
        children,
    }
}

/// Accumulates exact byte size and file count beyond `MAX_TREE_DEPTH` without allocating child nodes.
fn accumulate_deep(
    dir: &Path,
    #[cfg(unix)] root_dev: u64,
    cancel: &AtomicBool,
    counters: &ScanCounters,
) -> (u64, u64) {
    let mut total_size = 0u64;
    let mut total_files = 0u64;
    let mut stack = vec![dir.to_path_buf()];

    while let Some(current) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(read_dir) = fs::read_dir(&current) else {
            counters.add_skipped(1);
            continue;
        };
        for entry_res in read_dir {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Ok(entry) = entry_res else {
                counters.add_skipped(1);
                continue;
            };
            let entry_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&entry_path) else {
                counters.add_skipped(1);
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.dev() != root_dev {
                        continue;
                    }
                }
                stack.push(entry_path);
            } else if ft.is_file() {
                total_size = total_size.saturating_add(meta.len());
                total_files = total_files.saturating_add(1);
                counters.add_files(1);
            }
        }
    }

    (total_size, total_files)
}

fn sum_children(children: &[DiskRadarNode]) -> (u64, u64) {
    let mut size = 0u64;
    let mut files = 0u64;
    for child in children {
        size = size.saturating_add(child.size_bytes);
        files = files.saturating_add(child.file_count);
    }
    (size, files)
}

fn finalize_children(mut children: Vec<DiskRadarNode>) -> Vec<DiskRadarNode> {
    children.sort_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.name.cmp(&b.name))
    });

    if children.len() > MAX_CHILDREN_PER_NODE {
        let overflow = children.split_off(MAX_CHILDREN_PER_NODE);
        let (other_size, other_files) = sum_children(&overflow);
        children.push(DiskRadarNode {
            name: "Other".to_string(),
            path: PathBuf::new(),
            size_bytes: other_size,
            file_count: other_files,
            is_dir: false,
            children: Vec::new(),
        });
    }

    children
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Finds a node by its exact path within a scanned `DiskRadarNode` tree
/// for instant breadcrumb / drill-down navigation.
pub fn find_node_by_path<'a>(root: &'a DiskRadarNode, target: &Path) -> Option<&'a DiskRadarNode> {
    if root.path == target {
        return Some(root);
    }
    if root.path.as_os_str().is_empty() || !root.is_dir {
        return None;
    }
    if !target.starts_with(&root.path) {
        return None;
    }

    for child in &root.children {
        if child.path.as_os_str().is_empty() {
            continue;
        }
        if child.path == target {
            return Some(child);
        }
        if child.is_dir
            && target.starts_with(&child.path)
            && let Some(found) = find_node_by_path(child, target)
        {
            return Some(found);
        }
    }

    None
}

/// Builds the ordered list of recommended root directories for the Disk Space Radar:
/// user's `$HOME` first, followed by deduplicated physical mount points from `disks`.
pub fn list_radar_roots(disks: &[DiskSnapshot]) -> Vec<DiskRadarRootOption> {
    let mut options = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    if let Some(home) = dirs::home_dir() {
        let (total_bytes, used_bytes) = best_mount_usage_for_path(&home, disks);
        seen.insert(home.clone());
        options.push(DiskRadarRootOption {
            label: "Home (~)".to_string(),
            path: home,
            total_bytes,
            used_bytes,
        });
    }

    for disk in disks {
        for mount in &disk.mount_points {
            let mp_str = mount.mount_point.trim();
            if mp_str.is_empty() {
                continue;
            }
            if is_virtual_filesystem(&mount.filesystem) || is_virtual_mount_path(mp_str) {
                continue;
            }
            if mount.total_bytes < MIN_MOUNT_BYTES {
                continue;
            }
            let mp_path = PathBuf::from(mp_str);
            if !seen.insert(mp_path.clone()) {
                continue;
            }
            let label = if mp_str == "/" {
                "Root (/)".to_string()
            } else {
                mp_str.to_string()
            };
            options.push(DiskRadarRootOption {
                label,
                path: mp_path,
                total_bytes: mount.total_bytes,
                used_bytes: mount.used_bytes,
            });
        }
    }

    options
}

fn best_mount_usage_for_path(path: &Path, disks: &[DiskSnapshot]) -> (u64, u64) {
    let mut best: Option<(usize, u64, u64)> = None;
    for disk in disks {
        for mount in &disk.mount_points {
            let mp_str = mount.mount_point.trim();
            if mp_str.is_empty() || mount.total_bytes == 0 {
                continue;
            }
            let mp_path = Path::new(mp_str);
            if path.starts_with(mp_path) {
                let specificity = mp_str.len();
                let should_replace = best.is_none_or(|(prev_len, _, _)| specificity > prev_len);
                if should_replace {
                    best = Some((specificity, mount.total_bytes, mount.used_bytes));
                }
            }
        }
    }
    best.map_or((0, 0), |(_, total, used)| (total, used))
}

fn is_virtual_filesystem(fs_name: &str) -> bool {
    let fs_lower = fs_name.trim().to_ascii_lowercase();
    matches!(
        fs_lower.as_str(),
        "tmpfs"
            | "devtmpfs"
            | "devfs"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "squashfs"
            | "overlay"
            | "devpts"
            | "mqueue"
            | "hugetlbfs"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "pstore"
            | "efivarfs"
            | "autofs"
            | "fusectl"
            | "configfs"
            | "ramfs"
            | "nsfs"
            | "bpf"
            | "rpc_pipefs"
    )
}

fn is_virtual_mount_path(mount_point: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "/proc",
        "/sys",
        "/dev",
        "/run",
        "/snap",
        "/boot/efi",
        "/System/Volumes/VM",
        "/System/Volumes/Preboot",
        "/System/Volumes/Update",
        "/System/Volumes/xarts",
        "/System/Volumes/iSCPreboot",
        "/System/Volumes/Hardware",
    ];
    PREFIXES.iter().any(|prefix| {
        mount_point
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "coolview-disk-radar-{prefix}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self { path: dir }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn scan_directory_aggregates_sizes_sorts_desc_and_finds_subnodes() {
        let tmp = TempDirGuard::new("agg");
        let root = &tmp.path;

        // Top-level file: 500 bytes
        fs::write(root.join("small.bin"), vec![0u8; 500]).unwrap();

        // Directory "alpha": 2 files totaling 3000 bytes
        let alpha = root.join("alpha");
        fs::create_dir_all(alpha.join("nested")).unwrap();
        fs::write(alpha.join("a1.bin"), vec![1u8; 1000]).unwrap();
        fs::write(alpha.join("nested").join("a2.bin"), vec![2u8; 2000]).unwrap();

        // Directory "beta": 35 files to verify 32-child cap + synthetic "Other" node
        let beta = root.join("beta");
        fs::create_dir_all(&beta).unwrap();
        let mut expected_beta_size = 0u64;
        for i in 1..=35usize {
            let sz = i * 100;
            expected_beta_size += sz as u64;
            fs::write(beta.join(format!("f_{i:02}.bin")), vec![3u8; sz]).unwrap();
        }

        let cancel = AtomicBool::new(false);
        let scan = scan_directory(root, &cancel).expect("scan_directory should succeed");

        assert!(!scan.cancelled);
        assert_eq!(scan.skipped_entries, 0);
        assert_eq!(scan.scanned_files, 1 + 2 + 35);
        assert_eq!(scan.root.file_count, 1 + 2 + 35);
        assert_eq!(scan.root.size_bytes, 500 + 3000 + expected_beta_size);

        // Top-level children must be sorted descending by size_bytes: beta > alpha > small.bin
        let names: Vec<&str> = scan.root.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["beta", "alpha", "small.bin"]);

        // Verify find_node_by_path for root, subdir, nested subdir, and file
        assert_eq!(
            find_node_by_path(&scan.root, root).map(|n| n.size_bytes),
            Some(scan.root.size_bytes)
        );
        let nested_node =
            find_node_by_path(&scan.root, &alpha.join("nested")).expect("find nested dir");
        assert_eq!(nested_node.size_bytes, 2000);
        assert_eq!(nested_node.file_count, 1);

        let file_node =
            find_node_by_path(&scan.root, &root.join("small.bin")).expect("find top-level file");
        assert_eq!(file_node.size_bytes, 500);
        assert!(!file_node.is_dir);

        assert!(find_node_by_path(&scan.root, &root.join("does-not-exist")).is_none());

        // Verify beta has 32 direct children + 1 synthetic "Other" node (files f_01..=f_03: 100+200+300=600)
        let beta_node = find_node_by_path(&scan.root, &beta).expect("find beta");
        assert_eq!(beta_node.children.len(), MAX_CHILDREN_PER_NODE + 1);
        let other = beta_node.children.last().expect("synthetic Other node");
        assert_eq!(other.name, "Other");
        assert!(!other.is_dir);
        assert!(other.path.as_os_str().is_empty());
        assert_eq!(other.file_count, 3);
        assert_eq!(other.size_bytes, 100 + 200 + 300);
    }

    #[test]
    fn scan_directory_does_not_follow_symlinks() {
        let tmp = TempDirGuard::new("symlink");
        let root = &tmp.path;

        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let file_a = root.join("real.bin");
        let file_b = sub.join("inner.bin");
        fs::write(&file_a, vec![0u8; 2048]).unwrap();
        fs::write(&file_b, vec![0u8; 1024]).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            // Symlink to file (would double-count if followed)
            symlink(&file_a, root.join("link_to_file")).unwrap();
            // Symlink to subdir (would double-count if followed)
            symlink(&sub, root.join("link_to_sub")).unwrap();
            // Recursive symlink back to root (would infinite-loop if followed)
            symlink(root, sub.join("loop_to_root")).unwrap();
        }

        let cancel = AtomicBool::new(false);
        let scan = scan_directory(root, &cancel).expect("scan_directory should not loop");

        assert!(!scan.cancelled);
        assert_eq!(scan.scanned_files, 2);
        assert_eq!(scan.root.file_count, 2);
        assert_eq!(scan.root.size_bytes, 3072);
    }

    #[test]
    fn scan_directory_honors_cancel_flag() {
        let tmp = TempDirGuard::new("cancel");
        let root = &tmp.path;

        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("payload.bin"), vec![9u8; 4096]).unwrap();

        let cancel = AtomicBool::new(true);
        let scan = scan_directory(root, &cancel).expect("cancelled scan should return Ok");

        assert!(scan.cancelled);
        assert_eq!(scan.scanned_files, 0);
        assert_eq!(scan.root.size_bytes, 0);
        assert!(scan.root.children.is_empty());
    }
}
