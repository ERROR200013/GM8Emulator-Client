use crate::{gml::Value, math::Real};
use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};

#[cfg(windows)]
mod win_timer {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr;
    use std::time::Duration;

    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    const TIMER_ACCESS: u32 = 0x0010_0002; // SYNCHRONIZE | TIMER_MODIFY_STATE
    const INFINITE_HALF: u32 = 0x7FFF_FFFF;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateWaitableTimerExW(
            lp_timer_attributes: *mut c_void,
            lp_timer_name: *const u16,
            dw_flags: u32,
            dw_desired_access: u32,
        ) -> *mut c_void;
        fn SetWaitableTimer(
            h_timer: *mut c_void,
            lp_due_time: *const i64,
            l_period: i32,
            pfn_completion_routine: *const c_void,
            lp_arg_to_completion_routine: *mut c_void,
            f_resume: i32,
        ) -> i32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    struct WaitTimer(*mut c_void);

    impl WaitTimer {
        fn new() -> Self {
            unsafe {
                let mut h = CreateWaitableTimerExW(
                    ptr::null_mut(),
                    ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ACCESS,
                );
                if h.is_null() {
                    h = CreateWaitableTimerExW(ptr::null_mut(), ptr::null(), 0, TIMER_ACCESS);
                }
                Self(h)
            }
        }
    }

    impl Drop for WaitTimer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    thread_local! {
        static HIGH_RES_TIMER: RefCell<WaitTimer> = RefCell::new(WaitTimer::new());
    }

    pub fn os_sleep_high_res(dur: Duration) {
        if dur.is_zero() {
            return;
        }
        let waited = HIGH_RES_TIMER.with(|cell| {
            let timer = cell.borrow();
            if timer.0.is_null() {
                return false;
            }
            let ticks_100ns = (dur.as_nanos() / 100).max(1).min(i64::MAX as u128) as i64;
            let due_time: i64 = -ticks_100ns;
            let timeout_ms = u32::try_from(dur.as_millis()).unwrap_or(INFINITE_HALF).saturating_add(15);
            unsafe {
                if SetWaitableTimer(timer.0, &due_time, 0, ptr::null(), ptr::null_mut(), 0) != 0 {
                    WaitForSingleObject(timer.0, timeout_ms);
                    true
                } else {
                    false
                }
            }
        });
        if !waited {
            std::thread::sleep(dur);
        }
    }
}

/// Sleep until `now + dur` using a high-resolution OS timer plus a tiny sub-250us spin tail.
pub fn sleep(dur: std::time::Duration) {
    if dur.is_zero() {
        return;
    }
    let target = std::time::Instant::now() + dur;
    #[cfg(windows)]
    {
        if let Some(sleep_time) = dur.checked_sub(std::time::Duration::from_micros(250)) {
            if !sleep_time.is_zero() {
                win_timer::os_sleep_high_res(sleep_time);
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(sleep_time) = dur.checked_sub(std::time::Duration::from_micros(800)) {
            if !sleep_time.is_zero() {
                std::thread::sleep(sleep_time);
            }
        }
    }
    while std::time::Instant::now() < target {
        std::hint::spin_loop();
    }
}

/// Pure OS sleep with zero CPU spin-wait, suited for UI frame pacing and idle throttling.
pub fn sleep_relaxed(dur: std::time::Duration) {
    if dur.is_zero() {
        return;
    }
    #[cfg(windows)]
    win_timer::os_sleep_high_res(dur);
    #[cfg(not(windows))]
    std::thread::sleep(dur);
}

fn epoch() -> PrimitiveDateTime {
    time::macros::date!(1899 - 12 - 30).midnight()
}

fn now() -> time::OffsetDateTime {
    OffsetDateTime::now_utc()
        + time::Duration::seconds(UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC).whole_seconds().into())
}

pub fn now_as_nanos() -> u128 {
    let datetime = now();
    datetime.unix_timestamp_nanos().try_into().unwrap_or(0)
}

fn i32_to_month(m: i32) -> Option<time::Month> {
    use time::Month::*;
    Some(match m {
        1 => January,
        2 => February,
        3 => March,
        4 => April,
        5 => May,
        6 => June,
        7 => July,
        8 => August,
        9 => September,
        10 => October,
        11 => November,
        12 => December,
        _ => return None,
    })
}

pub struct DateTime(PrimitiveDateTime);

impl DateTime {
    pub fn now() -> Self {
        let dt = now();
        Self(dt.date().with_time(dt.time()))
    }

    pub fn from_nanos(nanos: u128) -> Self {
        // manual unix timestamp because we need a PrimitiveDateTime
        // also split into seconds and nanos because time::Duration::nanoseconds takes an i64
        Self(time::macros::date!(1970 - 1 - 1).midnight()
            + time::Duration::new((nanos / 1_000_000_000) as _, (nanos % 1_000_000_000) as _))
    }

    pub fn date(&self) -> Self {
        Self(self.0.date().midnight())
    }

    pub fn time(&self) -> Self {
        Self(epoch().date().with_time(self.0.time()))
    }

    pub fn from_ymd(y: i32, m: i32, d: i32) -> Option<Self> {
        // GM doesn't support BCE so we won't either
        time::Date::from_calendar_date(y, i32_to_month(m)?, d as _).ok().map(|d| Self(d.midnight()))
    }

    pub fn from_hms(h: i32, m: i32, s: i32) -> Option<Self> {
        epoch().date().with_hms(h as _, m as _, s as _).ok().map(|dt| Self(dt))
    }

    pub fn from_ymdhms(y: i32, mo: i32, d: i32, h: i32, mi: i32, s: i32) -> Option<Self> {
        time::Date::from_calendar_date(y, i32_to_month(mo)?, d as _)
                .and_then(|d| d.with_hms(h as _, mi as _, s as _))
                .ok()
                .map(Self)
    }

    pub fn year(&self) -> i32 {
        self.0.date().year()
    }

    pub fn month(&self) -> u32 {
        (self.0.date().month() as u8).into()
    }

    pub fn day(&self) -> u32 {
        self.0.date().day().into()
    }

    pub fn day_of_year(&self) -> u32 {
        self.0.date().ordinal().into()
    }

    pub fn hour_of_year(&self) -> u32 {
        (self.day_of_year() - 1) * 24 + u32::from(self.0.time().hour())
    }

    pub fn minute_of_year(&self) -> u32 {
        self.hour_of_year() * 60 + u32::from(self.0.time().minute())
    }

    pub fn second_of_year(&self) -> u32 {
        self.minute_of_year() * 60 + u32::from(self.0.time().second())
    }

    pub fn hour(&self) -> u32 {
        self.0.time().hour().into()
    }

    pub fn minute(&self) -> u32 {
        self.0.time().minute().into()
    }

    pub fn second(&self) -> u32 {
        self.0.time().second().into()
    }

    pub fn week(&self) -> u32 {
        self.0.iso_week().into()
    }

    pub fn weekday(&self) -> u32 {
        self.0.weekday().number_from_sunday().into()
    }
}

impl From<DateTime> for Real {
    fn from(dt: DateTime) -> Self {
        // calculate the ipart and fpart separately for maybe better precision?
        let ipart = Real::from((dt.0 - epoch()).whole_days() as f64);
        let fpart = Real::from((dt.time().0 - epoch()).whole_milliseconds() as f64) / Real::from(86400000);
        // the time part is the abs(fract()) of the datetime so that part increases backwards before the epoch
        if dt.0 >= epoch() { ipart + fpart } else { ipart - 1.into() - fpart }
    }
}

impl From<DateTime> for Value {
    fn from(dt: DateTime) -> Self {
        Real::from(dt).into()
    }
}

impl From<Real> for DateTime {
    fn from(dt: Real) -> Self {
        let days = time::Duration::days(dt.trunc().to_i32().into());
        let ms = time::Duration::milliseconds((dt.fract() * Real::from(86400000)).floor().to_i32().into());
        // negate the time (see the inverse function for explanation)
        Self(epoch() + days + if dt > 0.into() { ms } else { -ms })
    }
}

#[cfg(test)]
mod tests {
    use super::{sleep, sleep_relaxed};
    use std::time::{Duration, Instant};

    #[test]
    fn sleep_and_sleep_relaxed_complete_accurately() {
        let t0 = Instant::now();
        sleep(Duration::from_millis(3));
        let e0 = t0.elapsed();
        assert!(e0 >= Duration::from_millis(2) && e0 < Duration::from_millis(100), "sleep took {:?}", e0);

        let t1 = Instant::now();
        sleep_relaxed(Duration::from_millis(3));
        let e1 = t1.elapsed();
        assert!(e1 >= Duration::from_millis(2) && e1 < Duration::from_millis(100), "sleep_relaxed took {:?}", e1);
    }
}
