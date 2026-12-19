//! In-memory pipe ring buffers for shell pipelines and `fork`/`exec`.
//! Pure, fixed-size and host-testable.

use crate::syscall::{ERR_BAD_FD, ERR_HANDLES_FULL, ERR_IO};

/// Bytes held by one pipe before writers see a full buffer.
pub const PIPE_CAPACITY: usize = 4096;
/// Number of live pipes the kernel can keep at the same time.
pub const MAX_PIPES: usize = 8;

/// One unidirectional pipe. `head` is the next byte to read and `len` is the
/// number of unread bytes. Writes stop at `PIPE_CAPACITY` and return the
/// number of bytes accepted; empty reads return 0 so callers can check
/// `is_eof()` instead of blocking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeBuffer {
    data: [u8; PIPE_CAPACITY],
    head: usize,
    len: usize,
    reader_closed: bool,
    writer_closed: bool,
}

impl Default for PipeBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl PipeBuffer {
    pub const fn new() -> Self {
        Self {
            data: [0; PIPE_CAPACITY],
            head: 0,
            len: 0,
            reader_closed: false,
            writer_closed: false,
        }
    }

    /// Writes as many bytes as fit in the ring. Returns the number written.
    /// A closed read end means no reader can consume data, so that is an
    /// error (`ERR_IO`). A closed write end is also refused (`ERR_BAD_FD`).
    pub fn write(&mut self, bytes: &[u8]) -> Result<usize, i64> {
        if self.writer_closed {
            return Err(ERR_BAD_FD);
        }
        if self.reader_closed {
            return Err(ERR_IO);
        }
        let room = PIPE_CAPACITY - self.len;
        let count = bytes.len().min(room);
        for &byte in &bytes[..count] {
            let tail = (self.head + self.len) % PIPE_CAPACITY;
            self.data[tail] = byte;
            self.len += 1;
        }
        Ok(count)
    }

    /// Reads up to `out.len()` bytes. Returns 0 when the buffer is empty.
    pub fn read(&mut self, out: &mut [u8]) -> usize {
        if self.reader_closed || out.is_empty() {
            return 0;
        }
        let count = out.len().min(self.len);
        for (index, slot) in out[..count].iter_mut().enumerate() {
            *slot = self.data[(self.head + index) % PIPE_CAPACITY];
        }
        self.head = (self.head + count) % PIPE_CAPACITY;
        self.len -= count;
        if self.len == 0 {
            self.head = 0;
        }
        count
    }

    /// Marks the read end closed. Later writes fail and buffered bytes are
    /// dropped (nobody can read them).
    pub fn close_reader(&mut self) {
        self.reader_closed = true;
        self.len = 0;
        self.head = 0;
    }

    /// Marks the write end closed. Readers still drain buffered bytes and then
    /// see EOF.
    pub fn close_writer(&mut self) {
        self.writer_closed = true;
    }

    pub fn is_reader_closed(&self) -> bool {
        self.reader_closed
    }

    pub fn is_writer_closed(&self) -> bool {
        self.writer_closed
    }

    /// True when both ends are closed and the pipe can be removed.
    pub fn is_finished(&self) -> bool {
        self.reader_closed && self.writer_closed
    }

    /// True when a reader has drained all bytes and no writer remains.
    pub fn is_eof(&self) -> bool {
        self.writer_closed && self.len == 0
    }

    pub fn bytes_available(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn is_full(&self) -> bool {
        self.len == PIPE_CAPACITY
    }

    /// Clears buffered bytes without closing either end.
    pub fn flush(&mut self) -> usize {
        let dropped = self.len;
        self.len = 0;
        self.head = 0;
        dropped
    }
}

/// Fixed table of pipe buffers addressed by small ids.
#[derive(Debug)]
pub struct PipeTable {
    slots: [Option<PipeBuffer>; MAX_PIPES],
}

impl Default for PipeTable {
    fn default() -> Self {
        Self::new()
    }
}

impl PipeTable {
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; MAX_PIPES],
        }
    }

    /// Creates a pipe and returns its id (0..MAX_PIPES).
    pub fn create(&mut self) -> Result<usize, i64> {
        let Some(id) = self.slots.iter().position(|slot| slot.is_none()) else {
            return Err(ERR_HANDLES_FULL);
        };
        self.slots[id] = Some(PipeBuffer::new());
        Ok(id)
    }

    fn slot_of(id: usize) -> Option<usize> {
        if id < MAX_PIPES {
            Some(id)
        } else {
            None
        }
    }

    pub fn get(&self, id: usize) -> Option<&PipeBuffer> {
        Self::slot_of(id).and_then(|index| self.slots[index].as_ref())
    }

    pub fn get_mut(&mut self, id: usize) -> Option<&mut PipeBuffer> {
        Self::slot_of(id).and_then(|index| self.slots[index].as_mut())
    }

    /// Closes the read end of pipe `id` and removes the pipe when both ends
    /// are closed. Returns false for an unknown id.
    pub fn close_read(&mut self, id: usize) -> bool {
        let removed = {
            let Some(pipe) = self.get_mut(id) else {
                return false;
            };
            pipe.close_reader();
            pipe.is_finished()
        };
        if removed {
            self.remove(id);
        }
        true
    }

    /// Closes the write end of pipe `id` and removes the pipe when both ends
    /// are closed. Returns false for an unknown id.
    pub fn close_write(&mut self, id: usize) -> bool {
        let removed = {
            let Some(pipe) = self.get_mut(id) else {
                return false;
            };
            pipe.close_writer();
            pipe.is_finished()
        };
        if removed {
            self.remove(id);
        }
        true
    }

    /// Frees the slot of pipe `id`, if it exists.
    pub fn remove(&mut self, id: usize) -> Option<PipeBuffer> {
        let index = Self::slot_of(id)?;
        self.slots[index].take()
    }

    pub fn count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_read_partial_and_wraparound() {
        let mut pipe = PipeBuffer::new();
        assert_eq!(pipe.bytes_available(), 0);
        assert_eq!(pipe.write(b"hello").unwrap(), 5);
        assert_eq!(pipe.bytes_available(), 5);
        let mut first = [0u8; 2];
        assert_eq!(pipe.read(&mut first), 2);
        assert_eq!(&first, b"he");
        assert_eq!(pipe.bytes_available(), 3);
        // Write past the physical end of the array to force wrap-around.
        assert_eq!(pipe.write(b"world").unwrap(), 5);
        let mut rest = [0u8; 16];
        let count = pipe.read(&mut rest);
        assert_eq!(count, 8);
        assert_eq!(&rest[..count], b"lloworld");
        assert!(pipe.is_empty());
        assert_eq!(pipe.read(&mut rest), 0);
    }

    #[test]
    fn full_pipe_accepts_only_the_room_left() {
        let mut pipe = PipeBuffer::new();
        let chunk = [b'x'; 1024];
        assert_eq!(pipe.write(&chunk).unwrap(), 1024);
        assert_eq!(pipe.write(&chunk).unwrap(), 1024);
        assert_eq!(pipe.write(&chunk).unwrap(), 1024);
        assert_eq!(pipe.write(&chunk).unwrap(), 1024);
        assert!(pipe.is_full());
        assert_eq!(pipe.bytes_available(), PIPE_CAPACITY);
        assert_eq!(pipe.write(b"more").unwrap(), 0);
        let mut out = [0u8; PIPE_CAPACITY];
        assert_eq!(pipe.read(&mut out), PIPE_CAPACITY);
        assert!(pipe.is_empty());
        assert!(!pipe.is_full());
    }

    #[test]
    fn eof_needs_closed_writer_and_empty_buffer() {
        let mut pipe = PipeBuffer::new();
        assert!(!pipe.is_eof());
        pipe.write(b"abc").unwrap();
        pipe.close_writer();
        assert!(pipe.is_writer_closed());
        assert!(!pipe.is_eof());
        let mut out = [0u8; 8];
        assert_eq!(pipe.read(&mut out), 3);
        assert!(pipe.is_eof());
        assert_eq!(pipe.read(&mut out), 0);
        assert!(pipe.write(b"x").is_err());
    }

    #[test]
    fn closed_reader_rejects_writes_and_drops_data() {
        let mut pipe = PipeBuffer::new();
        pipe.write(b"data").unwrap();
        pipe.close_reader();
        assert!(pipe.is_reader_closed());
        assert!(pipe.is_empty());
        assert!(pipe.write(b"x").is_err());
        let mut out = [0u8; 4];
        assert_eq!(pipe.read(&mut out), 0);
        pipe.close_writer();
        assert!(pipe.is_finished());
    }

    #[test]
    fn flush_drops_bytes_without_closing() {
        let mut pipe = PipeBuffer::new();
        pipe.write(b"12345").unwrap();
        assert_eq!(pipe.flush(), 5);
        assert!(pipe.is_empty());
        assert!(!pipe.is_writer_closed());
        pipe.write(b"ok").unwrap();
        let mut out = [0u8; 4];
        assert_eq!(pipe.read(&mut out), 2);
        assert_eq!(&out[..2], b"ok");
    }

    #[test]
    fn pipe_table_creates_frees_and_removes_finished_pipes() {
        let mut table = PipeTable::new();
        assert!(table.is_empty());
        let a = table.create().unwrap();
        let b = table.create().unwrap();
        assert_ne!(a, b);
        assert_eq!(table.count(), 2);
        table.get_mut(a).unwrap().write(b"abc").unwrap();
        assert!(table.close_write(a));
        assert!(table.get(a).unwrap().is_writer_closed());
        assert_eq!(table.count(), 2);
        assert!(table.close_read(a));
        assert_eq!(table.count(), 1);
        assert!(table.get(a).is_none());
        // Freed id can be reused.
        let c = table.create().unwrap();
        assert_eq!(c, a);
        assert!(table.close_read(b));
        assert!(table.close_write(b));
        assert_eq!(table.count(), 1);
        assert!(!table.close_read(99));
        assert!(!table.close_write(99));
        assert!(table.get(99).is_none());
        assert!(table.get_mut(99).is_none());
    }

    #[test]
    fn table_full_returns_clean_error() {
        let mut table = PipeTable::new();
        for _ in 0..MAX_PIPES {
            assert!(table.create().is_ok());
        }
        assert_eq!(table.count(), MAX_PIPES);
        assert_eq!(table.create(), Err(ERR_HANDLES_FULL));
        table.remove(0);
        assert!(table.create().is_ok());
    }
}
