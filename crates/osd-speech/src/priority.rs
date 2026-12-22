//! How soon the system runs a thread that has work.

/// Puts the calling thread among those a person is waiting on, ahead of the other apps'
/// background work. On a busy Mac this makes recognition several times quicker.
pub fn raise_thread_priority() {
    // SAFETY: sets the calling thread's own class; both arguments are values the system defines.
    let result =
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
    if result != 0 {
        tracing::debug!(result, "the thread keeps its ordinary priority");
    }
}
