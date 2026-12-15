// A single long-lived PDH query for all three counters, collected once a second.
#[derive(Default, Clone, Copy, Debug)]
pub struct Reading {
    pub busy: Option<u64>,
    pub read: Option<f64>,
    pub write: Option<f64>,
}

#[cfg(windows)]
mod counters {
    use super::Reading;
    use std::{ffi::c_void, ptr::null_mut};
    type Handle = *mut c_void;
    #[repr(C)]
    #[derive(Default)]
    struct Number {
        status: u32,
        value: f64,
    }
    #[link(name = "pdh")]
    extern "system" {
        fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut Handle) -> u32;
        fn PdhAddEnglishCounterW(
            query: Handle,
            name: *const u16,
            user: usize,
            counter: *mut Handle,
        ) -> u32;
        fn PdhCollectQueryData(query: Handle) -> u32;
        fn PdhGetFormattedCounterValue(
            counter: Handle,
            format: u32,
            ty: *mut u32,
            value: *mut Number,
        ) -> u32;
        fn PdhCloseQuery(query: Handle) -> u32;
    }
    pub struct Disk {
        query: Handle,
        counters: [Handle; 3],
    }
    impl Default for Disk {
        fn default() -> Self {
            let mut d = Self {
                query: null_mut(),
                counters: [null_mut(); 3],
            };
            // The query owns the counters. The UTF-16 counter paths live for the duration
            // of each call. No pointers escape the owning sampling thread.
            unsafe {
                if PdhOpenQueryW(std::ptr::null(), 0, &mut d.query) != 0 {
                    d.query = null_mut();
                    return d;
                }
                for (i, field) in ["% Idle Time", "Disk Read Bytes/sec", "Disk Write Bytes/sec"]
                    .iter()
                    .enumerate()
                {
                    let path: Vec<_> = format!(r"\PhysicalDisk(_Total)\{field}")
                        .encode_utf16()
                        .chain([0])
                        .collect();
                    if PdhAddEnglishCounterW(d.query, path.as_ptr(), 0, &mut d.counters[i]) != 0 {
                        d.counters[i] = null_mut()
                    }
                }
                PdhCollectQueryData(d.query);
            }
            d
        }
    }
    impl Drop for Disk {
        fn drop(&mut self) {
            if !self.query.is_null() {
                unsafe {
                    PdhCloseQuery(self.query);
                }
            }
        }
    }
    impl Disk {
        pub fn read(&self) -> Reading {
            if self.query.is_null() || unsafe { PdhCollectQueryData(self.query) } != 0 {
                return Reading::default();
            }
            let value = |index: usize| {
                let mut n = Number::default();
                let counter = self.counters[index];
                // PDH_FMT_DOUBLE. Both VALID_DATA and NEW_DATA carry a usable sample.
                if !counter.is_null()
                    && unsafe { PdhGetFormattedCounterValue(counter, 0x200, null_mut(), &mut n) }
                        == 0
                    && n.status <= 1
                    && n.value.is_finite()
                    && n.value >= 0.0
                {
                    Some(n.value)
                } else {
                    None
                }
            };
            let rate = |i| value(i).map(|x| (x / 1048576.0 * 10.).round() / 10.);
            Reading {
                busy: value(0).map(|x| (100.0 - x).clamp(0., 100.).round() as u64),
                read: rate(1),
                write: rate(2),
            }
        }
    }
}
#[cfg(windows)]
pub use counters::Disk;

#[cfg(not(windows))]
#[derive(Default)]
pub struct Disk {}
#[cfg(not(windows))]
impl Disk {
    pub fn read(&self) -> Reading {
        Reading::default()
    }
}
