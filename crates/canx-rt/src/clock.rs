use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[cfg(not(windows))]
use std::time::Instant;

#[cfg(not(windows))]
use std::sync::{Condvar, Mutex as StdMutex};

/// Final ~200us spin-wait threshold for sub-millisecond timing accuracy.
pub const SPIN_WINDOW_NS: u64 = 200_000;

static WIN_TIMER_REFCOUNT: AtomicUsize = AtomicUsize::new(0);
static WIN_TIMER_LOCK: Mutex<()> = Mutex::new(());

#[cfg(windows)]
mod win_ffi {
    use std::ffi::c_void;

    pub type Handle = *mut c_void;
    pub const INFINITE: u32 = 0xFFFF_FFFF;
    pub const WAIT_OBJECT_0: u32 = 0;
    pub const CREATE_WAITABLE_TIMER_MANUAL_RESET: u32 = 0x0000_0001;
    pub const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    pub const TIMER_ALL_ACCESS: u32 = 0x001F_0003;

    #[link(name = "winmm")]
    extern "system" {
        pub fn timeBeginPeriod(uPeriod: u32) -> u32;
        pub fn timeEndPeriod(uPeriod: u32) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn QueryPerformanceCounter(lpPerformanceCount: *mut i64) -> i32;
        pub fn QueryPerformanceFrequency(lpFrequency: *mut i64) -> i32;
        pub fn CreateEventW(
            lpEventAttributes: *const c_void,
            bManualReset: i32,
            bInitialState: i32,
            lpName: *const u16,
        ) -> Handle;
        pub fn SetEvent(hEvent: Handle) -> i32;
        pub fn ResetEvent(hEvent: Handle) -> i32;
        pub fn CreateWaitableTimerExW(
            lpTimerAttributes: *const c_void,
            lpTimerName: *const u16,
            dwFlags: u32,
            dwDesiredAccess: u32,
        ) -> Handle;
        pub fn SetWaitableTimerEx(
            hTimer: Handle,
            lpDueTime: *const i64,
            lPeriod: i32,
            pfnCompletionRoutine: *const c_void,
            lpArgToCompletionRoutine: *const c_void,
            WakeContext: *const c_void,
            TolerableDelay: u32,
        ) -> i32;
        pub fn WaitForSingleObject(hHandle: Handle, dwMilliseconds: u32) -> u32;
        pub fn WaitForMultipleObjects(
            nCount: u32,
            lpHandles: *const Handle,
            bWaitAll: i32,
            dwMilliseconds: u32,
        ) -> u32;
        pub fn CloseHandle(hObject: Handle) -> i32;
    }
}

/// Process-wide refcounted guard for `timeBeginPeriod(1)` / `timeEndPeriod(1)` on Windows.
///
/// Concurrent managers or parallel tests in the same process safely share the 1ms
/// system timer period without prematurely disabling it while sibling managers run.
pub struct WinTimerPeriodGuard {
    _private: (),
}

impl WinTimerPeriodGuard {
    pub fn acquire() -> Self {
        let _guard = WIN_TIMER_LOCK.lock();
        let prev = WIN_TIMER_REFCOUNT.fetch_add(1, Ordering::SeqCst);
        if prev == 0 {
            #[cfg(windows)]
            unsafe {
                win_ffi::timeBeginPeriod(1);
            }
        }
        Self { _private: () }
    }

    pub fn active_refcount() -> usize {
        WIN_TIMER_REFCOUNT.load(Ordering::SeqCst)
    }
}

impl Drop for WinTimerPeriodGuard {
    fn drop(&mut self) {
        let _guard = WIN_TIMER_LOCK.lock();
        let prev = WIN_TIMER_REFCOUNT.fetch_sub(1, Ordering::SeqCst);
        if prev == 1 {
            #[cfg(windows)]
            unsafe {
                win_ffi::timeEndPeriod(1);
            }
        }
    }
}

/// Monotonic high-resolution clock in nanoseconds.
///
/// On Windows uses `QueryPerformanceCounter` / `QueryPerformanceFrequency`
/// relative to process-first-call QPC baseline.
pub fn monotonic_ns() -> u64 {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        static QPC_BASE: OnceLock<(i64, i64)> = OnceLock::new();
        let &(base_qpc, freq) = QPC_BASE.get_or_init(|| unsafe {
            let mut f = 0i64;
            let mut q = 0i64;
            win_ffi::QueryPerformanceFrequency(&mut f);
            win_ffi::QueryPerformanceCounter(&mut q);
            (q, f.max(1))
        });
        let mut now_q = 0i64;
        unsafe {
            win_ffi::QueryPerformanceCounter(&mut now_q);
        }
        let delta = (now_q.saturating_sub(base_qpc)).max(0) as u128;
        ((delta * 1_000_000_000u128) / (freq as u128)) as u64
    }
    #[cfg(not(windows))]
    {
        use std::sync::OnceLock;
        static START: OnceLock<Instant> = OnceLock::new();
        let start = START.get_or_init(Instant::now);
        start.elapsed().as_nanos() as u64
    }
}

#[derive(Debug)]
struct WakeInner {
    wake_pending: AtomicBool,
    #[cfg(windows)]
    wake_event: usize,
    #[cfg(not(windows))]
    pair: (StdMutex<bool>, Condvar),
}

impl WakeInner {
    fn new() -> Self {
        #[cfg(windows)]
        let wake_event = unsafe {
            // Manual-reset event, initially non-signaled
            win_ffi::CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) as usize
        };
        Self {
            wake_pending: AtomicBool::new(false),
            #[cfg(windows)]
            wake_event,
            #[cfg(not(windows))]
            pair: (StdMutex::new(false), Condvar::new()),
        }
    }

    fn wake(&self) {
        self.wake_pending.store(true, Ordering::Release);
        #[cfg(windows)]
        if self.wake_event != 0 {
            unsafe {
                win_ffi::SetEvent(self.wake_event as win_ffi::Handle);
            }
        }
        #[cfg(not(windows))]
        {
            let (lock, cvar) = &self.pair;
            let mut flag = lock.lock().unwrap();
            *flag = true;
            cvar.notify_all();
        }
    }

    /// MUST be called BEFORE scanning deadlines/queues so wake signals arriving
    /// during scan or the 200us spin window are never lost.
    fn reset_before_scan(&self) {
        self.wake_pending.store(false, Ordering::SeqCst);
        #[cfg(windows)]
        if self.wake_event != 0 {
            unsafe {
                win_ffi::ResetEvent(self.wake_event as win_ffi::Handle);
            }
        }
        #[cfg(not(windows))]
        {
            let (lock, _) = &self.pair;
            let mut flag = lock.lock().unwrap();
            *flag = false;
        }
    }

    fn is_wake_pending(&self) -> bool {
        self.wake_pending.load(Ordering::Acquire)
    }
}

impl Drop for WakeInner {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.wake_event != 0 {
            unsafe {
                win_ffi::CloseHandle(self.wake_event as win_ffi::Handle);
            }
            self.wake_event = 0;
        }
    }
}

/// Thread-safe handle to wake the OS RT timer thread immediately.
#[derive(Clone, Debug)]
pub struct RtWakeHandle {
    inner: Arc<WakeInner>,
}

impl RtWakeHandle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(WakeInner::new()),
        }
    }

    pub fn wake(&self) {
        self.inner.wake();
    }

    pub fn waiter(&self) -> HighResWaiter {
        HighResWaiter::new(Arc::clone(&self.inner))
    }
}

impl Default for RtWakeHandle {
    fn default() -> Self {
        Self::new()
    }
}

/// High-resolution wait primitive owned by the dedicated OS RT timer thread.
pub struct HighResWaiter {
    inner: Arc<WakeInner>,
    #[cfg(windows)]
    timer_handle: usize,
}

impl HighResWaiter {
    fn new(inner: Arc<WakeInner>) -> Self {
        #[cfg(windows)]
        let timer_handle = unsafe {
            let mut h = win_ffi::CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                win_ffi::CREATE_WAITABLE_TIMER_MANUAL_RESET
                    | win_ffi::CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                win_ffi::TIMER_ALL_ACCESS,
            );
            if h.is_null() {
                h = win_ffi::CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    win_ffi::CREATE_WAITABLE_TIMER_MANUAL_RESET,
                    win_ffi::TIMER_ALL_ACCESS,
                );
            }
            h as usize
        };
        Self {
            inner,
            #[cfg(windows)]
            timer_handle,
        }
    }

    /// MUST be called before scanning task/trigger/timer deadlines.
    pub fn reset_before_scan(&self) {
        self.inner.reset_before_scan();
    }

    /// Block indefinitely with 0 CPU wakeups until `RtWakeHandle::wake()` is called.
    pub fn wait_idle(&self, stop: &AtomicBool) {
        if stop.load(Ordering::Acquire) || self.inner.is_wake_pending() {
            return;
        }
        #[cfg(windows)]
        if self.inner.wake_event != 0 {
            unsafe {
                win_ffi::WaitForSingleObject(
                    self.inner.wake_event as win_ffi::Handle,
                    win_ffi::INFINITE,
                );
            }
            return;
        }
        #[cfg(not(windows))]
        {
            let (lock, cvar) = &self.inner.pair;
            let mut flag = lock.lock().unwrap();
            while !*flag && !stop.load(Ordering::Acquire) {
                flag = cvar.wait(flag).unwrap();
            }
        }
    }

    /// Wait until `deadline_ns` (or return early if woken/stopped).
    ///
    /// Uses `CreateWaitableTimerExW(HIGH_RESOLUTION)` for `remaining > 200us`
    /// and `spin_loop()` for the final `<= 200us`.
    pub fn wait_until_ns(&self, deadline_ns: u64, stop: &AtomicBool) {
        loop {
            if stop.load(Ordering::Acquire) || self.inner.is_wake_pending() {
                return;
            }
            let now = monotonic_ns();
            if now >= deadline_ns {
                return;
            }
            let remaining = deadline_ns - now;
            if remaining <= SPIN_WINDOW_NS {
                // Final <=200us precision spin-wait
                while monotonic_ns() < deadline_ns {
                    if stop.load(Ordering::Acquire) || self.inner.is_wake_pending() {
                        return;
                    }
                    std::hint::spin_loop();
                }
                return;
            }

            let wait_ns = remaining - SPIN_WINDOW_NS;
            #[cfg(windows)]
            {
                if self.timer_handle != 0 && self.inner.wake_event != 0 {
                    // Relative negative time in 100ns intervals (at least -1)
                    let ticks_100ns = -((wait_ns / 100).max(1) as i64);
                    let ok = unsafe {
                        win_ffi::SetWaitableTimerEx(
                            self.timer_handle as win_ffi::Handle,
                            &ticks_100ns,
                            0,
                            std::ptr::null(),
                            std::ptr::null(),
                            std::ptr::null(),
                            0,
                        )
                    };
                    if ok != 0 {
                        let handles = [
                            self.timer_handle as win_ffi::Handle,
                            self.inner.wake_event as win_ffi::Handle,
                        ];
                        let timeout_ms = ((wait_ns / 1_000_000) + 50).min(u32::MAX as u64) as u32;
                        let res = unsafe {
                            win_ffi::WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms)
                        };
                        // Index 1 is wake_event -> return immediately so caller re-scans deadlines
                        if res == win_ffi::WAIT_OBJECT_0 + 1 {
                            return;
                        }
                        continue;
                    }
                }
                std::thread::sleep(Duration::from_nanos(wait_ns.min(1_000_000)));
            }
            #[cfg(not(windows))]
            {
                let (lock, cvar) = &self.inner.pair;
                let flag = lock.lock().unwrap();
                if *flag || stop.load(Ordering::Acquire) {
                    return;
                }
                let (_guard, _) = cvar
                    .wait_timeout(flag, Duration::from_nanos(wait_ns))
                    .unwrap();
            }
        }
    }
}

#[cfg(windows)]
impl Drop for HighResWaiter {
    fn drop(&mut self) {
        if self.timer_handle != 0 {
            unsafe {
                win_ffi::CloseHandle(self.timer_handle as win_ffi::Handle);
            }
            self.timer_handle = 0;
        }
    }
}

/// Interruptible high-resolution sleep helper (used by ISO-TP STmin pacing).
/// Returns `true` if completed normally, `false` if interrupted by `cancel`.
pub fn precise_sleep_ns(duration_ns: u64, cancel: Option<&AtomicBool>) -> bool {
    if duration_ns == 0 {
        return !cancel.is_some_and(|c| c.load(Ordering::Acquire));
    }
    let deadline = monotonic_ns().saturating_add(duration_ns);
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return false;
        }
        let now = monotonic_ns();
        if now >= deadline {
            return true;
        }
        let rem = deadline - now;
        if rem <= SPIN_WINDOW_NS {
            while monotonic_ns() < deadline {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return false;
                }
                std::hint::spin_loop();
            }
            return true;
        }
        // Sleep in bounded slices so cancellation is responsive
        let sleep_ns = (rem - SPIN_WINDOW_NS).min(5_000_000);
        if sleep_ns >= 1_000_000 {
            std::thread::sleep(Duration::from_nanos(sleep_ns));
        } else {
            // For sub-ms intervals (e.g. STmin = 100us..900us), spin cleanly
            std::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_win_timer_period_refcount() {
        let base = WinTimerPeriodGuard::active_refcount();
        {
            let _g1 = WinTimerPeriodGuard::acquire();
            assert_eq!(WinTimerPeriodGuard::active_refcount(), base + 1);
            {
                let _g2 = WinTimerPeriodGuard::acquire();
                assert_eq!(WinTimerPeriodGuard::active_refcount(), base + 2);
            }
            assert_eq!(WinTimerPeriodGuard::active_refcount(), base + 1);
        }
        assert_eq!(WinTimerPeriodGuard::active_refcount(), base);
    }

    #[test]
    fn test_monotonic_ns_advances_and_wait_wakes_immediately() {
        let t0 = monotonic_ns();
        let wake = RtWakeHandle::new();
        let waiter = wake.waiter();
        let stop = AtomicBool::new(false);

        let wake_clone = wake.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            wake_clone.wake();
        });

        waiter.reset_before_scan();
        waiter.wait_until_ns(t0 + 2_000_000_000, &stop);
        let elapsed_ms = (monotonic_ns() - t0) / 1_000_000;
        handle.join().unwrap();
        assert!(elapsed_ms < 500, "wait_until_ns should wake early, took {}ms", elapsed_ms);
    }

    #[test]
    fn test_precise_sleep_ns_cancel() {
        let cancel = AtomicBool::new(false);
        cancel.store(true, Ordering::Release);
        assert!(!precise_sleep_ns(10_000_000, Some(&cancel)));
        assert!(precise_sleep_ns(100_000, None));
    }
}
