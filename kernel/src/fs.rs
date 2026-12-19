//! A small in-memory filesystem with folders, files and permissions.
//!
//! The tree lives on the kernel heap: every folder owns a `Vec<Node>` and every
//! file owns a `Vec<u8>`. Paths are absolute and look like `/docs/notes.txt`.
//! Every node stores an owner uid, a group gid and rwx mode bits. The raw
//! methods keep the old system behaviour (used by self-tests, decoding and
//! internal files); the `*_as` methods enforce permissions for an [`Actor`].
//! The code is pure and host-testable; `kfs.rs` wraps it for the kernel.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::perms::{self, Actor, EXECUTE, READ, WRITE};

/// Maximum number of nodes (folders plus files), including the root folder.
pub const MAX_NODES: usize = 256;
/// Maximum size of one file in bytes.
pub const MAX_FILE_SIZE: usize = 64 * 1024;
/// Maximum path length in bytes.
pub const MAX_PATH_LEN: usize = 256;
/// Maximum length of one folder or file name in bytes.
pub const MAX_NAME_LEN: usize = 64;
/// Maximum number of path components below the root.
pub const MAX_DEPTH: usize = 16;

/// Filesystem errors. Each one has a short, readable message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    InvalidPath,
    InvalidName,
    PathTooLong,
    TooDeep,
    NotFound,
    NotAFile,
    NotAFolder,
    AlreadyExists,
    NotEmpty,
    IsRoot,
    TooLarge,
    LimitReached,
    PermissionDenied,
}

impl FsError {
    pub fn as_str(self) -> &'static str {
        match self {
            FsError::InvalidPath => "Invalid path (paths must start with /)",
            FsError::InvalidName => "Invalid name",
            FsError::PathTooLong => "Path is too long",
            FsError::TooDeep => "Path is too deep",
            FsError::NotFound => "Not found",
            FsError::NotAFile => "Not a file",
            FsError::NotAFolder => "Not a folder",
            FsError::AlreadyExists => "Already exists",
            FsError::NotEmpty => "Folder is not empty",
            FsError::IsRoot => "Cannot remove root",
            FsError::TooLarge => "File is too large",
            FsError::LimitReached => "Filesystem is full",
            FsError::PermissionDenied => "Permission denied",
        }
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One entry returned by [`FileSystem::list_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_folder: bool,
    pub size: usize,
    pub uid: u32,
    pub gid: u32,
    pub mode: u16,
}

/// One line returned by [`FileSystem::tree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    pub depth: usize,
    pub name: String,
    pub is_folder: bool,
    pub size: usize,
    pub uid: u32,
    pub gid: u32,
    pub mode: u16,
}

/// Metadata for one file or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeMeta {
    pub uid: u32,
    pub gid: u32,
    pub mode: u16,
    pub size: usize,
    pub is_folder: bool,
}

/// Filesystem usage counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FsStats {
    pub files: usize,
    pub folders: usize,
    pub bytes: usize,
    pub nodes: usize,
}

enum NodeKind {
    File(Vec<u8>),
    Folder(Vec<Node>),
}

struct Node {
    name: String,
    kind: NodeKind,
    uid: u32,
    gid: u32,
    mode: u16,
}

impl Node {
    fn new_folder(name: &str, uid: u32, gid: u32, mode: u16) -> Self {
        Self {
            name: String::from(name),
            kind: NodeKind::Folder(Vec::new()),
            uid,
            gid,
            mode: mode & 0o777,
        }
    }

    fn new_file(name: &str, data: &[u8], uid: u32, gid: u32, mode: u16) -> Self {
        let mut bytes = Vec::with_capacity(data.len());
        bytes.extend_from_slice(data);
        Self {
            name: String::from(name),
            kind: NodeKind::File(bytes),
            uid,
            gid,
            mode: mode & 0o777,
        }
    }

    fn is_folder(&self) -> bool {
        matches!(&self.kind, NodeKind::Folder(_))
    }

    fn size(&self) -> usize {
        match &self.kind {
            NodeKind::File(bytes) => bytes.len(),
            NodeKind::Folder(_) => 0,
        }
    }

    fn meta(&self) -> NodeMeta {
        NodeMeta {
            uid: self.uid,
            gid: self.gid,
            mode: self.mode,
            size: self.size(),
            is_folder: self.is_folder(),
        }
    }

    fn can(&self, actor: Actor, need: u16) -> bool {
        perms::allowed(self.mode, self.uid, self.gid, actor, need)
    }
}

/// An in-memory tree of folders and files.
pub struct FileSystem {
    root: Node,
    node_count: usize,
}

impl FileSystem {
    /// Creates an empty filesystem with only the root folder `/`.
    pub fn new() -> Self {
        Self {
            root: Node::new_folder("/", perms::OWNER_UID, perms::OWNERS_GID, 0o755),
            node_count: 1,
        }
    }

    // ------------------------------------------------------------------
    // Raw/system helpers
    // ------------------------------------------------------------------

    pub fn set_root_meta(&mut self, uid: u32, gid: u32, mode: u16) {
        self.root.uid = uid;
        self.root.gid = gid;
        self.root.mode = mode & 0o777;
    }

    pub fn meta(&self, path: &str) -> Result<NodeMeta, FsError> {
        let parts = components(path)?;
        let node = find_node(&self.root, &parts)?;
        Ok(node.meta())
    }

    pub fn set_meta(&mut self, path: &str, uid: u32, gid: u32, mode: u16) -> Result<(), FsError> {
        let parts = components(path)?;
        let node = find_node_mut(&mut self.root, &parts)?;
        node.uid = uid;
        node.gid = gid;
        node.mode = mode & 0o777;
        Ok(())
    }

    fn mkdir_raw(
        &mut self,
        path: &str,
        uid: u32,
        gid: u32,
        mode: u16,
    ) -> Result<(), FsError> {
        let parts = components(path)?;
        let Some((name, parent_parts)) = parts.split_last() else {
            return Err(FsError::AlreadyExists);
        };
        let name = *name;
        let can_add = self.node_count < MAX_NODES;
        let parent = find_node_mut(&mut self.root, parent_parts)?;
        let NodeKind::Folder(children) = &mut parent.kind else {
            return Err(FsError::NotAFolder);
        };
        if children.iter().any(|child| child.name == name) {
            return Err(FsError::AlreadyExists);
        }
        if !can_add {
            return Err(FsError::LimitReached);
        }
        children.push(Node::new_folder(name, uid, gid, mode));
        self.node_count += 1;
        Ok(())
    }

    fn write_raw(
        &mut self,
        path: &str,
        data: &[u8],
        uid: u32,
        gid: u32,
        mode: u16,
    ) -> Result<(), FsError> {
        let parts = components(path)?;
        let Some((name, parent_parts)) = parts.split_last() else {
            return Err(FsError::NotAFile);
        };
        let name = *name;
        if data.len() > MAX_FILE_SIZE {
            return Err(FsError::TooLarge);
        }
        let can_add = self.node_count < MAX_NODES;
        let added = {
            let parent = find_node_mut(&mut self.root, parent_parts)?;
            let NodeKind::Folder(children) = &mut parent.kind else {
                return Err(FsError::NotAFolder);
            };
            if let Some(index) = children.iter().position(|child| child.name == name) {
                match &mut children[index].kind {
                    NodeKind::File(bytes) => {
                        bytes.clear();
                        bytes.extend_from_slice(data);
                    }
                    NodeKind::Folder(_) => return Err(FsError::NotAFile),
                }
                false
            } else {
                if !can_add {
                    return Err(FsError::LimitReached);
                }
                children.push(Node::new_file(name, data, uid, gid, mode));
                true
            }
        };
        if added {
            self.node_count += 1;
        }
        Ok(())
    }

    /// Creates a folder at `path` as a system operation (owner uid 0, mode 0755).
    pub fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        self.mkdir_raw(path, perms::OWNER_UID, perms::OWNERS_GID, 0o755)
    }

    /// Creates a folder with explicit metadata (used by decoding and system setup).
    pub fn mkdir_system(
        &mut self,
        path: &str,
        uid: u32,
        gid: u32,
        mode: u16,
    ) -> Result<(), FsError> {
        self.mkdir_raw(path, uid, gid, mode)
    }

    /// Removes an empty folder at `path`. The root folder cannot be removed.
    pub fn rmdir(&mut self, path: &str) -> Result<(), FsError> {
        let parts = components(path)?;
        let Some((name, parent_parts)) = parts.split_last() else {
            return Err(FsError::IsRoot);
        };
        let name = *name;
        let removed = {
            let parent = find_node_mut(&mut self.root, parent_parts)?;
            let NodeKind::Folder(children) = &mut parent.kind else {
                return Err(FsError::NotAFolder);
            };
            let Some(index) = children.iter().position(|child| child.name == name) else {
                return Err(FsError::NotFound);
            };
            if !children[index].is_folder() {
                return Err(FsError::NotAFolder);
            }
            if let NodeKind::Folder(inner) = &children[index].kind {
                if !inner.is_empty() {
                    return Err(FsError::NotEmpty);
                }
            }
            children.remove(index);
            true
        };
        if removed {
            self.node_count -= 1;
        }
        Ok(())
    }

    /// Creates or overwrites a file at `path` with `data` (system defaults).
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        self.write_raw(path, data, perms::OWNER_UID, perms::OWNERS_GID, 0o644)
    }

    /// Creates or overwrites a file and sets its metadata (for decoding).
    pub fn write_file_system(
        &mut self,
        path: &str,
        data: &[u8],
        uid: u32,
        gid: u32,
        mode: u16,
    ) -> Result<(), FsError> {
        self.write_raw(path, data, uid, gid, mode)?;
        let parts = components(path)?;
        let node = find_node_mut(&mut self.root, &parts)?;
        node.uid = uid;
        node.gid = gid;
        node.mode = mode & 0o777;
        Ok(())
    }

    /// Appends `data` to an existing file at `path` (system operation).
    pub fn append_file(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        let parts = components(path)?;
        let Some((name, parent_parts)) = parts.split_last() else {
            return Err(FsError::NotAFile);
        };
        let name = *name;
        let parent = find_node_mut(&mut self.root, parent_parts)?;
        let NodeKind::Folder(children) = &mut parent.kind else {
            return Err(FsError::NotAFolder);
        };
        let Some(index) = children.iter().position(|child| child.name == name) else {
            return Err(FsError::NotFound);
        };
        match &mut children[index].kind {
            NodeKind::File(bytes) => {
                if bytes.len().saturating_add(data.len()) > MAX_FILE_SIZE {
                    return Err(FsError::TooLarge);
                }
                bytes.extend_from_slice(data);
                Ok(())
            }
            NodeKind::Folder(_) => Err(FsError::NotAFile),
        }
    }

    /// Removes a file at `path`. Folders must be removed with [`rmdir`].
    pub fn remove_file(&mut self, path: &str) -> Result<(), FsError> {
        let parts = components(path)?;
        let Some((name, parent_parts)) = parts.split_last() else {
            return Err(FsError::IsRoot);
        };
        let name = *name;
        let removed = {
            let parent = find_node_mut(&mut self.root, parent_parts)?;
            let NodeKind::Folder(children) = &mut parent.kind else {
                return Err(FsError::NotAFolder);
            };
            let Some(index) = children.iter().position(|child| child.name == name) else {
                return Err(FsError::NotFound);
            };
            if children[index].is_folder() {
                return Err(FsError::NotAFile);
            }
            children.remove(index);
            true
        };
        if removed {
            self.node_count -= 1;
        }
        Ok(())
    }

    /// Reads a file at `path` (system operation).
    pub fn read_file(&self, path: &str) -> Result<&[u8], FsError> {
        let parts = components(path)?;
        let node = find_node(&self.root, &parts)?;
        match &node.kind {
            NodeKind::File(bytes) => Ok(bytes.as_slice()),
            NodeKind::Folder(_) => Err(FsError::NotAFile),
        }
    }

    /// Lists a folder at `path`, sorted by name.
    pub fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, FsError> {
        let parts = components(path)?;
        let node = find_node(&self.root, &parts)?;
        list_node(node)
    }

    /// Returns the whole tree in depth-first order, with names sorted.
    pub fn tree(&self) -> Vec<TreeEntry> {
        let mut entries = Vec::new();
        collect_tree(&self.root, 0, &mut entries);
        entries
    }

    /// Returns file, folder, byte and node counts.
    pub fn stats(&self) -> FsStats {
        let mut files = 0usize;
        let mut folders = 0usize;
        let mut bytes = 0usize;
        count_nodes(&self.root, &mut files, &mut folders, &mut bytes);
        FsStats {
            files,
            folders,
            bytes,
            nodes: files + folders,
        }
    }

    // ------------------------------------------------------------------
    // Permission-checked Actor operations
    // ------------------------------------------------------------------

    /// Looks up the parent folder of `path` and checks EXECUTE on every
    /// directory on the way, including the parent itself.
    fn parent_for<'a, 'b>(
        &'a self,
        parts: &'b [&'b str],
        actor: Actor,
    ) -> Result<(&'a Node, &'b str), FsError> {
        let Some((name, parent_parts)) = parts.split_last() else {
            return Err(FsError::IsRoot);
        };
        let mut node = &self.root;
        for part in parent_parts {
            if !node.is_folder() {
                return Err(FsError::NotAFolder);
            }
            if !node.can(actor, EXECUTE) {
                return Err(FsError::PermissionDenied);
            }
            let NodeKind::Folder(children) = &node.kind else {
                return Err(FsError::NotAFolder);
            };
            node = children
                .iter()
                .find(|child| child.name == *part)
                .ok_or(FsError::NotFound)?;
        }
        if !node.is_folder() {
            return Err(FsError::NotAFolder);
        }
        if !node.can(actor, EXECUTE) {
            return Err(FsError::PermissionDenied);
        }
        Ok((node, name))
    }

    /// Looks up a node after checking EXECUTE on all ancestor folders and the
    /// target folder when `traverse_target` is true.
    fn lookup_as<'a>(
        &'a self,
        parts: &[&str],
        actor: Actor,
        traverse_target: bool,
    ) -> Result<&'a Node, FsError> {
        if parts.is_empty() {
            if traverse_target && !self.root.can(actor, EXECUTE) {
                return Err(FsError::PermissionDenied);
            }
            return Ok(&self.root);
        }
        let (parent, name) = self.parent_for(parts, actor)?;
        let NodeKind::Folder(children) = &parent.kind else {
            return Err(FsError::NotAFolder);
        };
        let child = children
            .iter()
            .find(|child| child.name == name)
            .ok_or(FsError::NotFound)?;
        if traverse_target && child.is_folder() && !child.can(actor, EXECUTE) {
            return Err(FsError::PermissionDenied);
        }
        Ok(child)
    }

    /// Lists a folder when the actor may read and traverse it.
    pub fn list_dir_as(&self, actor: Actor, path: &str) -> Result<Vec<DirEntry>, FsError> {
        let parts = components(path)?;
        let node = self.lookup_as(&parts, actor, true)?;
        if !node.is_folder() {
            return Err(FsError::NotAFolder);
        }
        if !node.can(actor, READ | EXECUTE) {
            return Err(FsError::PermissionDenied);
        }
        list_node(node)
    }

    /// Reads a file when the actor may traverse all folders and read the file.
    pub fn read_file_as(&self, actor: Actor, path: &str) -> Result<&[u8], FsError> {
        let parts = components(path)?;
        if parts.is_empty() {
            return Err(FsError::NotAFile);
        }
        let (parent, name) = self.parent_for(&parts, actor)?;
        let NodeKind::Folder(children) = &parent.kind else {
            return Err(FsError::NotAFolder);
        };
        let child = children
            .iter()
            .find(|child| child.name == name)
            .ok_or(FsError::NotFound)?;
        match &child.kind {
            NodeKind::File(bytes) => {
                if !child.can(actor, READ) {
                    return Err(FsError::PermissionDenied);
                }
                Ok(bytes.as_slice())
            }
            NodeKind::Folder(_) => Err(FsError::NotAFile),
        }
    }

    /// Creates a folder when the actor has WRITE+EXECUTE on the parent.
    pub fn mkdir_as(&mut self, actor: Actor, path: &str) -> Result<(), FsError> {
        let parts = components(path)?;
        let Some((name, _)) = parts.split_last() else {
            return Err(FsError::AlreadyExists);
        };
        let name = String::from(*name);
        let can_add = self.node_count < MAX_NODES;
        {
            let (parent, _) = self.parent_for(&parts, actor)?;
            if !parent.can(actor, WRITE | EXECUTE) {
                return Err(FsError::PermissionDenied);
            }
            let NodeKind::Folder(children) = &parent.kind else {
                return Err(FsError::NotAFolder);
            };
            if children.iter().any(|child| child.name == name) {
                return Err(FsError::AlreadyExists);
            }
            if !can_add {
                return Err(FsError::LimitReached);
            }
        }
        self.mkdir_raw(
            path,
            actor.uid,
            actor.gid,
            perms::default_dir_mode(),
        )
    }

    /// Creates or overwrites a file with permission checks.
    ///
    /// An existing file needs WRITE on the file and keeps its metadata. A new
    /// file needs WRITE+EXECUTE on the parent, is owned by `actor`, and gets
    /// `create_mode` (or the owner-only default) masked to nine bits.
    pub fn write_file_as_with_mode(
        &mut self,
        actor: Actor,
        path: &str,
        data: &[u8],
        create_mode: Option<u16>,
    ) -> Result<(), FsError> {
        let parts = components(path)?;
        let Some((name, _)) = parts.split_last() else {
            return Err(FsError::NotAFile);
        };
        let name = String::from(*name);
        if data.len() > MAX_FILE_SIZE {
            return Err(FsError::TooLarge);
        }
        let mut new_mode = perms::default_file_mode();
        let mut exists_as_file = false;
        let can_add = self.node_count < MAX_NODES;
        {
            let (parent, _) = self.parent_for(&parts, actor)?;
            let NodeKind::Folder(children) = &parent.kind else {
                return Err(FsError::NotAFolder);
            };
            if let Some(child) = children.iter().find(|child| child.name == name) {
                match &child.kind {
                    NodeKind::File(_) => {
                        if !child.can(actor, WRITE) {
                            return Err(FsError::PermissionDenied);
                        }
                        exists_as_file = true;
                    }
                    NodeKind::Folder(_) => return Err(FsError::NotAFile),
                }
            } else {
                if !parent.can(actor, WRITE | EXECUTE) {
                    return Err(FsError::PermissionDenied);
                }
                if !can_add {
                    return Err(FsError::LimitReached);
                }
                new_mode = create_mode.unwrap_or(new_mode) & 0o777;
            }
        }
        if exists_as_file {
            // Overwrite in place; metadata is unchanged.
            let parent = find_node_mut(&mut self.root, &parts[..parts.len() - 1])?;
            let NodeKind::Folder(children) = &mut parent.kind else {
                return Err(FsError::NotAFolder);
            };
            if let Some(index) = children.iter().position(|child| child.name == name) {
                if let NodeKind::File(bytes) = &mut children[index].kind {
                    bytes.clear();
                    bytes.extend_from_slice(data);
                    return Ok(());
                }
            }
            return Err(FsError::NotFound);
        }
        self.write_raw(path, data, actor.uid, actor.gid, new_mode)
    }

    /// Creates or overwrites a file with permission checks (owner-only default).
    pub fn write_file_as(
        &mut self,
        actor: Actor,
        path: &str,
        data: &[u8],
    ) -> Result<(), FsError> {
        self.write_file_as_with_mode(actor, path, data, None)
    }

    /// Appends to an existing file when the actor may write it.
    pub fn append_file_as(&mut self, actor: Actor, path: &str, data: &[u8]) -> Result<(), FsError> {
        let parts = components(path)?;
        if parts.is_empty() {
            return Err(FsError::NotAFile);
        }
        let (parent, name) = self.parent_for(&parts, actor)?;
        let NodeKind::Folder(children) = &parent.kind else {
            return Err(FsError::NotAFolder);
        };
        let child = children
            .iter()
            .find(|child| child.name == name)
            .ok_or(FsError::NotFound)?;
        match &child.kind {
            NodeKind::File(_) => {
                if !child.can(actor, WRITE) {
                    return Err(FsError::PermissionDenied);
                }
            }
            NodeKind::Folder(_) => return Err(FsError::NotAFile),
        }
        self.append_file(path, data)
    }

    /// Removes a file when the actor has WRITE+EXECUTE on its parent folder.
    pub fn remove_file_as(&mut self, actor: Actor, path: &str) -> Result<(), FsError> {
        let parts = components(path)?;
        if parts.is_empty() {
            return Err(FsError::IsRoot);
        }
        {
            let (parent, name) = self.parent_for(&parts, actor)?;
            if !parent.can(actor, WRITE | EXECUTE) {
                return Err(FsError::PermissionDenied);
            }
            let NodeKind::Folder(children) = &parent.kind else {
                return Err(FsError::NotAFolder);
            };
            let child = children
                .iter()
                .find(|child| child.name == name)
                .ok_or(FsError::NotFound)?;
            if child.is_folder() {
                return Err(FsError::NotAFile);
            }
        }
        self.remove_file(path)
    }

    /// Removes an empty folder when the actor has WRITE+EXECUTE on its parent.
    pub fn rmdir_as(&mut self, actor: Actor, path: &str) -> Result<(), FsError> {
        let parts = components(path)?;
        if parts.is_empty() {
            return Err(FsError::IsRoot);
        }
        {
            let (parent, name) = self.parent_for(&parts, actor)?;
            if !parent.can(actor, WRITE | EXECUTE) {
                return Err(FsError::PermissionDenied);
            }
            let NodeKind::Folder(children) = &parent.kind else {
                return Err(FsError::NotAFolder);
            };
            let child = children
                .iter()
                .find(|child| child.name == name)
                .ok_or(FsError::NotFound)?;
            if !child.is_folder() {
                return Err(FsError::NotAFolder);
            }
            if let NodeKind::Folder(inner) = &child.kind {
                if !inner.is_empty() {
                    return Err(FsError::NotEmpty);
                }
            }
        }
        self.rmdir(path)
    }

    /// Renames or moves a file or folder when the actor may write both parent
    /// folders. Existing targets are never overwritten.
    pub fn rename_as(&mut self, actor: Actor, old_path: &str, new_path: &str) -> Result<(), FsError> {
        let old_parts = components(old_path)?;
        let new_parts = components(new_path)?;
        if old_parts.is_empty() || new_parts.is_empty() {
            return Err(FsError::IsRoot);
        }
        let old_node = self.lookup_as(&old_parts, actor, false)?;
        if old_node.is_folder() {
            // Reject moving a folder into itself.
            let norm_old = components(old_path)?.join("/");
            let norm_new = components(new_path)?.join("/");
            if norm_new.starts_with(&format!("{}/", norm_old)) {
                return Err(FsError::InvalidPath);
            }
        }
        {
            let (old_parent, old_name) = self.parent_for(&old_parts, actor)?;
            if !old_parent.can(actor, WRITE | EXECUTE) {
                return Err(FsError::PermissionDenied);
            }
            if let NodeKind::Folder(children) = &old_parent.kind {
                if !children.iter().any(|c| c.name == old_name) {
                    return Err(FsError::NotFound);
                }
            }
        }
        {
            let (new_parent, new_name) = self.parent_for(&new_parts, actor)?;
            if !new_parent.can(actor, WRITE | EXECUTE) {
                return Err(FsError::PermissionDenied);
            }
            if let NodeKind::Folder(children) = &new_parent.kind {
                if children.iter().any(|c| c.name == new_name) {
                    return Err(FsError::AlreadyExists);
                }
            }
        }
        // Detach the old node, rename it, then insert it in the new parent.
        let old_parent_ref = find_node_mut(&mut self.root, &old_parts[..old_parts.len() - 1])?;
        let node = match &mut old_parent_ref.kind {
            NodeKind::Folder(children) => {
                let index = children
                    .iter()
                    .position(|c| c.name == old_parts[old_parts.len() - 1])
                    .ok_or(FsError::NotFound)?;
                children.remove(index)
            }
            _ => return Err(FsError::NotAFolder),
        };
        let mut node = node;
        node.name = String::from(new_parts[new_parts.len() - 1]);
        let new_parent_ref = find_node_mut(&mut self.root, &new_parts[..new_parts.len() - 1])?;
        match &mut new_parent_ref.kind {
            NodeKind::Folder(children) => {
                children.push(node);
                Ok(())
            }
            _ => Err(FsError::NotAFolder),
        }
    }

    /// Returns metadata for a path when all ancestor folders are traversable.
    pub fn stat_as(&self, actor: Actor, path: &str) -> Result<NodeMeta, FsError> {
        let parts = components(path)?;
        if parts.is_empty() {
            return Ok(self.root.meta());
        }
        let node = self.lookup_as(&parts, actor, false)?;
        Ok(node.meta())
    }

    /// Returns the tree visible to `actor`: the root must be readable and
    /// traversable, and folders are only expanded when they are readable and
    /// traversable.
    pub fn tree_as(&self, actor: Actor) -> Result<Vec<TreeEntry>, FsError> {
        if !self.root.can(actor, READ | EXECUTE) {
            return Err(FsError::PermissionDenied);
        }
        let mut entries = Vec::new();
        collect_tree_as(&self.root, 0, actor, &mut entries);
        Ok(entries)
    }

    /// Changes a mode when `actor` is an admin or the node's owner.
    pub fn chmod_as(&mut self, actor: Actor, path: &str, mode: u16) -> Result<(), FsError> {
        let parts = components(path)?;
        match self.stat_as(actor, path)? {
            meta if !(actor.is_admin || actor.uid == meta.uid) => {
                return Err(FsError::PermissionDenied)
            }
            _ => {}
        }
        let node = find_node_mut(&mut self.root, &parts)?;
        node.mode = mode & 0o777;
        Ok(())
    }

    /// Changes owner uid and gid. Admin only, with EXECUTE on all ancestors.
    pub fn chown_as(
        &mut self,
        actor: Actor,
        path: &str,
        new_uid: u32,
        new_gid: u32,
    ) -> Result<(), FsError> {
        if !actor.is_admin {
            return Err(FsError::PermissionDenied);
        }
        let parts = components(path)?;
        if !parts.is_empty() {
            self.parent_for(&parts, actor)?;
        }
        let node = find_node_mut(&mut self.root, &parts)?;
        node.uid = new_uid;
        node.gid = new_gid;
        Ok(())
    }
}

impl Default for FileSystem {
    fn default() -> Self {
        Self::new()
    }
}

fn list_node(node: &Node) -> Result<Vec<DirEntry>, FsError> {
    let NodeKind::Folder(children) = &node.kind else {
        return Err(FsError::NotAFolder);
    };
    let mut entries = Vec::with_capacity(children.len());
    for child in children {
        entries.push(DirEntry {
            name: child.name.clone(),
            is_folder: child.is_folder(),
            size: child.size(),
            uid: child.uid,
            gid: child.gid,
            mode: child.mode,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn components(path: &str) -> Result<Vec<&str>, FsError> {
    if !path.starts_with('/') {
        return Err(FsError::InvalidPath);
    }
    if path.len() > MAX_PATH_LEN {
        return Err(FsError::PathTooLong);
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        if part.is_empty() {
            continue;
        }
        if part.len() > MAX_NAME_LEN {
            return Err(FsError::InvalidName);
        }
        if part == "." || part == ".." {
            return Err(FsError::InvalidName);
        }
        if !part.bytes().all(is_name_byte) {
            return Err(FsError::InvalidName);
        }
        parts.push(part);
        if parts.len() > MAX_DEPTH {
            return Err(FsError::TooDeep);
        }
    }
    Ok(parts)
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'_' || byte == b'-'
}

fn find_node<'a>(node: &'a Node, parts: &[&str]) -> Result<&'a Node, FsError> {
    if parts.is_empty() {
        return Ok(node);
    }
    let NodeKind::Folder(children) = &node.kind else {
        return Err(FsError::NotAFolder);
    };
    let child = children
        .iter()
        .find(|child| child.name == parts[0])
        .ok_or(FsError::NotFound)?;
    find_node(child, &parts[1..])
}

fn find_node_mut<'a>(node: &'a mut Node, parts: &[&str]) -> Result<&'a mut Node, FsError> {
    if parts.is_empty() {
        return Ok(node);
    }
    let NodeKind::Folder(children) = &mut node.kind else {
        return Err(FsError::NotAFolder);
    };
    for child in children.iter_mut() {
        if child.name == parts[0] {
            return find_node_mut(child, &parts[1..]);
        }
    }
    Err(FsError::NotFound)
}

fn collect_tree(node: &Node, depth: usize, entries: &mut Vec<TreeEntry>) {
    entries.push(TreeEntry {
        depth,
        name: node.name.clone(),
        is_folder: node.is_folder(),
        size: node.size(),
        uid: node.uid,
        gid: node.gid,
        mode: node.mode,
    });
    if let NodeKind::Folder(children) = &node.kind {
        let mut sorted: Vec<&Node> = children.iter().collect();
        sorted.sort_by(|a, b| a.name.cmp(&b.name));
        for child in sorted {
            collect_tree(child, depth + 1, entries);
        }
    }
}

fn collect_tree_as(node: &Node, depth: usize, actor: Actor, entries: &mut Vec<TreeEntry>) {
    entries.push(TreeEntry {
        depth,
        name: node.name.clone(),
        is_folder: node.is_folder(),
        size: node.size(),
        uid: node.uid,
        gid: node.gid,
        mode: node.mode,
    });
    if let NodeKind::Folder(children) = &node.kind {
        if !node.can(actor, READ | EXECUTE) {
            return;
        }
        let mut sorted: Vec<&Node> = children.iter().collect();
        sorted.sort_by(|a, b| a.name.cmp(&b.name));
        for child in sorted {
            collect_tree_as(child, depth + 1, actor, entries);
        }
    }
}

fn count_nodes(node: &Node, files: &mut usize, folders: &mut usize, bytes: &mut usize) {
    match &node.kind {
        NodeKind::File(data) => {
            *files += 1;
            *bytes += data.len();
        }
        NodeKind::Folder(children) => {
            *folders += 1;
            for child in children {
                count_nodes(child, files, folders, bytes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn alice() -> Actor {
        Actor {
            uid: 1000,
            gid: perms::USERS_GID,
            is_admin: false,
        }
    }

    fn bob() -> Actor {
        Actor {
            uid: 1001,
            gid: perms::USERS_GID,
            is_admin: false,
        }
    }

    #[test]
    fn creates_nested_folders_and_files_and_lists_them() {
        let mut fs = FileSystem::new();
        fs.mkdir("/docs").unwrap();
        fs.mkdir("/docs/sub").unwrap();
        fs.write_file("/docs/notes.txt", b"hello").unwrap();
        fs.write_file("/docs/sub/todo.txt", b"todo").unwrap();

        assert_eq!(fs.read_file("/docs/notes.txt").unwrap(), b"hello");
        assert_eq!(fs.read_file("/docs/sub/todo.txt").unwrap(), b"todo");

        let docs = fs.list_dir("/docs").unwrap();
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].name, "notes.txt");
        assert!(!docs[0].is_folder);
        assert_eq!(docs[0].size, 5);
        assert_eq!(docs[0].uid, 0);
        assert_eq!(docs[0].mode, 0o644);
        assert_eq!(docs[1].name, "sub");
        assert!(docs[1].is_folder);

        let root = fs.list_dir("/").unwrap();
        assert_eq!(root.len(), 1);
        assert_eq!(root[0].name, "docs");
        assert_eq!(root[0].mode, 0o755);

        let stats = fs.stats();
        assert_eq!(stats.files, 2);
        assert_eq!(stats.folders, 3);
        assert_eq!(stats.bytes, 9);
        assert_eq!(stats.nodes, 5);

        let tree = fs.tree();
        let names: Vec<&str> = tree.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["/", "docs", "notes.txt", "sub", "todo.txt"]);
        assert_eq!(tree[0].depth, 0);
        assert_eq!(tree[2].depth, 2);
    }

    #[test]
    fn overwrites_and_appends_files() {
        let mut fs = FileSystem::new();
        fs.write_file("/a.txt", b"hello").unwrap();
        fs.write_file("/a.txt", b"world").unwrap();
        assert_eq!(fs.read_file("/a.txt").unwrap(), b"world");

        fs.append_file("/a.txt", b"!").unwrap();
        assert_eq!(fs.read_file("/a.txt").unwrap(), b"world!");
        fs.append_file("/a.txt", b"").unwrap();
        assert_eq!(fs.read_file("/a.txt").unwrap(), b"world!");
        assert_eq!(fs.stats().bytes, 6);
    }

    #[test]
    fn removes_files_and_empty_folders() {
        let mut fs = FileSystem::new();
        fs.mkdir("/docs").unwrap();
        fs.write_file("/docs/a.txt", b"x").unwrap();
        fs.remove_file("/docs/a.txt").unwrap();
        fs.rmdir("/docs").unwrap();

        assert!(fs.list_dir("/").unwrap().is_empty());
        let stats = fs.stats();
        assert_eq!(stats.files, 0);
        assert_eq!(stats.folders, 1);
        assert_eq!(stats.bytes, 0);
        assert_eq!(stats.nodes, 1);
    }

    #[test]
    fn rejects_missing_paths_and_wrong_node_types() {
        let mut fs = FileSystem::new();
        assert_eq!(fs.read_file("/missing"), Err(FsError::NotFound));
        assert_eq!(fs.list_dir("/missing"), Err(FsError::NotFound));
        assert_eq!(fs.write_file("/missing/a", b"x"), Err(FsError::NotFound));
        assert_eq!(fs.append_file("/missing", b"x"), Err(FsError::NotFound));
        assert_eq!(fs.remove_file("/missing"), Err(FsError::NotFound));
        assert_eq!(fs.rmdir("/missing"), Err(FsError::NotFound));

        fs.mkdir("/docs").unwrap();
        fs.write_file("/docs/a.txt", b"x").unwrap();
        assert_eq!(fs.read_file("/docs"), Err(FsError::NotAFile));
        assert_eq!(fs.list_dir("/docs/a.txt"), Err(FsError::NotAFolder));
        assert_eq!(fs.write_file("/docs/a.txt/b", b"x"), Err(FsError::NotAFolder));
        assert_eq!(fs.mkdir("/docs/a.txt/b"), Err(FsError::NotAFolder));
        assert_eq!(fs.append_file("/docs", b"x"), Err(FsError::NotAFile));
        assert_eq!(fs.remove_file("/docs"), Err(FsError::NotAFile));
        assert_eq!(fs.rmdir("/docs/a.txt"), Err(FsError::NotAFolder));
        assert_eq!(fs.rmdir("/docs"), Err(FsError::NotEmpty));

        assert_eq!(fs.remove_file("/"), Err(FsError::IsRoot));
        assert_eq!(fs.rmdir("/"), Err(FsError::IsRoot));
        assert_eq!(fs.mkdir("/"), Err(FsError::AlreadyExists));
        assert_eq!(fs.write_file("/", b"x"), Err(FsError::NotAFile));
        assert_eq!(fs.read_file("/"), Err(FsError::NotAFile));
        assert_eq!(fs.append_file("/", b"x"), Err(FsError::NotAFile));
    }

    #[test]
    fn rejects_name_clashes() {
        let mut fs = FileSystem::new();
        fs.mkdir("/docs").unwrap();
        assert_eq!(fs.mkdir("/docs"), Err(FsError::AlreadyExists));
        fs.write_file("/docs/a.txt", b"one").unwrap();
        assert_eq!(fs.mkdir("/docs/a.txt"), Err(FsError::AlreadyExists));
        fs.write_file("/docs/a.txt", b"two").unwrap();
        assert_eq!(fs.read_file("/docs/a.txt").unwrap(), b"two");
        assert_eq!(fs.stats().nodes, 3);
    }

    #[test]
    fn rejects_invalid_paths_and_names() {
        let mut fs = FileSystem::new();
        assert_eq!(fs.mkdir("docs"), Err(FsError::InvalidPath));
        assert_eq!(fs.mkdir(""), Err(FsError::InvalidPath));
        assert_eq!(fs.mkdir("/."), Err(FsError::InvalidName));
        assert_eq!(fs.mkdir("/.."), Err(FsError::InvalidName));
        assert_eq!(fs.mkdir("/a b"), Err(FsError::InvalidName));
        assert_eq!(fs.mkdir("/bad!name"), Err(FsError::InvalidName));
        assert_eq!(fs.mkdir("/a/b"), Err(FsError::NotFound));

        let long_name = "a".repeat(MAX_NAME_LEN + 1);
        assert_eq!(fs.mkdir(&format!("/{long_name}")), Err(FsError::InvalidName));

        let long_path = format!("/{}", "a".repeat(MAX_PATH_LEN));
        assert_eq!(fs.mkdir(&long_path), Err(FsError::PathTooLong));

        let mut deep = String::new();
        for _ in 0..=MAX_DEPTH {
            deep.push_str("/a");
        }
        assert_eq!(fs.mkdir(&deep), Err(FsError::TooDeep));
    }

    #[test]
    fn enforces_file_size_limit() {
        let mut fs = FileSystem::new();
        let full = alloc::vec![0x5au8; MAX_FILE_SIZE];
        fs.write_file("/big.bin", &full).unwrap();
        assert_eq!(fs.read_file("/big.bin").unwrap().len(), MAX_FILE_SIZE);

        assert_eq!(fs.append_file("/big.bin", b"x"), Err(FsError::TooLarge));
        assert_eq!(fs.read_file("/big.bin").unwrap().len(), MAX_FILE_SIZE);

        let too_big = alloc::vec![0u8; MAX_FILE_SIZE + 1];
        assert_eq!(fs.write_file("/too.bin", &too_big), Err(FsError::TooLarge));
        assert_eq!(fs.read_file("/too.bin"), Err(FsError::NotFound));
        assert_eq!(fs.append_file("/missing", b"x"), Err(FsError::NotFound));
    }

    #[test]
    fn enforces_node_limit_and_reuses_freed_slots() {
        let mut fs = FileSystem::new();
        for index in 0..(MAX_NODES - 1) {
            let path = format!("/f{index}");
            fs.write_file(&path, b"x").unwrap();
        }
        assert_eq!(fs.stats().nodes, MAX_NODES);
        assert_eq!(fs.write_file("/overflow", b"x"), Err(FsError::LimitReached));
        assert_eq!(fs.mkdir("/overflow"), Err(FsError::LimitReached));

        fs.remove_file("/f0").unwrap();
        fs.write_file("/reused", b"y").unwrap();
        assert_eq!(fs.stats().nodes, MAX_NODES);
        assert_eq!(fs.read_file("/reused").unwrap(), b"y");
    }

    #[test]
    fn enforces_depth_limit() {
        let mut fs = FileSystem::new();
        let mut path = String::new();
        for _ in 0..MAX_DEPTH {
            path.push_str("/d");
            fs.mkdir(&path).unwrap();
        }
        let too_deep = format!("{path}/x");
        assert_eq!(fs.mkdir(&too_deep), Err(FsError::TooDeep));
        assert_eq!(fs.write_file(&too_deep, b"x"), Err(FsError::TooDeep));
    }

    #[test]
    fn tree_and_stats_are_sorted() {
        let mut fs = FileSystem::new();
        fs.mkdir("/b").unwrap();
        fs.mkdir("/a").unwrap();
        fs.write_file("/a/z.txt", b"zz").unwrap();
        fs.write_file("/a/a.txt", b"a").unwrap();

        let tree = fs.tree();
        let names: Vec<&str> = tree.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["/", "a", "a.txt", "z.txt", "b"]);
        assert_eq!(tree[1].depth, 1);
        assert_eq!(tree[2].depth, 2);
        assert_eq!(tree[4].depth, 1);

        let stats = fs.stats();
        assert_eq!(stats.files, 2);
        assert_eq!(stats.folders, 3);
        assert_eq!(stats.bytes, 3);
        assert_eq!(stats.nodes, 5);
    }

    #[test]
    fn root_and_empty_paths_behave_clearly() {
        let fs = FileSystem::new();
        assert!(fs.list_dir("/").unwrap().is_empty());
        assert!(fs.list_dir("//").unwrap().is_empty());
        let tree = fs.tree();
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].name, "/");
        assert!(tree[0].is_folder);
        assert_eq!(fs.stats().folders, 1);
        assert_eq!(fs.stats().nodes, 1);
    }

    // ------------------------------------------------------------------
    // Permission tests
    // ------------------------------------------------------------------

    #[test]
    fn owner_group_other_permission_checks_and_admin_override() {
        let mut fs = FileSystem::new();
        let a = alice();
        let b = bob();
        fs.mkdir_as(Actor::owner(), "/work").unwrap();
        fs.chown_as(Actor::owner(), "/work", 1000, perms::USERS_GID).unwrap();
        fs.write_file_as(a, "/work/mine.txt", b"secret").unwrap();
        // Default umask gives owner-only file and folder.
        assert_eq!(fs.meta("/work").unwrap().mode, 0o700);
        assert_eq!(fs.meta("/work/mine.txt").unwrap().mode, 0o600);
        assert_eq!(fs.meta("/work/mine.txt").unwrap().uid, 1000);
        assert_eq!(fs.meta("/work/mine.txt").unwrap().gid, perms::USERS_GID);

        assert_eq!(fs.read_file_as(a, "/work/mine.txt").unwrap(), b"secret");
        // Bob cannot traverse alice's 0700 folder even if the file were readable.
        assert_eq!(
            fs.read_file_as(b, "/work/mine.txt"),
            Err(FsError::PermissionDenied)
        );
        assert_eq!(fs.list_dir_as(b, "/work"), Err(FsError::PermissionDenied));
        // Admin bypasses permission checks and can read the private file.
        assert_eq!(
            fs.read_file_as(Actor::owner(), "/work/mine.txt").unwrap(),
            b"secret"
        );

        // Make the folder and file shareable with the users group.
        fs.chmod_as(a, "/work", 0o750).unwrap();
        fs.chmod_as(a, "/work/mine.txt", 0o640).unwrap();
        assert_eq!(fs.read_file_as(b, "/work/mine.txt").unwrap(), b"secret");
        assert_eq!(
            fs.write_file_as(b, "/work/mine.txt", b"x"),
            Err(FsError::PermissionDenied)
        );
        assert_eq!(
            fs.append_file_as(b, "/work/mine.txt", b"x"),
            Err(FsError::PermissionDenied)
        );
    }

    #[test]
    fn group_write_and_other_bits_work() {
        let mut fs = FileSystem::new();
        let a = alice();
        let b = bob();
        let c = Actor {
            uid: 1002,
            gid: 200,
            is_admin: false,
        };
        fs.mkdir_as(Actor::owner(), "/share").unwrap();
        fs.chown_as(Actor::owner(), "/share", 1000, perms::USERS_GID).unwrap();
        fs.chmod_as(a, "/share", 0o755).unwrap();
        fs.write_file_as(a, "/share/group.txt", b"one").unwrap();
        fs.chmod_as(a, "/share/group.txt", 0o664).unwrap();
        // Bob shares gid 100, so he can read and write.
        assert!(fs.append_file_as(b, "/share/group.txt", b"two").is_ok());
        assert_eq!(fs.read_file_as(b, "/share/group.txt").unwrap(), b"onetwo");
        // Carol has another gid: other class only has read.
        assert_eq!(fs.read_file_as(c, "/share/group.txt").unwrap(), b"onetwo");
        assert_eq!(
            fs.append_file_as(c, "/share/group.txt", b"x"),
            Err(FsError::PermissionDenied)
        );
        // chmod 0644 removes group write.
        fs.chmod_as(a, "/share/group.txt", 0o644).unwrap();
        assert_eq!(
            fs.append_file_as(b, "/share/group.txt", b"x"),
            Err(FsError::PermissionDenied)
        );
    }

    #[test]
    fn directory_traverse_and_create_remove_rules() {
        let mut fs = FileSystem::new();
        let a = alice();
        let b = bob();
        fs.mkdir_as(Actor::owner(), "/home").unwrap();
        fs.chmod_as(Actor::owner(), "/home", 0o755).unwrap();
        fs.mkdir_as(Actor::owner(), "/home/alice").unwrap();
        fs.chown_as(Actor::owner(), "/home/alice", 1000, perms::USERS_GID).unwrap();
        fs.mkdir_as(Actor::owner(), "/home/bob").unwrap();
        fs.chown_as(Actor::owner(), "/home/bob", 1001, perms::USERS_GID).unwrap(); // 0700
        fs.write_file_as(b, "/home/bob/private.txt", b"bob only").unwrap();

        assert_eq!(fs.read_file_as(a, "/home/bob/private.txt"), Err(FsError::PermissionDenied));
        assert_eq!(fs.list_dir_as(a, "/home/bob"), Err(FsError::PermissionDenied));
        assert_eq!(fs.stat_as(a, "/home/bob"), Ok(fs.meta("/home/bob").unwrap()));
        assert_eq!(fs.write_file_as(a, "/home/bob/hack.txt", b"x"), Err(FsError::PermissionDenied));
        assert_eq!(fs.remove_file_as(a, "/home/bob/private.txt"), Err(FsError::PermissionDenied));
        assert_eq!(fs.chmod_as(a, "/home/bob", 0o777), Err(FsError::PermissionDenied));
        assert_eq!(fs.chown_as(a, "/home/bob", 1000, 100), Err(FsError::PermissionDenied));

        // Bob reads his own file. Admin reads it too and can list the folder.
        assert_eq!(fs.read_file_as(b, "/home/bob/private.txt").unwrap(), b"bob only");
        assert_eq!(fs.read_file_as(Actor::owner(), "/home/bob/private.txt").unwrap(), b"bob only");
        assert_eq!(fs.list_dir_as(Actor::owner(), "/home/bob").unwrap().len(), 1);

        // Bob cannot create directly in /home (owned by alice, 0755).
        assert_eq!(fs.mkdir_as(b, "/home/evil").unwrap_err(), FsError::PermissionDenied);
        // Bob can chmod his own folder and file; cannot chown.
        fs.chmod_as(b, "/home/bob/private.txt", 0o600).unwrap();
        assert_eq!(fs.chown_as(b, "/home/bob/private.txt", 1000, 100), Err(FsError::PermissionDenied));
        // Admin can chown.
        fs.chown_as(Actor::owner(), "/home/bob/private.txt", 1000, perms::USERS_GID).unwrap();
        assert_eq!(fs.meta("/home/bob/private.txt").unwrap().uid, 1000);
        fs.chown_as(Actor::owner(), "/home/bob/private.txt", 1001, perms::USERS_GID).unwrap();

        // Group-execute on a folder allows traversal, not listing without read.
        fs.chmod_as(b, "/home/bob", 0o710).unwrap();
        // Alice is not in bob's owner group; other has no access.
        assert_eq!(fs.read_file_as(a, "/home/bob/private.txt"), Err(FsError::PermissionDenied));
        // Give other execute-only traverse on bob's folder (file is 0600 bob).
        fs.chmod_as(b, "/home/bob", 0o711).unwrap();
        assert_eq!(fs.read_file_as(a, "/home/bob/private.txt"), Err(FsError::PermissionDenied));
        assert_eq!(fs.list_dir_as(a, "/home/bob"), Err(FsError::PermissionDenied));
        // With file world-readable, traverse works even though listing does not.
        // Give the file another group so alice uses the other class bits.
        fs.chown_as(Actor::owner(), "/home/bob/private.txt", 1001, 0).unwrap();
        fs.chmod_as(b, "/home/bob/private.txt", 0o604).unwrap();
        assert_eq!(fs.read_file_as(a, "/home/bob/private.txt").unwrap(), b"bob only");
        assert_eq!(fs.list_dir_as(a, "/home/bob"), Err(FsError::PermissionDenied));

        // Only admin can remove an entry in /home (write+exec on parent).
        assert_eq!(fs.remove_file_as(b, "/home/bob/private.txt"), Ok(()));
    }

    #[test]
    fn write_overwrite_preserves_metadata_and_tree_hides_unreadable_folders() {
        let mut fs = FileSystem::new();
        let a = alice();
        let b = bob();
        fs.mkdir_as(Actor::owner(), "/pub").unwrap();
        fs.chown_as(Actor::owner(), "/pub", 1000, perms::USERS_GID).unwrap();
        fs.chmod_as(a, "/pub", 0o755).unwrap();
        fs.write_file_as(a, "/pub/file.txt", b"first").unwrap();
        fs.chmod_as(a, "/pub/file.txt", 0o666).unwrap();
        let before = fs.meta("/pub/file.txt").unwrap();
        fs.write_file_as(b, "/pub/file.txt", b"second").unwrap();
        let after = fs.meta("/pub/file.txt").unwrap();
        assert_eq!((before.uid, before.gid, before.mode), (after.uid, after.gid, after.mode));
        assert_eq!(after.size, 6);
        assert_eq!(fs.read_file("/pub/file.txt").unwrap(), b"second");

        fs.mkdir_as(Actor::owner(), "/private").unwrap();
        fs.chown_as(Actor::owner(), "/private", 1000, 100).unwrap();
        fs.write_file_as(a, "/private/hidden.txt", b"hidden").unwrap();
        let tree = fs.tree_as(b).unwrap();
        let names: Vec<&str> = tree.iter().map(|e| e.name.as_str()).collect();
        // Bob sees root and entries in root, but cannot list /private contents.
        assert!(names.contains(&"pub"));
        assert!(names.contains(&"private"));
        assert!(names.contains(&"file.txt"));
        assert!(!names.contains(&"hidden.txt"));
        // Alice can see her own private file in the tree.
        let tree_a = fs.tree_as(a).unwrap();
        let names_a: Vec<&str> = tree_a.iter().map(|e| e.name.as_str()).collect();
        assert!(names_a.contains(&"hidden.txt"));
    }

    #[test]
    fn read_only_and_new_file_owner_rules() {
        let mut fs = FileSystem::new();
        let a = alice();
        let b = bob();
        fs.write_file_as_with_mode(Actor::owner(), "/a.txt", b"data", None).unwrap();
        fs.chown_as(Actor::owner(), "/a.txt", 1000, perms::USERS_GID).unwrap();
        fs.chmod_as(a, "/a.txt", 0o644).unwrap();
        assert!(fs.read_file_as(b, "/a.txt").is_ok());
        assert_eq!(fs.write_file_as(b, "/a.txt", b"x"), Err(FsError::PermissionDenied));
        assert_eq!(fs.append_file_as(b, "/a.txt", b"x"), Err(FsError::PermissionDenied));
        // New file by bob in root is not allowed (root 0755 owner).
        assert_eq!(fs.write_file_as(b, "/b.txt", b"x"), Err(FsError::PermissionDenied));
        // Admin creates a file in root; create_mode is respected.
        fs.write_file_as_with_mode(Actor::owner(), "/prog", b"elf", Some(0o755)).unwrap();
        let meta = fs.meta("/prog").unwrap();
        assert_eq!((meta.uid, meta.gid, meta.mode), (0, 0, 0o755));
        // Default admin-created file uses the owner-only default.
        fs.write_file_as(Actor::owner(), "/plain", b"x").unwrap();
        assert_eq!(fs.meta("/plain").unwrap().mode, 0o600);
    }
}
