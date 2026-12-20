use crate::media_preview::{PreviewKey, cancellable_digest};
use electro_goose::{
    TabId,
    file_operations::{ExpectedFile, ReviewedCopy},
    media::{DirectoryIdentity, FileIdentity},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Status {
    Only(usize),
    Different,
    SameName,
    Equal,
    Blocked,
}

pub(super) struct Row {
    pub path: PathBuf,
    pub status: Status,
    pub detail: String,
    pub present: [bool; 2],
    pub sizes: [Option<u64>; 2],
}

enum Entry {
    File(FileIdentity),
    Directory(DirectoryIdentity),
    Other,
}
type Tree = BTreeMap<PathBuf, Entry>;
pub(super) struct Comparison {
    pub roots: [PathBuf; 2],
    trees: [Tree; 2],
    pub rows: Vec<Row>,
    pub missing: [usize; 2],
    pub changed: usize,
    pub differences: Vec<usize>,
}

fn inspect<T>(path: &Path, result: std::io::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{} · {e}", path.display()))
}

fn scan(root: &Path, stop: &AtomicBool) -> Result<Tree, String> {
    let mut tree = Tree::new();
    let mut pending = vec![PathBuf::new()];
    #[cfg(unix)]
    let mut visited = std::collections::HashSet::new();
    while let Some(relative) = pending.pop() {
        if stop.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let path = root.join(&relative);
        let m = inspect(&path, fs::symlink_metadata(&path))?;
        if relative.as_os_str().is_empty() && !m.is_dir() {
            return Err(format!("Expected a folder · {}", root.display()));
        }
        let entry = if m.is_dir() {
            let id = DirectoryIdentity::from_metadata(&m);
            #[cfg(unix)]
            if !visited.insert(id.clone()) {
                return Err(format!("Repeated folder · {}", path.display()));
            }
            for child in inspect(&path, fs::read_dir(&path))? {
                if stop.load(Ordering::Relaxed) {
                    return Err("Cancelled".into());
                }
                pending.push(relative.join(inspect(&path, child)?.file_name()));
            }
            Entry::Directory(id)
        } else if m.is_file() {
            Entry::File(FileIdentity::from_metadata(&m))
        } else {
            Entry::Other
        };
        tree.insert(relative, entry);
    }
    Ok(tree)
}

impl Comparison {
    pub fn read(
        paths: [PathBuf; 2],
        workspace: TabId,
        hash: bool,
        stop: &AtomicBool,
    ) -> Result<Self, String> {
        let [a, b] = paths.map(|p| inspect(&p, fs::canonicalize(&p)));
        let roots = [a?, b?];
        if roots[0].starts_with(&roots[1]) || roots[1].starts_with(&roots[0]) {
            return Err("Choose two separate folders that do not contain each other.".into());
        }
        let trees = [scan(&roots[0], stop)?, scan(&roots[1], stop)?];
        let mut rows = Vec::new();
        let mut differences = Vec::new();
        let mut missing = [0; 2];
        let mut changed = 0;
        for path in trees
            .iter()
            .flat_map(|tree| tree.keys())
            .collect::<BTreeSet<_>>()
        {
            if stop.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let entries = trees.each_ref().map(|t| t.get(path));
            let sizes = entries.map(|e| match e {
                Some(Entry::File(f)) => Some(f.size_bytes()),
                _ => None,
            });
            use Entry::*;
            use Status::*;
            let (status, detail) = match entries {
                [Some(Directory(_)), Some(Directory(_)) | None] | [None, Some(Directory(_))] => {
                    continue;
                }
                [Some(File(a)), Some(File(b))] if a.size_bytes() != b.size_bytes() => {
                    (Different, "Different sizes".into())
                }
                [Some(File(a)), Some(File(b))] if hash => {
                    let digest = |side: usize, f: &FileIdentity| {
                        cancellable_digest(
                            &PreviewKey {
                                workspace,
                                path: roots[side].join(path),
                                identity: f.clone(),
                                generation: 0,
                            },
                            || stop.load(Ordering::Relaxed),
                        )
                    };
                    match digest(0, a).and_then(|x| digest(1, b).map(|y| x == y)) {
                        Ok(true) => (Equal, "SHA-256 match".into()),
                        Ok(false) => (Different, "Different contents".into()),
                        Err(e) => (Blocked, format!("Hash failed · {e}")),
                    }
                }
                [Some(File(_)), Some(File(_))] => (SameName, "Name + size".into()),
                [Some(File(_)), None] | [None, Some(File(_))] => {
                    let side = usize::from(entries[0].is_none());
                    if path
                        .ancestors()
                        .skip(1)
                        .any(|p| matches!(trees[1 - side].get(p), Some(File(_) | Other)))
                    {
                        (Blocked, "Parent conflict".into())
                    } else if side == 0 {
                        (Only(0), "Left only".into())
                    } else {
                        (Only(1), "Right only".into())
                    }
                }
                [Some(Other), _] | [_, Some(Other)] => (Blocked, "Link or special file".into()),
                _ => (Blocked, "Type conflict".into()),
            };
            match status {
                Only(side) => missing[1 - side] += 1,
                Different => changed += 1,
                Blocked => (),
                SameName | Equal => (),
            }
            if !matches!(status, SameName | Equal) {
                differences.push(rows.len())
            }
            rows.push(Row {
                path: path.clone(),
                status,
                detail,
                present: entries.map(|entry| entry.is_some()),
                sizes,
            });
        }
        Ok(Self {
            roots,
            trees,
            rows,
            missing,
            changed,
            differences,
        })
    }

    pub fn plan(&self, side: Option<usize>, single: Option<usize>) -> Vec<ReviewedCopy> {
        let indices = single
            .as_ref()
            .map(std::slice::from_ref)
            .unwrap_or(&self.differences);
        indices
            .iter()
            .filter_map(|&i| {
                let row = &self.rows[i];
                let from = match row.status {
                    Status::Only(s) if side.is_none_or(|v| v == s) => s,
                    Status::Different => side?,
                    _ => return None,
                };
                let to = 1 - from;
                let path = &row.path;
                let Entry::File(file) = &self.trees[from][path] else {
                    return None;
                };
                let Entry::Directory(directory) = &self.trees[from][path.parent()?] else {
                    return None;
                };
                let (parent, ancestor_identity) =
                    path.ancestors()
                        .skip(1)
                        .find_map(|p| match self.trees[to].get(p) {
                            Some(Entry::Directory(d)) => Some((p, d.clone())),
                            _ => None,
                        })?;
                let mut destination = self.roots[to].join(path);
                if row.status == Status::Different {
                    destination
                        .as_mut_os_string()
                        .push([".from-left", ".from-right"][from]);
                }
                Some(ReviewedCopy {
                    source: self.roots[from].join(path),
                    expected: ExpectedFile {
                        directory: directory.clone(),
                        file: file.clone(),
                    },
                    destination,
                    ancestor: self.roots[to].join(parent),
                    ancestor_identity,
                })
            })
            .collect()
    }
}
