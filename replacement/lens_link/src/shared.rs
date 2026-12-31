use core::cell::UnsafeCell;

/// A value the link's task, its interrupts and stock's readers share.
#[repr(transparent)]
pub(crate) struct Shared<T>(UnsafeCell<T>);
// SAFETY: every access is one aligned volatile load or store.
unsafe impl<T: Copy> Sync for Shared<T> {}
impl<T: Copy> Shared<T> {
    pub(crate) fn get(&self) -> T { unsafe { self.0.get().read_volatile() } }
    pub(crate) fn set(&self, value: T) { unsafe { self.0.get().write_volatile(value) } }
    pub(crate) fn address(&self) -> *const u8 { self.0.get().cast() }
}

/// Memory as the camera's start leaves it.
#[cfg(test)]
pub(crate) fn zeroed<T>() -> &'static T {
    // SAFETY: every state of the link's memory has a value 0.
    std::boxed::Box::leak(unsafe { std::boxed::Box::<T>::new_zeroed().assume_init() })
}

/// The address of a function of stock's or ours, 0 for none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Callback(pub(crate) u32);
impl Callback {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) fn given(self) -> Option<Self> { (self != Self::NONE).then_some(self) }
}
