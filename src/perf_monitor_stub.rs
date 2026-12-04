/// Whether the monitor is active. Always false in this build.
#[inline(always)]
#[allow(dead_code)]
pub fn enabled() -> bool {
    false
}

/// Marks the start of a UI frame. Does nothing in this build.
#[inline(always)]
pub fn frame_begin() {}

/// Notes the end of the current egui pass. Does nothing in this build.
#[inline(always)]
pub fn frame_end(_may_flush: bool) {}

/// Writes any buffered samples. Does nothing in this build.
#[inline(always)]
pub fn flush_on_exit() {}

/// Times a named section. Does nothing in this build.
#[inline(always)]
#[allow(dead_code)]
pub fn scope(_name: &'static str) -> Scope {
    Scope { inner: Op }
}

/// RAII timer for a named section. Does nothing in this build.
#[allow(dead_code)]
pub struct Scope {
    inner: Op,
}

/// Times one operation. Does nothing in this build.
#[inline(always)]
pub fn op(_name: &'static str) -> Op {
    Op
}

/// RAII timer for one operation. Does nothing in this build.
pub struct Op;

impl Op {
    /// Whether this timer is recording. Always false in this build.
    #[inline(always)]
    pub fn active(&self) -> bool {
        false
    }

    /// Kept so call sites compile. Does nothing in this build.
    #[inline(always)]
    pub fn always(self) -> Self {
        self
    }

    /// Kept so call sites compile. Does nothing in this build.
    #[inline(always)]
    pub fn total(self) -> Self {
        self
    }

    /// Kept so call sites compile. Does nothing in this build.
    #[inline(always)]
    pub fn set_bytes(&mut self, _n: u64) {}

    /// Kept so call sites compile. Does nothing in this build.
    #[inline(always)]
    pub fn set(&mut self, _key: &'static str, _value: impl std::fmt::Display) {}

    /// Kept so call sites compile. Does nothing in this build.
    #[inline(always)]
    pub fn field(self, _key: &'static str, _value: impl std::fmt::Display) -> Self {
        self
    }
}

impl Drop for Op {
    fn drop(&mut self) {}
}
