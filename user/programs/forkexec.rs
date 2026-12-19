#![no_std]
#![no_main]

use aegis_user::{print, print_usize, sys_exec, sys_exit, sys_fork, sys_waitpid, wexitstatus, wifexited};

#[unsafe(no_mangle)]
pub extern "C" fn user_main(_argc: usize, _argv: *const *const u8) -> i32 {
    let child = sys_fork();
    if child < 0 {
        print("forkexec: fork failed\n");
        return 1;
    }
    if child == 0 {
        print("forkexec: child exec /bin/echo\n");
        let result = sys_exec("/bin/echo", &["exec-ok"]);
        print("forkexec: child exec failed ");
        print_usize((-result) as usize);
        print("\n");
        sys_exit(1);
    }
    print("forkexec: parent waiting for child\n");
    let status = sys_waitpid(child as u64);
    if wifexited(status) {
        print("forkexec: child exit ");
        print_usize(wexitstatus(status) as usize);
        print("\n");
        0
    } else {
        print("forkexec: child killed by signal\n");
        1
    }
}
