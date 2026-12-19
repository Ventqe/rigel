#![no_std]
#![no_main]

use aegis_user::{
    print, print_usize, sys_exit, sys_fork, sys_getpid, sys_waitpid, wexitstatus, wifexited,
};

#[unsafe(no_mangle)]
pub extern "C" fn user_main(_argc: usize, _argv: *const *const u8) -> i32 {
    let pid = sys_getpid();
    print("forktest: parent pid ");
    print_usize(pid.max(0) as usize);
    print("\n");
    let child = sys_fork();
    if child < 0 {
        print("forktest: fork failed ");
        print_usize((-child) as usize);
        print("\n");
        return 1;
    }
    if child == 0 {
        print("forktest: child pid ");
        print_usize(sys_getpid().max(0) as usize);
        print("\n");
        sys_exit(7);
    }
    print("forktest: parent child pid ");
    print_usize(child as usize);
    print("\n");
    let status = sys_waitpid(child as u64);
    if wifexited(status) {
        print("forktest: parent wait status exit ");
        print_usize(wexitstatus(status) as usize);
        print("\n");
        0
    } else {
        print("forktest: parent wait status unknown\n");
        1
    }
}
