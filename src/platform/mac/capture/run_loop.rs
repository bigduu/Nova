use std::ffi::c_void;
use std::time::Duration;

use core_foundation::base::{kCFAllocatorDefault, TCFType};
use core_foundation::runloop::{
    kCFRunLoopDefaultMode, CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext,
    CFRunLoopSourceCreate, CFRunLoopSourceInvalidate, CFRunLoopSourceSignal, CFRunLoopWakeUp,
};

/// A signaled source stays pending across the check-then-wait boundary. Waking
/// the run loop on its own could lose a notification before it starts waiting.
pub(super) struct RunLoopWake {
    run_loop: CFRunLoop,
    source: CFRunLoopSource,
}

// SAFETY: CoreFoundation permits signaling and invalidating the source and
// waking its run loop from any thread. The source has no callback state.
unsafe impl Send for RunLoopWake {}
unsafe impl Sync for RunLoopWake {}

impl RunLoopWake {
    /// Install on the thread that will service the source.
    pub(super) fn new() -> Self {
        extern "C" fn perform(_: *const c_void) {}
        let mut context = CFRunLoopSourceContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: None,
            release: None,
            copyDescription: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform,
        };
        let run_loop = CFRunLoop::get_current();
        // SAFETY: version 0 copies the context. Its no-op callback has static
        // lifetime. The Create result is retained for this wrapper.
        let source = unsafe {
            let source = CFRunLoopSourceCreate(kCFAllocatorDefault, 0, &mut context);
            assert!(
                !source.is_null(),
                "failed to allocate capture run-loop source"
            );
            let source = CFRunLoopSource::wrap_under_create_rule(source);
            run_loop.add_source(&source, kCFRunLoopDefaultMode);
            source
        };
        Self { run_loop, source }
    }

    pub(super) fn signal(&self) {
        // SAFETY: both references are owned by this wrapper.
        unsafe {
            CFRunLoopSourceSignal(self.source.as_concrete_TypeRef());
            CFRunLoopWakeUp(self.run_loop.as_concrete_TypeRef());
        }
    }

    /// Service ScreenCaptureKit and distributed notifications while waiting for
    /// a state change. Call on the thread owning this run loop.
    pub(super) fn wait(&self, timeout: Duration) {
        debug_assert_eq!(self.run_loop, CFRunLoop::get_current());
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, timeout, true);
    }
}

impl Drop for RunLoopWake {
    fn drop(&mut self) {
        // SAFETY: the source is still retained and has no callback state.
        unsafe { CFRunLoopSourceInvalidate(self.source.as_concrete_TypeRef()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_foundation::runloop::CFRunLoopRunResult;

    #[test]
    fn a_cross_thread_signal_before_wait_is_handled() {
        std::thread::spawn(|| {
            let wake = RunLoopWake::new();
            std::thread::scope(|scope| scope.spawn(|| wake.signal()).join().unwrap());
            let result = CFRunLoop::run_in_mode(
                unsafe { kCFRunLoopDefaultMode },
                Duration::from_secs(1),
                true,
            );
            assert_eq!(result, CFRunLoopRunResult::HandledSource);
        })
        .join()
        .unwrap();
    }
}
