//! User process table, owned resources and address-space cleanup helpers.
//! Pure and host-testable.

use alloc::string::String;
use alloc::vec::Vec;

use crate::handles::HandleTable;
use crate::syscall::{MemRegion, MAX_IO_LEN};

pub const MAX_USER_PROCESSES: usize = 5;
pub const FIRST_USER_PID: u64 = 100;

/// Tracks the frames and memory regions owned by one user address space.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddressSpace {
    pub pml4_phys: u64,
    pub frames: Vec<u64>,
    pub regions: Vec<MemRegion>,
}

impl AddressSpace {
    pub const fn new(pml4_phys: u64) -> Self {
        Self {
            pml4_phys,
            frames: Vec::new(),
            regions: Vec::new(),
        }
    }

    pub fn add_frame(&mut self, frame: u64) {
        self.frames.push(frame);
    }

    /// Adds a non-empty, non-overlapping mapped region.
    pub fn add_region(&mut self, region: MemRegion) -> bool {
        if region.end <= region.start {
            return false;
        }
        for existing in &self.regions {
            if region.start < existing.end && existing.start < region.end {
                return false;
            }
        }
        self.regions.push(region);
        true
    }

    /// True when some mapped region contains the range with the permission.
    pub fn validate(&self, ptr: u64, len: u64, writable: bool) -> bool {
        if len == 0 {
            return true;
        }
        if len > MAX_IO_LEN {
            return false;
        }
        self.regions.iter().any(|region| region.contains(ptr, len, writable))
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn region_count(&self) -> usize {
        self.regions.len()
    }

    /// Returns every owned frame exactly once and clears the tracked regions.
    pub fn release(&mut self) -> Vec<u64> {
        let frames = core::mem::take(&mut self.frames);
        self.regions.clear();
        self.pml4_phys = 0;
        frames
    }
}

/// All resources owned by one running user process.
#[derive(Debug, Clone)]
pub struct ProcessResources {
    pub pid: u64,
    pub parent_pid: u64,
    pub name: String,
    pub space: AddressSpace,
    pub handles: HandleTable,
}

/// Resources returned when a process slot is cleaned up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedProcess {
    pub pid: u64,
    pub name: String,
    pub frames: Vec<u64>,
    pub regions_cleared: usize,
    pub handles_closed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcError {
    BadSlot,
    SlotTaken,
}

impl ProcError {
    pub fn as_str(self) -> &'static str {
        match self {
            ProcError::BadSlot => "process slot is out of range",
            ProcError::SlotTaken => "process slot is already in use",
        }
    }
}

/// Fixed-size table of user process resources with monotonic process ids.
#[derive(Debug)]
pub struct ProcessTable {
    slots: [Option<ProcessResources>; MAX_USER_PROCESSES],
    next_pid: u64,
}

impl ProcessTable {
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; MAX_USER_PROCESSES],
            next_pid: FIRST_USER_PID,
        }
    }

    /// Places resources in `slot` and assigns the next free pid.
    pub fn spawn(
        &mut self,
        slot: usize,
        name: String,
        space: AddressSpace,
    ) -> Result<u64, ProcError> {
        if slot >= MAX_USER_PROCESSES {
            return Err(ProcError::BadSlot);
        }
        if self.slots[slot].is_some() {
            return Err(ProcError::SlotTaken);
        }
        let pid = self.next_pid;
        self.next_pid = self.next_pid.wrapping_add(1);
        self.slots[slot] = Some(ProcessResources {
            pid,
            parent_pid: 0,
            name,
            space,
            handles: HandleTable::new(),
        });
        Ok(pid)
    }

    /// Places a forked child in `slot`: new pid, same name and parent pid, a
    /// copy of the parent's handle table and the supplied cloned address space.
    pub fn spawn_forked(
        &mut self,
        slot: usize,
        parent_slot: usize,
        parent_pid: u64,
        space: AddressSpace,
    ) -> Result<u64, ProcError> {
        if slot >= MAX_USER_PROCESSES {
            return Err(ProcError::BadSlot);
        }
        if self.slots.get(parent_slot).and_then(|p| p.as_ref()).is_none() {
            return Err(ProcError::BadSlot);
        }
        if self.slots[slot].is_some() {
            return Err(ProcError::SlotTaken);
        }
        let parent = self.slots.get(parent_slot).and_then(|p| p.as_ref()).ok_or(ProcError::BadSlot)?;
        let name = parent.name.clone();
        let handles = parent.handles.clone();
        let pid = self.next_pid;
        self.next_pid = self.next_pid.wrapping_add(1);
        self.slots[slot] = Some(ProcessResources {
            pid,
            parent_pid,
            name,
            space,
            handles,
        });
        Ok(pid)
    }

    /// Finds the slot of a live process with `pid`.
    pub fn slot_of_pid_any(&self, pid: u64) -> Option<usize> {
        self.slot_of_pid(pid)
    }

    pub fn get(&self, slot: usize) -> Option<&ProcessResources> {
        self.slots.get(slot).and_then(|slot| slot.as_ref())
    }

    pub fn get_mut(&mut self, slot: usize) -> Option<&mut ProcessResources> {
        self.slots.get_mut(slot).and_then(|slot| slot.as_mut())
    }

    pub fn is_used(&self, slot: usize) -> bool {
        self.slots.get(slot).map(|slot| slot.is_some()).unwrap_or(false)
    }

    pub fn count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    pub fn slot_of_pid(&self, pid: u64) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.as_ref().map(|p| p.pid == pid).unwrap_or(false))
    }

    pub fn pid_of(&self, slot: usize) -> Option<u64> {
        self.get(slot).map(|process| process.pid)
    }

    pub fn name_of(&self, slot: usize) -> Option<&str> {
        self.get(slot).map(|process| process.name.as_str())
    }

    /// Removes one process, closing its handles and releasing its address
    /// space frames. The caller frees the returned frames in the allocator.
    pub fn remove(&mut self, slot: usize) -> Option<RemovedProcess> {
        let mut process = self.slots.get_mut(slot)?.take()?;
        let handles_closed = process.handles.close_all();
        let regions_cleared = process.space.region_count();
        let frames = process.space.release();
        Some(RemovedProcess {
            pid: process.pid,
            name: process.name,
            frames,
            regions_cleared,
            handles_closed,
        })
    }
}

impl Default for ProcessTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handles::FIRST_FILE_FD;
    use alloc::string::ToString;
    use alloc::vec;

    fn region(start: u64, end: u64, writable: bool) -> MemRegion {
        MemRegion {
            start,
            end,
            readable: true,
            writable,
            executable: !writable,
        }
    }

    fn space_with_frames() -> AddressSpace {
        let mut space = AddressSpace::new(0x1000);
        space.add_frame(0x1000);
        space.add_frame(0x2000);
        space.add_frame(0x3000);
        assert!(space.add_region(region(0x4000_0000, 0x4000_2000, false)));
        assert!(space.add_region(region(0x8000_0000 - 0x4000, 0x8000_0000, true)));
        space
    }

    #[test]
    fn address_space_validates_and_releases_all_frames_once() {
        let mut space = space_with_frames();
        assert_eq!(space.frame_count(), 3);
        assert_eq!(space.region_count(), 2);
        assert!(space.validate(0x4000_0000, 8, false));
        assert!(!space.validate(0x4000_0000, 8, true));
        assert!(space.validate(0x8000_0000 - 8, 8, true));
        assert!(!space.validate(0x8000_0000, 1, true));
        assert!(!space.validate(0x4000_0000, MAX_IO_LEN + 1, false));
        assert!(!space.validate(u64::MAX - 1, 8, true));
        assert!(!space.add_region(region(0x4000_1000, 0x4000_3000, true)));
        assert!(!space.add_region(region(0x5000, 0x5000, false)));

        let frames = space.release();
        assert_eq!(frames, vec![0x1000, 0x2000, 0x3000]);
        assert_eq!(space.pml4_phys, 0);
        assert_eq!(space.frame_count(), 0);
        assert_eq!(space.region_count(), 0);
        assert!(space.release().is_empty());
        assert!(!space.validate(0x4000_0000, 8, false));
    }

    #[test]
    fn spawns_pids_monotonically_and_reuses_slots() {
        let mut table = ProcessTable::new();
        assert_eq!(table.count(), 0);
        assert_eq!(table.slot_of_pid(FIRST_USER_PID), None);
        let pid1 = table
            .spawn(0, "hello".to_string(), AddressSpace::new(0x1000))
            .unwrap();
        assert_eq!(pid1, FIRST_USER_PID);
        assert!(table.is_used(0));
        assert_eq!(table.count(), 1);
        assert_eq!(table.slot_of_pid(pid1), Some(0));
        assert_eq!(table.pid_of(0), Some(pid1));
        assert_eq!(table.name_of(0), Some("hello"));

        let pid2 = table
            .spawn(1, "spin".to_string(), AddressSpace::new(0x2000))
            .unwrap();
        assert_eq!(pid2, FIRST_USER_PID + 1);
        assert_ne!(pid1, pid2);
        assert_eq!(table.count(), 2);

        assert_eq!(
            table.spawn(0, "again".to_string(), AddressSpace::new(0x3000)),
            Err(ProcError::SlotTaken)
        );
        assert_eq!(
            table.spawn(MAX_USER_PROCESSES, "bad".to_string(), AddressSpace::new(0)),
            Err(ProcError::BadSlot)
        );
        assert_eq!(table.get(MAX_USER_PROCESSES).is_none(), true);
        assert_eq!(table.remove(MAX_USER_PROCESSES).is_none(), true);
        assert_eq!(table.count(), 2);

        let removed = table.remove(0).unwrap();
        assert_eq!(removed.pid, pid1);
        assert_eq!(removed.name, "hello");
        assert!(!table.is_used(0));
        assert_eq!(table.count(), 1);
        let pid3 = table
            .spawn(0, "cat".to_string(), AddressSpace::new(0x4000))
            .unwrap();
        assert_eq!(pid3, FIRST_USER_PID + 2);
        assert_eq!(table.slot_of_pid(pid1), None);
        assert_eq!(table.slot_of_pid(pid3), Some(0));
    }

    #[test]
    fn remove_closes_handles_clears_regions_and_returns_frames() {
        let mut table = ProcessTable::new();
        let pid = table
            .spawn(2, "cat".to_string(), space_with_frames())
            .unwrap();
        {
            let process = table.get_mut(2).unwrap();
            let fd = process
                .handles
                .open("/a.txt".to_string(), b"abc".to_vec(), 0)
                .unwrap();
            assert_eq!(fd, FIRST_FILE_FD);
            process.handles.open("/b.txt".to_string(), vec![], 0).unwrap();
        }
        assert_eq!(table.get(2).unwrap().handles.len(), 2);
        assert_eq!(table.get(2).unwrap().handles.get(3).unwrap().path, "/a.txt");

        let removed = table.remove(2).unwrap();
        assert_eq!(removed.pid, pid);
        assert_eq!(removed.name, "cat");
        assert_eq!(removed.frames, vec![0x1000, 0x2000, 0x3000]);
        assert_eq!(removed.regions_cleared, 2);
        assert_eq!(removed.handles_closed, 2);
        assert!(!table.is_used(2));
        assert!(table.remove(2).is_none());
        assert_eq!(table.count(), 0);
    }

    #[test]
    fn fills_all_slots_and_cleans_them_independently() {
        let mut table = ProcessTable::new();
        for slot in 0..MAX_USER_PROCESSES {
            let mut space = AddressSpace::new(0x1000 + slot as u64);
            space.add_frame(0x1000 + slot as u64);
            let pid = table
                .spawn(slot, alloc::format!("p{slot}"), space)
                .unwrap();
            assert_eq!(pid, FIRST_USER_PID + slot as u64);
        }
        assert_eq!(table.count(), MAX_USER_PROCESSES);
        assert_eq!(
            table.spawn(0, "extra".to_string(), AddressSpace::new(0)),
            Err(ProcError::SlotTaken)
        );
        for slot in 0..MAX_USER_PROCESSES {
            let removed = table.remove(slot).unwrap();
            assert_eq!(removed.frames, vec![0x1000 + slot as u64]);
        }
        assert_eq!(table.count(), 0);
        let mut space = AddressSpace::new(0x9000);
        space.add_frame(0x9000);
        let pid = table.spawn(MAX_USER_PROCESSES - 1, "last".to_string(), space).unwrap();
        assert_eq!(pid, FIRST_USER_PID + MAX_USER_PROCESSES as u64);
    }

    #[test]
    fn fork_copies_handles_and_address_space_without_sharing_removal() {
        let mut table = ProcessTable::new();
        let mut parent_space = space_with_frames();
        let fd = parent_space.region_count();
        assert!(fd > 0);
        let parent_pid = table.spawn(0, "parent".to_string(), parent_space).unwrap();
        // Give the parent a file handle, then fork it.
        let open = table.get_mut(0).unwrap();
        let fd = open.handles.open("/note.txt".to_string(), vec![1, 2, 3], 0).unwrap();
        assert_eq!(fd, FIRST_FILE_FD);
        let child_space = table.get(0).unwrap().space.clone();
        let child_pid = table.spawn_forked(1, 0, parent_pid, child_space).unwrap();
        assert_ne!(child_pid, parent_pid);
        let child = table.get(1).unwrap();
        assert_eq!(child.parent_pid, parent_pid);
        assert_eq!(child.name, "parent");
        assert_eq!(child.space.frame_count(), table.get(0).unwrap().space.frame_count());
        assert_eq!(child.space.region_count(), table.get(0).unwrap().space.region_count());
        assert_eq!(child.handles.len(), table.get(0).unwrap().handles.len());
        assert!(child.handles.get(FIRST_FILE_FD).is_some());
        let parent_removed = table.remove(0).unwrap();
        assert_eq!(parent_removed.frames.len(), 3);
        // Removing the parent must not free or disturb the child's copy.
        let child_removed = table.remove(1).unwrap();
        assert_eq!(child_removed.frames.len(), 3);
        assert_eq!(table.count(), 0);
    }

    #[test]
    fn fork_rejects_full_table_and_bad_parent() {
        let mut table = ProcessTable::new();
        for slot in 0..MAX_USER_PROCESSES {
            let mut space = AddressSpace::new(0x1000 + slot as u64);
            space.add_frame(0x1000 + slot as u64);
            table.spawn(slot, alloc::format!("p{slot}"), space).unwrap();
        }
        let parent_pid = table.get(0).unwrap().pid;
        assert_eq!(
            table.spawn_forked(1, 0, parent_pid, AddressSpace::new(0x2000)),
            Err(ProcError::SlotTaken)
        );
        assert_eq!(
            table.spawn_forked(MAX_USER_PROCESSES, 0, parent_pid, AddressSpace::new(0x2000)),
            Err(ProcError::BadSlot)
        );
        assert_eq!(
            table.spawn_forked(0, 99, parent_pid, AddressSpace::new(0x2000)),
            Err(ProcError::BadSlot)
        );
    }

    #[test]
    fn process_error_messages_are_plain_strings() {
        assert!(!ProcError::BadSlot.as_str().is_empty());
        assert!(!ProcError::SlotTaken.as_str().is_empty());
        assert_ne!(ProcError::BadSlot.as_str(), ProcError::SlotTaken.as_str());
    }
}
