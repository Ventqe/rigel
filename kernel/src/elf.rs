//! Strict static ELF64 validation for x86_64 user programs.
//!
//! Nothing is mapped here. [`parse_elf64`] checks the header, every program
//! header and every PT_LOAD range before the kernel touches a page table.

use core::fmt;

pub const MAX_ELF_SEGMENTS: usize = 8;
pub const MAX_ELF_PAGES: usize = 1024;
pub const MAX_ELF_FILE_SIZE: usize = 65_536;
pub const ELF_STACK_TOP: u64 = 0x0000_0000_8000_0000;
pub const ELF_STACK_PAGES: u64 = 4;
pub const ELF_STACK_SIZE: u64 = ELF_STACK_PAGES * 4096;
pub const ELF_STACK_BOTTOM: u64 = ELF_STACK_TOP - ELF_STACK_SIZE;
pub const ELF_GUARD_START: u64 = ELF_STACK_BOTTOM - 4096;
pub const ELF_ADDR_LIMIT: u64 = 0x0000_0080_0000_0000;

const PAGE_SIZE: u64 = 4096;
const PT_LOAD: u32 = 1;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;
const ELF_HEADER_LEN: usize = 64;
const PROGRAM_HEADER_LEN: usize = 56;

/// Why an ELF file was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    NotElf,
    Not64Bit,
    NotLittleEndian,
    BadHeader,
    NotExecutable,
    NotX86_64,
    TooLargeFile,
    PhdrsOutOfRange,
    TooManySegments,
    NoLoadSegments,
    BadSegment,
    SegmentOutOfRange,
    SegmentNotAligned,
    WriteExecuteSegment,
    SegmentsOverlap,
    StackOverlap,
    TooLarge,
    BadEntry,
}

impl ElfError {
    pub fn as_str(self) -> &'static str {
        match self {
            ElfError::NotElf => "not an ELF file",
            ElfError::Not64Bit => "not a 64-bit ELF file",
            ElfError::NotLittleEndian => "not a little-endian ELF file",
            ElfError::BadHeader => "bad ELF header",
            ElfError::NotExecutable => "not an executable ELF (ET_EXEC required)",
            ElfError::NotX86_64 => "not an x86_64 ELF file",
            ElfError::TooLargeFile => "file is too large",
            ElfError::PhdrsOutOfRange => "program headers out of range",
            ElfError::TooManySegments => "too many PT_LOAD segments",
            ElfError::NoLoadSegments => "no PT_LOAD segments",
            ElfError::BadSegment => "invalid PT_LOAD segment",
            ElfError::SegmentOutOfRange => "segment is out of range",
            ElfError::SegmentNotAligned => "segment is not page aligned",
            ElfError::WriteExecuteSegment => "write+execute segment is not allowed",
            ElfError::SegmentsOverlap => "PT_LOAD segments overlap",
            ElfError::StackOverlap => "segment overlaps the user stack",
            ElfError::TooLarge => "program is too large",
            ElfError::BadEntry => "entry point is not in an executable segment",
        }
    }
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Permissions requested by one PT_LOAD segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentPerm {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl SegmentPerm {
    pub fn from_flags(p_flags: u32) -> Result<Self, ElfError> {
        let perm = Self {
            read: p_flags & PF_R != 0,
            write: p_flags & PF_W != 0,
            execute: p_flags & PF_X != 0,
        };
        if perm.is_write_exec() {
            return Err(ElfError::WriteExecuteSegment);
        }
        Ok(perm)
    }

    pub fn is_write_exec(self) -> bool {
        self.write && self.execute
    }
}

/// Page-table permission rule for a user page. A page is never writable and
/// executable at the same time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageFlags {
    pub writable: bool,
    pub executable: bool,
}

/// Returns the page mapping rule for `perm`, rejecting write+execute.
pub fn page_flags_for(perm: SegmentPerm) -> Result<PageFlags, ElfError> {
    if perm.is_write_exec() {
        return Err(ElfError::WriteExecuteSegment);
    }
    Ok(PageFlags {
        writable: perm.write,
        executable: perm.execute,
    })
}

/// One validated PT_LOAD segment. `vaddr` and `offset` are page aligned and
/// `memsz` is non-zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElfSegment {
    pub vaddr: u64,
    pub offset: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub perm: SegmentPerm,
}

impl ElfSegment {
    const fn empty() -> Self {
        Self {
            vaddr: 0,
            offset: 0,
            filesz: 0,
            memsz: 0,
            perm: SegmentPerm {
                read: false,
                write: false,
                execute: false,
            },
        }
    }

    /// First address after the pages covered by this segment.
    pub fn page_end(&self) -> u64 {
        align_up(self.vaddr.saturating_add(self.memsz))
    }

    pub fn page_count(&self) -> usize {
        ((self.page_end() - self.vaddr) / PAGE_SIZE) as usize
    }
}

/// A validated ELF64 executable image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElfImage {
    pub entry: u64,
    segments: [ElfSegment; MAX_ELF_SEGMENTS],
    pub count: usize,
    pub pages: usize,
}

impl ElfImage {
    pub fn segments(&self) -> &[ElfSegment] {
        &self.segments[..self.count]
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let slice = bytes.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn align_up(value: u64) -> u64 {
    match value.checked_add(PAGE_SIZE - 1) {
        Some(rounded) => rounded & !(PAGE_SIZE - 1),
        None => u64::MAX,
    }
}

/// Validates a static ELF64 x86_64 executable and returns its load plan.
pub fn parse_elf64(bytes: &[u8]) -> Result<ElfImage, ElfError> {
    if bytes.len() < 4 || &bytes[0..4] != b"\x7fELF" {
        return Err(ElfError::NotElf);
    }
    if bytes.len() > MAX_ELF_FILE_SIZE {
        return Err(ElfError::TooLargeFile);
    }
    if bytes.len() < ELF_HEADER_LEN {
        return Err(ElfError::BadHeader);
    }
    if bytes[4] != 2 {
        return Err(ElfError::Not64Bit);
    }
    if bytes[5] != 1 {
        return Err(ElfError::NotLittleEndian);
    }
    if bytes[6] != 1 {
        return Err(ElfError::BadHeader);
    }

    let e_type = read_u16(bytes, 16).ok_or(ElfError::BadHeader)?;
    if e_type != 2 {
        return Err(ElfError::NotExecutable);
    }
    let e_machine = read_u16(bytes, 18).ok_or(ElfError::BadHeader)?;
    if e_machine != 62 {
        return Err(ElfError::NotX86_64);
    }
    let e_version = read_u32(bytes, 20).ok_or(ElfError::BadHeader)?;
    if e_version != 1 {
        return Err(ElfError::BadHeader);
    }
    let entry = read_u64(bytes, 24).ok_or(ElfError::BadHeader)?;
    let phoff = read_u64(bytes, 32).ok_or(ElfError::BadHeader)?;
    let ehsize = read_u16(bytes, 52).ok_or(ElfError::BadHeader)?;
    let phentsize = read_u16(bytes, 54).ok_or(ElfError::BadHeader)?;
    let phnum = read_u16(bytes, 56).ok_or(ElfError::BadHeader)?;
    if ehsize as usize != ELF_HEADER_LEN || phentsize as usize != PROGRAM_HEADER_LEN {
        return Err(ElfError::BadHeader);
    }
    if phnum == 0 {
        return Err(ElfError::NoLoadSegments);
    }
    if phnum as usize > MAX_ELF_SEGMENTS {
        return Err(ElfError::TooManySegments);
    }
    let table_len = (phnum as u64)
        .checked_mul(PROGRAM_HEADER_LEN as u64)
        .ok_or(ElfError::PhdrsOutOfRange)?;
    let table_end = phoff
        .checked_add(table_len)
        .ok_or(ElfError::PhdrsOutOfRange)?;
    if table_end > bytes.len() as u64 {
        return Err(ElfError::PhdrsOutOfRange);
    }

    let mut image = ElfImage {
        entry,
        segments: [ElfSegment::empty(); MAX_ELF_SEGMENTS],
        count: 0,
        pages: 0,
    };
    let mut total_pages: u64 = 0;

    for index in 0..phnum as usize {
        let offset = phoff as usize + index * PROGRAM_HEADER_LEN;
        let p_type = read_u32(bytes, offset).ok_or(ElfError::BadSegment)?;
        if p_type != PT_LOAD {
            continue;
        }
        let p_flags = read_u32(bytes, offset + 4).ok_or(ElfError::BadSegment)?;
        let p_offset = read_u64(bytes, offset + 8).ok_or(ElfError::BadSegment)?;
        let p_vaddr = read_u64(bytes, offset + 16).ok_or(ElfError::BadSegment)?;
        let p_filesz = read_u64(bytes, offset + 32).ok_or(ElfError::BadSegment)?;
        let p_memsz = read_u64(bytes, offset + 40).ok_or(ElfError::BadSegment)?;
        let perm = SegmentPerm::from_flags(p_flags)?;
        let _ = page_flags_for(perm)?;

        if p_memsz == 0 {
            return Err(ElfError::BadSegment);
        }
        if p_filesz > p_memsz {
            return Err(ElfError::BadSegment);
        }
        if p_vaddr < 0x1000 {
            return Err(ElfError::SegmentOutOfRange);
        }
        if p_vaddr % PAGE_SIZE != 0 || p_offset % PAGE_SIZE != 0 {
            return Err(ElfError::SegmentNotAligned);
        }
        let file_end = p_offset
            .checked_add(p_filesz)
            .ok_or(ElfError::SegmentOutOfRange)?;
        if file_end > bytes.len() as u64 {
            return Err(ElfError::SegmentOutOfRange);
        }
        let end = p_vaddr
            .checked_add(p_memsz)
            .ok_or(ElfError::SegmentOutOfRange)?;
        if end > ELF_ADDR_LIMIT {
            return Err(ElfError::SegmentOutOfRange);
        }
        let page_end = align_up(end);
        if page_end == u64::MAX || page_end > ELF_ADDR_LIMIT {
            return Err(ElfError::SegmentOutOfRange);
        }
        if p_vaddr < ELF_STACK_TOP && page_end > ELF_GUARD_START {
            return Err(ElfError::StackOverlap);
        }
        for existing in &image.segments[..image.count] {
            let existing_end = existing.page_end();
            if p_vaddr < existing_end && existing.vaddr < page_end {
                return Err(ElfError::SegmentsOverlap);
            }
        }
        let pages = (page_end - p_vaddr) / PAGE_SIZE;
        total_pages = total_pages.checked_add(pages).ok_or(ElfError::TooLarge)?;
        if total_pages > MAX_ELF_PAGES as u64 {
            return Err(ElfError::TooLarge);
        }
        if image.count >= MAX_ELF_SEGMENTS {
            return Err(ElfError::TooManySegments);
        }
        image.segments[image.count] = ElfSegment {
            vaddr: p_vaddr,
            offset: p_offset,
            filesz: p_filesz,
            memsz: p_memsz,
            perm,
        };
        image.count += 1;
        image.pages = total_pages as usize;
    }

    if image.count == 0 {
        return Err(ElfError::NoLoadSegments);
    }
    let entry_ok = image.segments[..image.count].iter().any(|segment| {
        segment.perm.execute
            && entry >= segment.vaddr
            && entry < segment.vaddr.saturating_add(segment.memsz)
    });
    if !entry_ok {
        return Err(ElfError::BadEntry);
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn put_u16(buf: &mut [u8], offset: usize, value: u16) {
        buf[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(buf: &mut [u8], offset: usize, value: u32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(buf: &mut [u8], offset: usize, value: u64) {
        buf[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    #[derive(Clone, Copy)]
    struct Seg {
        flags: u32,
        vaddr: u64,
        offset: u64,
        filesz: u64,
        memsz: u64,
    }

    fn build_elf(entry: u64, segs: &[Seg], file_len: usize) -> Vec<u8> {
        let header_total = 64 + 56 * segs.len();
        let len = file_len.max(header_total);
        let mut buf = vec![0u8; len];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[4] = 2;
        buf[5] = 1;
        buf[6] = 1;
        put_u16(&mut buf, 16, 2);
        put_u16(&mut buf, 18, 62);
        put_u32(&mut buf, 20, 1);
        put_u64(&mut buf, 24, entry);
        put_u64(&mut buf, 32, 64);
        put_u16(&mut buf, 52, 64);
        put_u16(&mut buf, 54, 56);
        put_u16(&mut buf, 56, segs.len() as u16);
        for (index, seg) in segs.iter().enumerate() {
            let off = 64 + index * 56;
            put_u32(&mut buf, off, PT_LOAD);
            put_u32(&mut buf, off + 4, seg.flags);
            put_u64(&mut buf, off + 8, seg.offset);
            put_u64(&mut buf, off + 16, seg.vaddr);
            put_u64(&mut buf, off + 32, seg.filesz);
            put_u64(&mut buf, off + 40, seg.memsz);
            put_u64(&mut buf, off + 48, 4096);
        }
        buf
    }

    fn valid_segments() -> [Seg; 2] {
        [
            Seg {
                flags: PF_R | PF_X,
                vaddr: 0x4000_0000,
                offset: 0,
                filesz: 0x100,
                memsz: 0x200,
            },
            Seg {
                flags: PF_R | PF_W,
                vaddr: 0x4000_1000,
                offset: 0x1000,
                filesz: 0x80,
                memsz: 0x2000,
            },
        ]
    }

    #[test]
    fn accepts_valid_image_and_exposes_segments() {
        let segs = valid_segments();
        let bytes = build_elf(0x4000_0010, &segs, 0x2000);
        let image = parse_elf64(&bytes).unwrap();
        assert_eq!(image.entry, 0x4000_0010);
        assert_eq!(image.count, 2);
        assert_eq!(image.segments().len(), 2);
        assert_eq!(image.pages, 3);
        let first = image.segments()[0];
        assert_eq!(first.vaddr, 0x4000_0000);
        assert_eq!(first.page_end(), 0x4000_1000);
        assert_eq!(first.page_count(), 1);
        assert!(first.perm.read && first.perm.execute && !first.perm.write);
        let second = image.segments()[1];
        assert_eq!(second.page_count(), 2);
        assert!(second.perm.write && !second.perm.execute);
    }

    #[test]
    fn ignores_non_load_program_headers() {
        let mut bytes = build_elf(0x4000_0000, &valid_segments(), 0x2000);
        // Turn the second PT_LOAD into PT_GNU_STACK (0x6474e551).
        put_u32(&mut bytes, 64 + 56, 0x6474_e551);
        let image = parse_elf64(&bytes).unwrap();
        assert_eq!(image.count, 1);
        assert_eq!(image.pages, 1);
    }

    #[test]
    fn rejects_bad_magic_class_endian_and_header_fields() {
        let good = build_elf(0x4000_0000, &valid_segments(), 0x2000);
        let mut bytes = good.clone();
        bytes[0] = b'X';
        assert_eq!(parse_elf64(&bytes), Err(ElfError::NotElf));
        assert_eq!(parse_elf64(&[]), Err(ElfError::NotElf));
        assert_eq!(parse_elf64(b"not an elf"), Err(ElfError::NotElf));
        let mut bytes = good.clone();
        bytes[4] = 1;
        assert_eq!(parse_elf64(&bytes), Err(ElfError::Not64Bit));
        let mut bytes = good.clone();
        bytes[5] = 2;
        assert_eq!(parse_elf64(&bytes), Err(ElfError::NotLittleEndian));
        let mut bytes = good.clone();
        bytes[6] = 0;
        assert_eq!(parse_elf64(&bytes), Err(ElfError::BadHeader));
        let mut bytes = good.clone();
        put_u16(&mut bytes, 16, 3);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::NotExecutable));
        let mut bytes = good.clone();
        put_u16(&mut bytes, 18, 183);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::NotX86_64));
        let mut bytes = good.clone();
        put_u32(&mut bytes, 20, 2);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::BadHeader));
        let mut bytes = good.clone();
        put_u16(&mut bytes, 52, 32);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::BadHeader));
        let mut bytes = good.clone();
        put_u16(&mut bytes, 54, 32);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::BadHeader));
        assert_eq!(parse_elf64(&good[..40]), Err(ElfError::BadHeader));
        let too_big = vec![0u8; MAX_ELF_FILE_SIZE + 1];
        let mut too_big = too_big;
        too_big[0..4].copy_from_slice(b"\x7fELF");
        assert_eq!(parse_elf64(&too_big), Err(ElfError::TooLargeFile));
    }

    #[test]
    fn rejects_bad_program_header_table() {
        let good = build_elf(0x4000_0000, &valid_segments(), 0x2000);
        let mut bytes = good.clone();
        put_u16(&mut bytes, 56, 0);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::NoLoadSegments));
        let mut bytes = good.clone();
        put_u16(&mut bytes, 56, 9);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::TooManySegments));
        let mut bytes = good.clone();
        put_u64(&mut bytes, 32, 0x2000);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::PhdrsOutOfRange));
        let mut bytes = good.clone();
        put_u64(&mut bytes, 32, u64::MAX - 8);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::PhdrsOutOfRange));
        let mut bytes = good.clone();
        put_u32(&mut bytes, 64, 0x6474_e551);
        put_u32(&mut bytes, 64 + 56, 0x6474_e551);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::NoLoadSegments));
    }

    #[test]
    fn rejects_bad_segment_sizes_offsets_and_alignment() {
        let one = |seg: Seg, file_len: usize| build_elf(0x4000_0000, &[seg], file_len);
        let base = Seg {
            flags: PF_R | PF_X,
            vaddr: 0x4000_0000,
            offset: 0,
            filesz: 0x100,
            memsz: 0x100,
        };
        let check = |bytes: &[u8], error: ElfError| assert_eq!(parse_elf64(bytes), Err(error));
        check(&one(Seg { memsz: 0, filesz: 0, ..base }, 0x1000), ElfError::BadSegment);
        check(
            &one(Seg { filesz: 0x200, memsz: 0x100, ..base }, 0x1000),
            ElfError::BadSegment,
        );
        check(
            &one(Seg { vaddr: 0xf00, ..base }, 0x1000),
            ElfError::SegmentOutOfRange,
        );
        check(
            &one(Seg { vaddr: 0x4000_0010, ..base }, 0x1000),
            ElfError::SegmentNotAligned,
        );
        check(
            &one(Seg { offset: 0x10, ..base }, 0x1000),
            ElfError::SegmentNotAligned,
        );
        check(
            &one(Seg { filesz: 0x200, memsz: 0x200, offset: 0x1000, ..base }, 0x1000),
            ElfError::SegmentOutOfRange,
        );
        let mut bytes = one(Seg { filesz: 0x100, memsz: 0x100, ..base.clone() }, 0x1000);
        put_u64(&mut bytes, 64 + 40, u64::MAX);
        check(&bytes, ElfError::SegmentOutOfRange);
        check(
            &one(
                Seg {
                    vaddr: ELF_ADDR_LIMIT - 0x1000,
                    memsz: 0x2000,
                    ..base.clone()
                },
                0x1000,
            ),
            ElfError::SegmentOutOfRange,
        );
        check(
            &one(
                Seg {
                    vaddr: 0x4000_0000,
                    memsz: (MAX_ELF_PAGES as u64 + 9) * 4096,
                    ..base.clone()
                },
                0x1000,
            ),
            ElfError::TooLarge,
        );
    }

    #[test]
    fn rejects_write_execute_overlap_stack_overlap_and_bad_entry() {
        let segs = valid_segments();
        let good = build_elf(0x4000_0000, &segs, 0x3000);
        let mut bytes = good.clone();
        put_u32(&mut bytes, 64 + 4, PF_R | PF_W | PF_X);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::WriteExecuteSegment));

        let mut bytes = good.clone();
        put_u32(&mut bytes, 64 + 4, PF_R | PF_W);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::BadEntry));

        let mut bytes = good.clone();
        put_u64(&mut bytes, 24, 0);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::BadEntry));

        let mut bytes = good.clone();
        put_u64(&mut bytes, 24, 0x4000_1000);
        assert_eq!(parse_elf64(&bytes), Err(ElfError::BadEntry));

        let overlap = build_elf(
            0x4000_0000,
            &[
                Seg {
                    flags: PF_R | PF_X,
                    vaddr: 0x4000_0000,
                    offset: 0,
                    filesz: 0x10,
                    memsz: 0x1800,
                },
                Seg {
                    flags: PF_R | PF_W,
                    vaddr: 0x4000_1000,
                    offset: 0x1000,
                    filesz: 0x10,
                    memsz: 0x10,
                },
            ],
            0x3000,
        );
        assert_eq!(parse_elf64(&overlap), Err(ElfError::SegmentsOverlap));

        let stack = build_elf(
            0x4000_0000,
            &[Seg {
                flags: PF_R | PF_X,
                vaddr: ELF_GUARD_START - 0x1000,
                offset: 0,
                filesz: 0x10,
                memsz: 0x2000,
            }],
            0x1000,
        );
        assert_eq!(parse_elf64(&stack), Err(ElfError::StackOverlap));

        let stack2 = build_elf(
            0x4000_0000,
            &[Seg {
                flags: PF_R | PF_X,
                vaddr: ELF_GUARD_START,
                offset: 0,
                filesz: 0x10,
                memsz: 0x10,
            }],
            0x1000,
        );
        assert_eq!(parse_elf64(&stack2), Err(ElfError::StackOverlap));
    }

    #[test]
    fn permission_mapping_never_allows_write_and_execute() {
        let rx = SegmentPerm::from_flags(PF_R | PF_X).unwrap();
        assert_eq!(page_flags_for(rx), Ok(PageFlags { writable: false, executable: true }));
        let rw = SegmentPerm::from_flags(PF_R | PF_W).unwrap();
        assert_eq!(page_flags_for(rw), Ok(PageFlags { writable: true, executable: false }));
        let ro = SegmentPerm::from_flags(PF_R).unwrap();
        assert_eq!(page_flags_for(ro), Ok(PageFlags { writable: false, executable: false }));
        let rwx = SegmentPerm::from_flags(PF_R | PF_W | PF_X);
        assert_eq!(rwx, Err(ElfError::WriteExecuteSegment));
        assert_eq!(
            page_flags_for(SegmentPerm { read: true, write: true, execute: true }),
            Err(ElfError::WriteExecuteSegment)
        );
        assert_eq!(
            page_flags_for(SegmentPerm { read: false, write: true, execute: true }),
            Err(ElfError::WriteExecuteSegment)
        );
        assert!(SegmentPerm::from_flags(PF_R | PF_X).unwrap().is_write_exec() == false);
    }

    #[test]
    fn error_messages_are_plain_strings() {
        let errors = [
            ElfError::NotElf,
            ElfError::Not64Bit,
            ElfError::NotLittleEndian,
            ElfError::BadHeader,
            ElfError::NotExecutable,
            ElfError::NotX86_64,
            ElfError::TooLargeFile,
            ElfError::PhdrsOutOfRange,
            ElfError::TooManySegments,
            ElfError::NoLoadSegments,
            ElfError::BadSegment,
            ElfError::SegmentOutOfRange,
            ElfError::SegmentNotAligned,
            ElfError::WriteExecuteSegment,
            ElfError::SegmentsOverlap,
            ElfError::StackOverlap,
            ElfError::TooLarge,
            ElfError::BadEntry,
        ];
        for error in errors {
            assert!(!error.as_str().is_empty());
            assert!(!error.as_str().contains('\n'));
            assert_eq!(alloc::format!("{}", error), error.as_str());
        }
    }
}
