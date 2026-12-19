//! Kernel tasks and a round-robin preemptive scheduler.
//!
//! Tasks 0..3 are built-in kernel tasks: `shell` (the boot thread, which uses
//! the bootloader stack), `ticker` and `counter` (each with its own 32 KiB
//! static stack). Task slots 3..8 hold up to five user programs, each with its
//! own address space, pid and dedicated 32 KiB kernel stack for ring-3
//! entries. The 100 Hz timer interrupt calls [`on_tick`], which saves the
//! current task's callee-saved registers and stack pointer, picks the next
//! ready task in round-robin order, and loads its saved context.
//!
//! The switch happens inside the timer interrupt, so each task keeps its own
//! interrupt frame on its own stack. A new task starts through a small
//! trampoline that executes `iretq` into the task entry function with
//! interrupts enabled; a user task enters ring 3 the same way.

use core::arch::global_asm;
use core::sync::atomic::{AtomicU64, Ordering};

use kernel::proc::MAX_USER_PROCESSES;

use crate::gdt;
use crate::interrupts;
use crate::sync::SpinLock;
use crate::vmm;

pub const MAX_TASKS: usize = 8;
pub const TASK_STACK_SIZE: usize = 32 * 1024;
/// Scheduler task index of user process slot 0. User slots are 3..=7.
pub const FIRST_USER_TASK: usize = 3;
pub const MAX_USER_SLOTS: usize = MAX_USER_PROCESSES;
const TASK_NAME_LEN: usize = 24;

static mut TICKER_STACK: [u8; TASK_STACK_SIZE] = [0; TASK_STACK_SIZE];
static mut COUNTER_STACK: [u8; TASK_STACK_SIZE] = [0; TASK_STACK_SIZE];

static TICKER_BEATS: AtomicU64 = AtomicU64::new(0);
static TICKER_LAST_TICK: AtomicU64 = AtomicU64::new(0);
static COUNTER_VALUE: AtomicU64 = AtomicU64::new(0);
static CURRENT_TASK: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Empty,
    Ready,
    Running,
    Finished,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Empty => "empty",
            TaskState::Ready => "ready",
            TaskState::Running => "running",
            TaskState::Finished => "finished",
        }
    }
}

/// Fixed-size, copyable task name without heap allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskName {
    bytes: [u8; TASK_NAME_LEN],
    len: usize,
}

impl TaskName {
    pub const fn empty() -> Self {
        Self {
            bytes: [0; TASK_NAME_LEN],
            len: 0,
        }
    }

    pub fn from_str(name: &str) -> Self {
        let mut bytes = [0u8; TASK_NAME_LEN];
        let mut len = 0;
        for &byte in name.as_bytes() {
            if len >= TASK_NAME_LEN {
                break;
            }
            bytes[len] = byte;
            len += 1;
        }
        Self { bytes, len }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("unknown")
    }
}

#[derive(Clone, Copy)]
struct Task {
    id: usize,
    name: TaskName,
    state: TaskState,
    saved_rsp: u64,
    stack_bottom: u64,
    stack_size: usize,
    uses_boot_stack: bool,
    runs: u64,
    switches: u64,
    ticks: u64,
    entry: fn(),
    cr3: u64,
    pid: u64,
    is_user: bool,
    exit_code: i64,
    killed: bool,
    signal: u32,
}

impl Task {
    const fn empty() -> Self {
        Self {
            id: 0,
            name: TaskName::empty(),
            state: TaskState::Empty,
            saved_rsp: 0,
            stack_bottom: 0,
            stack_size: 0,
            uses_boot_stack: false,
            runs: 0,
            switches: 0,
            ticks: 0,
            entry: noop,
            cr3: 0,
            pid: 0,
            is_user: false,
            exit_code: 0,
            killed: false,
            signal: 0,
        }
    }

    fn is_schedulable(&self) -> bool {
        matches!(self.state, TaskState::Ready | TaskState::Running)
    }
}

fn noop() {}

struct TaskTable {
    tasks: [Task; MAX_TASKS],
    current: usize,
    context_switches: u64,
    started: bool,
}

impl TaskTable {
    const fn new() -> Self {
        Self {
            tasks: [Task::empty(); MAX_TASKS],
            current: 0,
            context_switches: 0,
            started: false,
        }
    }

    fn pick_next(&self, current: usize) -> usize {
        for offset in 1..=MAX_TASKS {
            let index = (current + offset) % MAX_TASKS;
            if self.tasks[index].is_schedulable() {
                return index;
            }
        }
        current
    }

    fn set_user_stack_for(&self, task_index: usize) {
        if task_index >= FIRST_USER_TASK && task_index < FIRST_USER_TASK + MAX_USER_SLOTS {
            gdt::set_user_kernel_stack(gdt::user_kernel_stack_top_for(
                task_index - FIRST_USER_TASK,
            ));
        }
    }
}

static TASKS: SpinLock<TaskTable> = SpinLock::new(TaskTable::new());

/// A copy of one task's state for the `tasks` and `ps` commands.
#[derive(Clone, Copy)]
pub struct TaskSnapshot {
    pub id: usize,
    pub name: TaskName,
    pub state: TaskState,
    pub runs: u64,
    pub switches: u64,
    pub ticks: u64,
    pub stack_bottom: u64,
    pub stack_size: usize,
    pub uses_boot_stack: bool,
    pub pid: u64,
    pub is_user: bool,
}

/// A copy of the scheduler state for the `tasks` command.
#[derive(Clone, Copy)]
pub struct SchedulerSnapshot {
    pub tasks: [TaskSnapshot; MAX_TASKS],
    pub count: usize,
    pub context_switches: u64,
    pub ticker_beats: u64,
    pub ticker_last_tick: u64,
    pub counter_value: u64,
}

impl TaskSnapshot {
    const fn empty() -> Self {
        Self {
            id: 0,
            name: TaskName::empty(),
            state: TaskState::Ready,
            runs: 0,
            switches: 0,
            ticks: 0,
            stack_bottom: 0,
            stack_size: 0,
            uses_boot_stack: false,
            pid: 0,
            is_user: false,
        }
    }
}

/// Complete return frame for a forked child: the parent's saved general
/// registers (with RAX = 0) and the hardware iret frame to user code.
#[derive(Debug, Clone, Copy)]
pub struct UserReturnFrame {
    pub regs: [u64; 15],
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

// Saves the current task's callee-saved registers and stack pointer, then
// loads the next task's stack pointer and registers and returns into it.
global_asm!(
    ".global aegis_context_switch",
    "aegis_context_switch:",
    "    push rbp",
    "    push rbx",
    "    push r12",
    "    push r13",
    "    push r14",
    "    push r15",
    "    mov [rdi], rsp",
    "    mov rsp, rsi",
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop rbx",
    "    pop rbp",
    "    ret",
    ".global aegis_task_trampoline",
    "aegis_task_trampoline:",
    "    iretq",
    // Return path for a forked child: restore the saved general registers
    // (RAX = 0) and iretq to user mode.
    ".global aegis_user_return",
    "aegis_user_return:",
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop rbp",
    "    pop rbx",
    "    pop r11",
    "    pop r10",
    "    pop r9",
    "    pop r8",
    "    pop rdi",
    "    pop rsi",
    "    pop rdx",
    "    pop rcx",
    "    pop rax",
    "    iretq",
);

unsafe extern "C" {
    fn aegis_context_switch(old_rsp: *mut u64, new_rsp: u64);
    fn aegis_task_trampoline();
    fn aegis_user_return();
}

/// Creates the built-in tasks. Call after the heap is ready and before the
/// shell starts.
pub fn init() {
    let ticker_stack = core::ptr::addr_of_mut!(TICKER_STACK) as *mut u8;
    let counter_stack = core::ptr::addr_of_mut!(COUNTER_STACK) as *mut u8;
    let ticker_rsp = unsafe { prepare_stack(ticker_stack, TASK_STACK_SIZE, task_entry) };
    let counter_rsp = unsafe { prepare_stack(counter_stack, TASK_STACK_SIZE, task_entry) };

    let mut table = TASKS.lock();
    for index in 0..MAX_TASKS {
        table.tasks[index] = Task::empty();
    }
    table.tasks[0] = Task {
        id: 0,
        name: TaskName::from_str("shell"),
        state: TaskState::Running,
        saved_rsp: 0,
        stack_bottom: 0,
        stack_size: 0,
        uses_boot_stack: true,
        runs: 1,
        switches: 0,
        ticks: 0,
        entry: noop,
        cr3: 0,
        pid: 0,
        is_user: false,
        exit_code: 0,
        killed: false,
        signal: 0,
    };
    table.tasks[1] = Task {
        id: 1,
        name: TaskName::from_str("ticker"),
        state: TaskState::Ready,
        saved_rsp: ticker_rsp,
        stack_bottom: ticker_stack as u64,
        stack_size: TASK_STACK_SIZE,
        uses_boot_stack: false,
        runs: 0,
        switches: 0,
        ticks: 0,
        entry: ticker_entry,
        cr3: 0,
        pid: 1,
        is_user: false,
        exit_code: 0,
        killed: false,
        signal: 0,
    };
    table.tasks[2] = Task {
        id: 2,
        name: TaskName::from_str("counter"),
        state: TaskState::Ready,
        saved_rsp: counter_rsp,
        stack_bottom: counter_stack as u64,
        stack_size: TASK_STACK_SIZE,
        uses_boot_stack: false,
        runs: 0,
        switches: 0,
        ticks: 0,
        entry: counter_entry,
        cr3: 0,
        pid: 2,
        is_user: false,
        exit_code: 0,
        killed: false,
        signal: 0,
    };
    table.current = 0;
    table.context_switches = 0;
    table.started = true;
    CURRENT_TASK.store(0, Ordering::Relaxed);
}

/// Called from the timer interrupt on every tick. Updates the current task's
/// tick count and switches to the next task in round-robin order.
pub fn on_tick() {
    let (old_rsp_ptr, new_rsp, old_cr3, new_cr3) = {
        let mut table = TASKS.lock();
        if !table.started {
            return;
        }
        let current = table.current;
        if !table.tasks[current].is_schedulable() {
            return;
        }
        table.tasks[current].ticks = table.tasks[current].ticks.wrapping_add(1);

        let next = table.pick_next(current);
        if next == current {
            return;
        }

        table.tasks[current].state = TaskState::Ready;
        table.tasks[current].switches = table.tasks[current].switches.wrapping_add(1);
        table.tasks[next].state = TaskState::Running;
        table.tasks[next].runs = table.tasks[next].runs.wrapping_add(1);
        table.context_switches = table.context_switches.wrapping_add(1);
        table.current = next;
        CURRENT_TASK.store(next as u64, Ordering::Relaxed);
        table.set_user_stack_for(next);

        let old_ptr = &mut table.tasks[current].saved_rsp as *mut u64;
        let new_rsp = table.tasks[next].saved_rsp;
        let old_cr3 = cr3_for(table.tasks[current].cr3);
        let new_cr3 = cr3_for(table.tasks[next].cr3);
        (old_ptr, new_rsp, old_cr3, new_cr3)
    };

    // The lock is released before the switch. Interrupts are still disabled
    // because this runs inside the timer interrupt handler.
    if old_cr3 != new_cr3 {
        vmm::switch_cr3(new_cr3);
    }
    unsafe {
        aegis_context_switch(old_rsp_ptr, new_rsp);
    }
}

fn cr3_for(cr3: u64) -> u64 {
    if cr3 == 0 {
        vmm::kernel_pml4_phys()
    } else {
        cr3
    }
}

/// Creates a user task in scheduler slot `FIRST_USER_TASK + slot` and
/// prepares its kernel stack so the scheduler enters ring 3 through `iretq`.
pub fn spawn_user_task(
    slot: usize,
    pid: u64,
    name: &str,
    cr3: u64,
    user_entry: u64,
    user_rsp: u64,
) -> Result<(), &'static str> {
    if slot >= MAX_USER_SLOTS {
        return Err("user process slot is out of range");
    }
    let mut table = TASKS.lock();
    if !table.started {
        return Err("scheduler is not started");
    }
    let index = FIRST_USER_TASK + slot;
    if table.tasks[index].state != TaskState::Empty {
        return Err("user process slot is already in use");
    }
    let bottom = gdt::user_kernel_stack_bottom_for(slot);
    let saved_rsp = unsafe {
        prepare_user_stack(
            bottom as *mut u8,
            gdt::USER_KERNEL_STACK_SIZE,
            user_entry,
            user_rsp,
        )
    };
    table.tasks[index] = Task {
        id: index,
        name: TaskName::from_str(name),
        state: TaskState::Ready,
        saved_rsp,
        stack_bottom: bottom,
        stack_size: gdt::USER_KERNEL_STACK_SIZE,
        uses_boot_stack: false,
        runs: 0,
        switches: 0,
        ticks: 0,
        entry: noop,
        cr3,
        pid,
        is_user: true,
        exit_code: 0,
        killed: false,
        signal: 0,
    };
    Ok(())
}

/// Creates a forked user task that resumes the parent's saved user context
/// with RAX = 0 (the fork child return value).
pub fn spawn_forked_user_task(
    slot: usize,
    pid: u64,
    name: &str,
    cr3: u64,
    frame: &UserReturnFrame,
) -> Result<(), &'static str> {
    if slot >= MAX_USER_SLOTS {
        return Err("user process slot is out of range");
    }
    let mut table = TASKS.lock();
    if !table.started {
        return Err("scheduler is not started");
    }
    let index = FIRST_USER_TASK + slot;
    if table.tasks[index].state != TaskState::Empty {
        return Err("user process slot is already in use");
    }
    let bottom = gdt::user_kernel_stack_bottom_for(slot);
    let saved_rsp = unsafe {
        prepare_fork_stack(bottom as *mut u8, gdt::USER_KERNEL_STACK_SIZE, frame)
    };
    table.tasks[index] = Task {
        id: index,
        name: TaskName::from_str(name),
        state: TaskState::Ready,
        saved_rsp,
        stack_bottom: bottom,
        stack_size: gdt::USER_KERNEL_STACK_SIZE,
        uses_boot_stack: false,
        runs: 0,
        switches: 0,
        ticks: 0,
        entry: noop,
        cr3,
        pid,
        is_user: true,
        exit_code: 0,
        killed: false,
        signal: 0,
    };
    Ok(())
}

/// Returns true when the user task task-slot `slot` is occupied.
pub fn user_slot_used(slot: usize) -> bool {
    if slot >= MAX_USER_SLOTS {
        return false;
    }
    let table = TASKS.lock();
    table.tasks[FIRST_USER_TASK + slot].state != TaskState::Empty
}

/// Returns true when the user task in task-slot `slot` has finished or was
/// killed and is waiting to be reaped.
pub fn user_slot_finished(slot: usize) -> bool {
    if slot >= MAX_USER_SLOTS {
        return false;
    }
    let table = TASKS.lock();
    table.tasks[FIRST_USER_TASK + slot].state == TaskState::Finished
}

/// Returns `(exit_code, killed)` for a finished user task without clearing it.
pub fn task_result(slot: usize) -> Option<(i64, bool)> {
    task_result_signal(slot).map(|(code, killed, _)| (code, killed))
}

/// Returns `(exit_code, killed, signal)` for a finished user task.
pub fn task_result_signal(slot: usize) -> Option<(i64, bool, u32)> {
    if slot >= MAX_USER_SLOTS {
        return None;
    }
    let table = TASKS.lock();
    let task = &table.tasks[FIRST_USER_TASK + slot];
    if task.state == TaskState::Finished {
        Some((task.exit_code, task.killed, task.signal))
    } else {
        None
    }
}

/// Clears a finished user task slot. Does nothing for a task that is not
/// finished. The shell is never stored here.
pub fn reap_task(slot: usize) -> Option<(i64, bool)> {
    if slot >= MAX_USER_SLOTS {
        return None;
    }
    let mut table = TASKS.lock();
    let index = FIRST_USER_TASK + slot;
    if table.tasks[index].state != TaskState::Finished {
        return None;
    }
    let result = (table.tasks[index].exit_code, table.tasks[index].killed);
    table.tasks[index] = Task::empty();
    if table.current == index {
        table.current = 0;
        CURRENT_TASK.store(0, Ordering::Relaxed);
    }
    Some(result)
}

/// Result of a successful kill request for a user program.
#[derive(Debug, Clone, Copy)]
pub struct KilledTask {
    pub slot: usize,
    pub pid: u64,
    pub name: TaskName,
}

/// Marks the user program with `pid` as killed by `signal`. Kernel tasks and
/// the current task are refused. SIGKILL uses exit code 137, SIGTERM 143 and
/// SIGINT 130; the signal number is kept for `waitpid`.
pub fn signal_user_by_pid(pid: u64, signal: u32) -> Result<KilledTask, &'static str> {
    if signal != 2 && signal != 9 && signal != 15 {
        return Err("unsupported signal (use 2, 9 or 15)");
    }
    let mut table = TASKS.lock();
    if !table.started {
        return Err("scheduler is not started");
    }
    for index in 0..MAX_TASKS {
        let task = &table.tasks[index];
        if task.state == TaskState::Empty || task.pid != pid {
            continue;
        }
        if !task.is_user {
            return Err("that pid is a kernel task");
        }
        if index == table.current {
            return Err("cannot signal the current task");
        }
        if task.state == TaskState::Finished {
            return Err("user program has already finished");
        }
        let name = task.name;
        table.tasks[index].state = TaskState::Finished;
        table.tasks[index].killed = true;
        table.tasks[index].exit_code = 128 + signal as i64;
        table.tasks[index].signal = signal;
        table.tasks[index].switches = table.tasks[index].switches.wrapping_add(1);
        return Ok(KilledTask {
            slot: index - FIRST_USER_TASK,
            pid,
            name,
        });
    }
    Err("no task with that pid")
}

/// Marks a user slot as killed by `signal` (used for Ctrl+C).
pub fn signal_user_slot(slot: usize, signal: u32) -> bool {
    if slot >= MAX_USER_SLOTS {
        return false;
    }
    let index = FIRST_USER_TASK + slot;
    let mut table = TASKS.lock();
    let task = &mut table.tasks[index];
    if task.state == TaskState::Empty || task.state == TaskState::Finished {
        return false;
    }
    task.state = TaskState::Finished;
    task.killed = true;
    task.exit_code = 128 + signal as i64;
    task.signal = signal;
    true
}

/// Updates the current user task after `exec` swaps its address space/name.
pub fn set_current_user_image(cr3: u64, name: &str) {
    let mut table = TASKS.lock();
    let current = table.current;
    if current < MAX_TASKS && table.tasks[current].is_user {
        table.tasks[current].cr3 = cr3;
        table.tasks[current].name = TaskName::from_str(name);
    }
}

/// Yields the current task. Used by the `yield` syscall.
pub fn yield_current() {
    on_tick();
}

/// Ends the current user task with `exit_code` and switches to the next task.
pub fn exit_current_user(exit_code: i64) -> ! {
    finish_current_user(exit_code, false)
}

/// Kills the current user task after a fault and switches to the next task.
pub fn kill_current_user(exit_code: i64) -> ! {
    finish_current_user(exit_code, true)
}

fn finish_current_user(exit_code: i64, killed: bool) -> ! {
    let (old_rsp_ptr, new_rsp, old_cr3, new_cr3) = {
        let mut table = TASKS.lock();
        let current = table.current;
        table.tasks[current].state = TaskState::Finished;
        table.tasks[current].exit_code = exit_code;
        table.tasks[current].killed = killed;
        table.tasks[current].signal = 0;
        table.tasks[current].switches = table.tasks[current].switches.wrapping_add(1);

        let next = table.pick_next(current);
        if next == current {
            // No other runnable task: idle on the current stack until
            // something becomes runnable again.
            drop(table);
            loop {
                interrupts::wait_ticks(1);
            }
        }
        table.tasks[next].state = TaskState::Running;
        table.tasks[next].runs = table.tasks[next].runs.wrapping_add(1);
        table.context_switches = table.context_switches.wrapping_add(1);
        table.current = next;
        CURRENT_TASK.store(next as u64, Ordering::Relaxed);
        table.set_user_stack_for(next);

        let old_ptr = &mut table.tasks[current].saved_rsp as *mut u64;
        let new_rsp = table.tasks[next].saved_rsp;
        let old_cr3 = cr3_for(table.tasks[current].cr3);
        let new_cr3 = cr3_for(table.tasks[next].cr3);
        (old_ptr, new_rsp, old_cr3, new_cr3)
    };

    if old_cr3 != new_cr3 {
        vmm::switch_cr3(new_cr3);
    }
    unsafe {
        aegis_context_switch(old_rsp_ptr, new_rsp);
    }
    loop {
        interrupts::wait_ticks(1);
    }
}

/// Name of the current task, for user fault messages.
pub fn current_task_name() -> TaskName {
    let table = TASKS.lock();
    if table.current < MAX_TASKS {
        table.tasks[table.current].name
    } else {
        TaskName::empty()
    }
}

/// Process id of the current task, for the `getpid` syscall.
pub fn current_task_pid() -> u64 {
    let table = TASKS.lock();
    if table.current < MAX_TASKS {
        table.tasks[table.current].pid
    } else {
        0
    }
}

/// Id of the current scheduler task index.
#[allow(dead_code)]
pub fn current_task_id() -> usize {
    CURRENT_TASK.load(Ordering::Relaxed) as usize
}

/// True when the current task is a user program.
#[allow(dead_code)]
pub fn current_task_is_user() -> bool {
    let table = TASKS.lock();
    if table.current < MAX_TASKS {
        table.tasks[table.current].is_user
    } else {
        false
    }
}

/// Process-table slot (0..5) of the current user task, if it is a user task.
pub fn current_user_slot() -> Option<usize> {
    let table = TASKS.lock();
    if table.current >= FIRST_USER_TASK && table.current < MAX_TASKS {
        Some(table.current - FIRST_USER_TASK)
    } else {
        None
    }
}

/// Returns a copy of the scheduler state with occupied tasks compacted.
pub fn snapshot() -> SchedulerSnapshot {
    let table = TASKS.lock();
    let mut tasks = [TaskSnapshot::empty(); MAX_TASKS];
    let mut count = 0usize;
    for index in 0..MAX_TASKS {
        let task = table.tasks[index];
        if task.state == TaskState::Empty || count >= MAX_TASKS {
            continue;
        }
        tasks[count] = TaskSnapshot {
            id: task.id,
            name: task.name,
            state: task.state,
            runs: task.runs,
            switches: task.switches,
            ticks: task.ticks,
            stack_bottom: task.stack_bottom,
            stack_size: task.stack_size,
            uses_boot_stack: task.uses_boot_stack,
            pid: task.pid,
            is_user: task.is_user,
        };
        count += 1;
    }
    let context_switches = table.context_switches;
    drop(table);

    SchedulerSnapshot {
        tasks,
        count,
        context_switches,
        ticker_beats: TICKER_BEATS.load(Ordering::Relaxed),
        ticker_last_tick: TICKER_LAST_TICK.load(Ordering::Relaxed),
        counter_value: COUNTER_VALUE.load(Ordering::Relaxed),
    }
}

fn ticker_entry() {
    loop {
        TICKER_BEATS.fetch_add(1, Ordering::Relaxed);
        TICKER_LAST_TICK.store(interrupts::ticks(), Ordering::Relaxed);
        core::hint::spin_loop();
    }
}

fn counter_entry() {
    loop {
        COUNTER_VALUE.fetch_add(1, Ordering::Relaxed);
        core::hint::spin_loop();
    }
}

extern "C" fn task_entry() -> ! {
    let id = CURRENT_TASK.load(Ordering::Relaxed) as usize;
    let entry = {
        let table = TASKS.lock();
        if id < MAX_TASKS {
            table.tasks[id].entry
        } else {
            noop
        }
    };
    entry();

    {
        let mut table = TASKS.lock();
        if id < MAX_TASKS {
            table.tasks[id].state = TaskState::Finished;
        }
    }
    loop {
        interrupts::wait_ticks(1);
    }
}

/// Builds the initial kernel stack for a user task. It ends in an `iretq`
/// frame that enters ring 3 with the user code selector and user stack.
unsafe fn prepare_user_stack(
    bottom: *mut u8,
    size: usize,
    user_entry: u64,
    user_rsp: u64,
) -> u64 {
    let top = ((bottom as usize + size) & !0xf) as u64;
    let frame_addr = top - 5 * 8;
    let return_addr = frame_addr - 8;
    let rsp = return_addr - 6 * 8;

    unsafe {
        let frame = frame_addr as *mut u64;
        *frame.add(0) = user_entry; // RIP
        *frame.add(1) = (gdt::USER_CODE_SELECTOR | 3) as u64; // CS with RPL 3
        *frame.add(2) = 0x202; // RFLAGS: IF=1, reserved bit 1
        *frame.add(3) = user_rsp; // RSP
        *frame.add(4) = (gdt::USER_DATA_SELECTOR | 3) as u64; // SS with RPL 3

        *(return_addr as *mut u64) = aegis_task_trampoline as *const () as usize as u64;
        for slot in 0..6 {
            *((rsp as *mut u64).add(slot)) = 0;
        }
    }
    rsp as u64
}

/// Builds the kernel stack for a forked child. The scheduler restores the
/// callee-saved registers and returns into `aegis_user_return`, which pops the
/// copied user register frame and iretq returns to the parent's user RIP/RSP.
unsafe fn prepare_fork_stack(
    bottom: *mut u8,
    size: usize,
    frame: &UserReturnFrame,
) -> u64 {
    let top = ((bottom as usize + size) & !0xf) as u64;
    let frame_addr = top - 20 * 8;
    let return_addr = frame_addr - 8;
    let rsp = return_addr - 6 * 8;
    unsafe {
        let words = frame_addr as *mut u64;
        for index in 0..15 {
            *words.add(index) = frame.regs[index];
        }
        *words.add(15) = frame.rip;
        *words.add(16) = frame.cs;
        *words.add(17) = frame.rflags;
        *words.add(18) = frame.rsp;
        *words.add(19) = frame.ss;
        *(return_addr as *mut u64) = aegis_user_return as *const () as usize as u64;
        for slot in 0..6 {
            *((rsp as *mut u64).add(slot)) = 0;
        }
    }
    rsp as u64
}

/// Builds the initial stack for a new kernel task.
unsafe fn prepare_stack(bottom: *mut u8, size: usize, entry: extern "C" fn() -> !) -> u64 {
    let top = ((bottom as usize + size) & !0xf) as u64;
    let task_rsp = top - 8; // SysV entry alignment: RSP % 16 == 8.
    let frame_addr = top - 5 * 8;
    let return_addr = frame_addr - 8;
    let rsp = return_addr - 6 * 8;

    unsafe {
        let frame = frame_addr as *mut u64;
        *frame.add(0) = entry as *const () as usize as u64; // RIP
        *frame.add(1) = gdt::KERNEL_CODE_SELECTOR as u64; // CS
        *frame.add(2) = 0x202; // RFLAGS: IF=1, reserved bit 1
        *frame.add(3) = task_rsp; // RSP
        *frame.add(4) = gdt::KERNEL_DATA_SELECTOR as u64; // SS

        *(return_addr as *mut u64) = aegis_task_trampoline as *const () as usize as u64;
        for slot in 0..6 {
            *((rsp as *mut u64).add(slot)) = 0;
        }
    }
    rsp as u64
}
