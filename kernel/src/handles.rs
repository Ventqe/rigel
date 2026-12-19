//! Per-process file handle table for the `open`, `read`, `write` and `close`
//! syscalls. Pure and host-testable.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::syscall::{
    ERR_BAD_ARG, ERR_BAD_FD, ERR_HANDLES_FULL, ERR_NOT_WRITABLE, ERR_TOO_LARGE, OPEN_APPEND,
    OPEN_READ, OPEN_WRITE,
};

pub const MAX_HANDLES: usize = 8;
pub const FIRST_FILE_FD: u64 = 3;
pub const MAX_FILE_SIZE: usize = 65_536;

/// One open file. The bytes live in the handle while it is open; the kernel
/// copies them to and from AegisFS on open, write and close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHandle {
    pub path: String,
    pub data: Vec<u8>,
    pub pos: usize,
    pub writable: bool,
    pub append: bool,
    pub dirty: bool,
}

/// A small table of open files. File descriptors start at 3 because 0, 1 and
/// 2 are keyboard input, stdout and stderr.
#[derive(Debug, Clone)]
pub struct HandleTable {
    slots: Vec<Option<FileHandle>>,
}

impl Default for HandleTable {
    fn default() -> Self {
        Self::new()
    }
}

impl HandleTable {
    pub fn new() -> Self {
        Self {
            slots: vec![None; MAX_HANDLES],
        }
    }

    fn index_of(fd: u64) -> Option<usize> {
        if fd < FIRST_FILE_FD {
            return None;
        }
        let index = (fd - FIRST_FILE_FD) as usize;
        if index >= MAX_HANDLES {
            None
        } else {
            Some(index)
        }
    }

    /// Opens a handle and returns its file descriptor (3 and up).
    pub fn open(&mut self, path: String, data: Vec<u8>, flags: u32) -> Result<u64, i64> {
        let (writable, append) = match flags {
            OPEN_READ => (false, false),
            OPEN_WRITE => (true, false),
            OPEN_APPEND => (true, true),
            _ => return Err(ERR_BAD_ARG),
        };
        if data.len() > MAX_FILE_SIZE {
            return Err(ERR_TOO_LARGE);
        }
        let Some(index) = self.slots.iter().position(|slot| slot.is_none()) else {
            return Err(ERR_HANDLES_FULL);
        };
        self.slots[index] = Some(FileHandle {
            path,
            data,
            pos: 0,
            writable,
            append,
            dirty: false,
        });
        Ok(FIRST_FILE_FD + index as u64)
    }

    pub fn get(&self, fd: u64) -> Option<&FileHandle> {
        Self::index_of(fd).and_then(|index| self.slots[index].as_ref())
    }

    pub fn get_mut(&mut self, fd: u64) -> Option<&mut FileHandle> {
        Self::index_of(fd).and_then(|index| self.slots[index].as_mut())
    }

    /// Closes one handle. The slot becomes free for a later `open`.
    pub fn close(&mut self, fd: u64) -> Result<(), i64> {
        let Some(index) = Self::index_of(fd) else {
            return Err(ERR_BAD_FD);
        };
        if self.slots[index].take().is_none() {
            return Err(ERR_BAD_FD);
        }
        Ok(())
    }

    /// Reads up to `out.len()` bytes from the current position.
    pub fn read(&mut self, fd: u64, out: &mut [u8]) -> Result<usize, i64> {
        let handle = self.get_mut(fd).ok_or(ERR_BAD_FD)?;
        if handle.pos >= handle.data.len() || out.is_empty() {
            return Ok(0);
        }
        let count = out.len().min(handle.data.len() - handle.pos);
        out[..count].copy_from_slice(&handle.data[handle.pos..handle.pos + count]);
        handle.pos += count;
        Ok(count)
    }

    /// Writes bytes at the current position (or at the end for append).
    pub fn write(&mut self, fd: u64, bytes: &[u8]) -> Result<usize, i64> {
        let handle = self.get_mut(fd).ok_or(ERR_BAD_FD)?;
        if !handle.writable {
            return Err(ERR_NOT_WRITABLE);
        }
        if bytes.is_empty() {
            return Ok(0);
        }
        if handle.append {
            handle.pos = handle.data.len();
        }
        let end = handle
            .pos
            .checked_add(bytes.len())
            .ok_or(ERR_TOO_LARGE)?;
        let new_len = handle.data.len().max(end);
        if new_len > MAX_FILE_SIZE {
            return Err(ERR_TOO_LARGE);
        }
        if handle.pos > handle.data.len() {
            handle.data.resize(handle.pos, 0);
        }
        if end > handle.data.len() {
            handle.data.resize(end, 0);
        }
        handle.data[handle.pos..end].copy_from_slice(bytes);
        handle.pos = end;
        handle.dirty = true;
        Ok(bytes.len())
    }

    /// Drops every handle and returns how many were open.
    pub fn close_all(&mut self) -> usize {
        let mut closed = 0;
        for slot in &mut self.slots {
            if slot.take().is_some() {
                closed += 1;
            }
        }
        closed
    }

    pub fn len(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn bytes(text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    #[test]
    fn opens_reads_partially_and_reaches_eof() {
        let mut table = HandleTable::new();
        assert!(table.is_empty());
        let fd = table.open("/a.txt".to_string(), bytes("hello"), OPEN_READ).unwrap();
        assert_eq!(fd, 3);
        assert_eq!(table.len(), 1);
        let mut buf = [0u8; 2];
        assert_eq!(table.read(fd, &mut buf), Ok(2));
        assert_eq!(&buf, b"he");
        let mut buf = [0u8; 8];
        assert_eq!(table.read(fd, &mut buf), Ok(3));
        assert_eq!(&buf[..3], b"llo");
        assert_eq!(table.read(fd, &mut buf), Ok(0));
        assert_eq!(table.get(fd).unwrap().path, "/a.txt");
        assert_eq!(table.close(fd), Ok(()));
        assert!(table.is_empty());
    }

    #[test]
    fn writes_overwrite_append_and_mark_dirty() {
        let mut table = HandleTable::new();
        let fd = table.open("/w.txt".to_string(), Vec::new(), OPEN_WRITE).unwrap();
        assert_eq!(table.write(fd, b"abc"), Ok(3));
        assert_eq!(table.write(fd, b"de"), Ok(2));
        assert_eq!(table.get(fd).unwrap().data, b"abcde");
        assert!(table.get(fd).unwrap().dirty);
        let fd2 = table.open("/a.txt".to_string(), bytes("xy"), OPEN_APPEND).unwrap();
        assert_eq!(table.write(fd2, b"z"), Ok(1));
        assert_eq!(table.get(fd2).unwrap().data, b"xyz");
        // Overwrite in the middle with a fresh write handle opened on "abcde".
        let fd3 = table.open("/w.txt".to_string(), bytes("abcde"), OPEN_WRITE).unwrap();
        assert_eq!(table.write(fd3, b"XYZ"), Ok(3));
        assert_eq!(table.get(fd3).unwrap().data, b"XYZde");
        // Reading a writable handle returns data from its current position.
        let mut buf = [0u8; 8];
        assert_eq!(table.read(fd3, &mut buf), Ok(2));
        assert_eq!(&buf[..2], b"de");
    }

    #[test]
    fn read_only_handles_reject_writes_and_bad_fds_are_errors() {
        let mut table = HandleTable::new();
        let fd = table.open("/r".to_string(), bytes("data"), OPEN_READ).unwrap();
        assert_eq!(table.write(fd, b"x"), Err(ERR_NOT_WRITABLE));
        assert_eq!(table.close(fd), Ok(()));
        assert_eq!(table.close(fd), Err(ERR_BAD_FD));
        assert_eq!(table.read(fd, &mut [0u8; 1]), Err(ERR_BAD_FD));
        assert_eq!(table.write(fd, b"x"), Err(ERR_BAD_FD));
        assert_eq!(table.read(0, &mut [0u8; 1]), Err(ERR_BAD_FD));
        assert_eq!(table.read(2, &mut [0u8; 1]), Err(ERR_BAD_FD));
        assert!(table.get(1).is_none());
        assert!(table.get_mut(11).is_none());
        assert!(table.get(11).is_none());
    }

    #[test]
    fn table_fills_and_reuses_slots() {
        let mut table = HandleTable::new();
        let mut fds = Vec::new();
        for index in 0..MAX_HANDLES {
            let fd = table
                .open(alloc::format!("/f{index}"), Vec::new(), OPEN_READ)
                .unwrap();
            assert_eq!(fd, FIRST_FILE_FD + index as u64);
            fds.push(fd);
        }
        assert_eq!(table.len(), MAX_HANDLES);
        assert_eq!(
            table.open("/full".to_string(), Vec::new(), OPEN_READ),
            Err(ERR_HANDLES_FULL)
        );
        assert_eq!(table.close(fds[2]), Ok(()));
        let reused = table.open("/new".to_string(), Vec::new(), OPEN_READ).unwrap();
        assert_eq!(reused, fds[2]);
        assert_eq!(table.len(), MAX_HANDLES);
        assert_eq!(table.close_all(), MAX_HANDLES);
        assert!(table.is_empty());
        assert_eq!(table.close_all(), 0);
    }

    #[test]
    fn rejects_bad_flags_and_oversized_data() {
        let mut table = HandleTable::new();
        assert_eq!(table.open("/x".to_string(), Vec::new(), 3), Err(ERR_BAD_ARG));
        assert_eq!(table.open("/x".to_string(), Vec::new(), 99), Err(ERR_BAD_ARG));
        let big = vec![0u8; MAX_FILE_SIZE + 1];
        assert_eq!(table.open("/big".to_string(), big, OPEN_READ), Err(ERR_TOO_LARGE));
        let fd = table.open("/x".to_string(), Vec::new(), OPEN_WRITE).unwrap();
        let big = vec![1u8; MAX_FILE_SIZE + 1];
        assert_eq!(table.write(fd, &big), Err(ERR_TOO_LARGE));
        assert_eq!(table.write(fd, &big[..1]), Ok(1));
    }

    #[test]
    fn write_sparse_extends_with_zeros_and_append_uses_end() {
        let mut table = HandleTable::new();
        let fd = table.open("/s".to_string(), bytes("abc"), OPEN_WRITE).unwrap();
        {
            let handle = table.get_mut(fd).unwrap();
            handle.pos = 5;
        }
        assert_eq!(table.write(fd, b"Q"), Ok(1));
        assert_eq!(table.get(fd).unwrap().data, b"abc\0\0Q");
        let fd = table.open("/s2".to_string(), bytes("ab"), OPEN_APPEND).unwrap();
        assert_eq!(table.write(fd, b"cd"), Ok(2));
        assert_eq!(table.get(fd).unwrap().data, b"abcd");
        assert_eq!(table.write(fd, b"ef"), Ok(2));
        assert_eq!(table.get(fd).unwrap().data, b"abcdef");
    }
}
