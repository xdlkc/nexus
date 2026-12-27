use tokio::process::Child;

/// Commands can spawn helpers which would otherwise survive a
/// timeout or cancellation. Tokio kills and reaps the direct child on drop.
pub(crate) struct ProcessGroup(pub Child);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.id() {
            // SAFETY: process_group(0) creates a private group led by this child.
            // Its positive PID cannot be reused while the child is unreaped.
            unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
        }
    }
}
