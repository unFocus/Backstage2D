//! A stack overflow ends the process before libFuzzer can save the input, since
//! its handler has no stack left to run on. This gives the handler its own.

/// Call from a target's `init`: libFuzzer keeps `SA_ONSTACK` if it's already set.
pub fn save_overflows() {
    const SIZE: usize = 1 << 20;
    let stack = libc::stack_t {
        ss_sp: Box::leak(vec![0u8; SIZE].into_boxed_slice()).as_mut_ptr().cast(),
        ss_flags: 0,
        ss_size: SIZE,
    };
    // SAFETY: the stack is leaked, so it lives as long as the process, and the
    // action is the default one.
    unsafe {
        assert_eq!(libc::sigaltstack(&stack, std::ptr::null_mut()), 0);
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        action.sa_flags = libc::SA_ONSTACK;
        assert_eq!(libc::sigaction(libc::SIGSEGV, &action, std::ptr::null_mut()), 0);
    }
}
