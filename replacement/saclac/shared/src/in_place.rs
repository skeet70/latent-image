use core::{cell::{BorrowError, Ref, RefCell, RefMut, UnsafeCell}, mem::MaybeUninit, ptr::addr_of_mut, sync::atomic::{AtomicU8, Ordering}};

#[macro_export]
macro_rules! place_field {
    ($slot:expr, $field:tt) => {
        $crate::in_place::project(core::ptr::addr_of_mut!((*($slot).as_mut_ptr()).$field))
    };
}

#[macro_export]
macro_rules! place_fields {
    ($slot:expr; $($field:tt = $value:expr),+ $(,)?) => {{
        $($crate::place_field!($slot, $field).write($value);)+
    }};
}

/// `field` must be aligned, writable and exclusive for `'a`.
#[doc(hidden)]
pub unsafe fn project<'a, T>(field: *mut T) -> &'a mut MaybeUninit<T> {
    unsafe { &mut *field.cast() }
}

pub fn elements<T, const N: usize>(slot: &mut MaybeUninit<[T; N]>) -> &mut [MaybeUninit<T>; N] {
    unsafe { &mut *slot.as_mut_ptr().cast() }
}

pub fn fill<T: Copy, const N: usize>(slot: &mut MaybeUninit<[T; N]>, value: T) {
    for item in elements(slot) { item.write(value); }
}

#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
enum State {
    Empty,
    Initializing,
    Ready,
}

/// Construction may leave a partial payload; references cannot escape until the ready transition.
#[repr(transparent)]
pub struct Readiness(AtomicU8);

impl Readiness {
    pub const fn empty() -> Self { Self(AtomicU8::new(State::Empty as u8)) }

    /// `payload` must be the storage exclusively associated with this state, valid for `'a`.
    pub unsafe fn get<'a, T>(&self, payload: *const MaybeUninit<T>) -> Option<&'a T> {
        (self.0.load(Ordering::Acquire) == State::Ready as u8).then(|| unsafe { (&*payload).assume_init_ref() })
    }

    /// `payload` must be writable and associated only with this state. On `Ok`, the initializer
    /// must leave a valid `T` there. On failure it must leave no resources requiring drop.
    pub unsafe fn initialize<'a, T, E>(&self, payload: *mut MaybeUninit<T>, initialize: impl FnOnce(*mut T) -> Result<(), E>) -> Result<&'a T, E> {
        assert!(self.0.compare_exchange(State::Empty as u8, State::Initializing as u8, Ordering::Acquire, Ordering::Relaxed).is_ok(),
            "storage has an initializer");
        let reset = ResetOnFailure(&self.0);
        initialize(payload.cast())?;
        self.0.store(State::Ready as u8, Ordering::Release);
        core::mem::forget(reset);
        Ok(unsafe { (&*payload).assume_init_ref() })
    }
}

struct ResetOnFailure<'a>(&'a AtomicU8);

impl Drop for ResetOnFailure<'_> {
    fn drop(&mut self) { self.0.store(State::Empty as u8, Ordering::Release); }
}

/// The value is valid whenever the cell is valid. The borrow gate covers all access to it.
/// `repr(C)` puts the borrow flag first; the composition asserts the linked cell sizes.
#[repr(C)]
pub struct InPlaceCell<T> {
    borrow: RefCell<()>,
    value: UnsafeCell<T>,
}

impl<T> InPlaceCell<T> {
    pub const VALUE_OFFSET: usize = core::mem::offset_of!(Self, value);

    #[cfg(not(target_arch = "arm"))]
    pub const fn new(value: T) -> Self {
        Self { borrow: RefCell::new(()), value: UnsafeCell::new(value) }
    }

    /// The initializer must leave a valid `T` in the slot on return.
    pub unsafe fn initialize(slot: &mut MaybeUninit<Self>, initialize: impl FnOnce(&mut MaybeUninit<T>)) {
        let _ = |value: &Self| { let Self { borrow: _, value: _ } = value; };
        let slot = slot.as_mut_ptr();
        unsafe {
            addr_of_mut!((*slot).borrow).write(RefCell::new(()));
            initialize(&mut *UnsafeCell::raw_get(addr_of_mut!((*slot).value)).cast());
        }
    }

    pub fn borrow(&self) -> Ref<'_, T> {
        Ref::map(self.borrow.borrow(), |_| unsafe { &*self.value.get() })
    }

    pub fn try_borrow(&self) -> Result<Ref<'_, T>, BorrowError> {
        self.borrow.try_borrow().map(|borrow| Ref::map(borrow, |_| unsafe { &*self.value.get() }))
    }

    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        RefMut::map(self.borrow.borrow_mut(), |_| unsafe { &mut *self.value.get() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    struct Storage<T> {
        payload: UnsafeCell<MaybeUninit<T>>,
        state: Readiness,
    }

    impl<T> Storage<T> {
        fn empty() -> Self {
            Self { payload: UnsafeCell::new(MaybeUninit::zeroed()), state: Readiness::empty() }
        }

        fn get(&self) -> Option<&T> {
            unsafe { self.state.get(self.payload.get()) }
        }

        unsafe fn initialize<E>(&self, initialize: impl FnOnce(*mut T) -> Result<(), E>) -> Result<&T, E> {
            unsafe { self.state.initialize(self.payload.get(), initialize) }
        }
    }

    #[test]
    fn publication_is_once_and_after_construction() {
        let storage = Storage::<u16>::empty();
        assert_eq!(storage.get(), None);
        unsafe {
            storage.initialize::<()>(|slot| {
                assert_eq!(storage.get(), None);
                project(slot).write(19);
                Ok(())
            })
        }.unwrap();
        assert_eq!(storage.get(), Some(&19));
        let second = catch_unwind(AssertUnwindSafe(|| unsafe {
            storage.initialize::<()>(|slot| { project(slot).write(41); Ok(()) })
        }));
        assert!(second.is_err());
        assert_eq!(storage.get(), Some(&19));
    }

    #[test]
    fn partial_payload_is_not_published_and_can_be_rewritten() {
        let storage = Storage::<[u8; 2]>::empty();
        let partial = |slot| {
            unsafe { elements(project(slot))[0].write(23); }
        };
        assert!(unsafe { storage.initialize(|slot| { partial(slot); Err(()) }) }.is_err());
        assert_eq!(storage.get(), None);
        assert!(catch_unwind(AssertUnwindSafe(|| unsafe {
            storage.initialize::<()>(|slot| { partial(slot); panic!("partial construction") })
        })).is_err());
        assert_eq!(storage.get(), None);
        unsafe { storage.initialize::<()>(|slot| { project(slot).write([2, 5]); Ok(()) }) }.unwrap();
        assert_eq!(storage.get(), Some(&[2, 5]));
    }

    #[test]
    fn borrow_gate_covers_shared_and_exclusive_views() {
        struct Payload<'a> {
            owned: InPlaceCell<u32>,
            loan: &'a InPlaceCell<u32>,
        }
        let storage = Storage::<Payload<'_>>::empty();
        let owner = unsafe {
            storage.initialize::<()>(|payload| {
                InPlaceCell::initialize(project(addr_of_mut!((*payload).owned)), |value| { value.write(7); });
                project(addr_of_mut!((*payload).loan)).write(&*core::ptr::addr_of!((*payload).owned));
                Ok(())
            })
        }.unwrap();
        let cell = owner.loan;
        let before = owner.owned.borrow();
        assert_eq!(*cell.borrow(), 7);
        assert!(catch_unwind(AssertUnwindSafe(|| cell.borrow_mut())).is_err());
        drop(before);
        let mut update = cell.borrow_mut();
        *update = 11;
        assert!(catch_unwind(AssertUnwindSafe(|| cell.borrow())).is_err());
        drop(update);
        assert_eq!(*cell.borrow(), 11);
    }
}

#[cfg(test)]
#[test]
fn nested_projection_initializes_dirty_storage() {
    struct Inner { tag: u8, values: [u16; 3] }
    struct Outer { prefix: u32, inner: Inner, suffix: u8 }

    let mut slot = MaybeUninit::<Outer>::uninit();
    unsafe {
        slot.as_mut_ptr().cast::<u8>().write_bytes(0xa5, size_of::<Outer>());
        crate::place_fields!(&mut slot; prefix = 17, suffix = 19);
        let inner = crate::place_field!(&mut slot, inner);
        crate::place_field!(inner, tag).write(3);
        fill(crate::place_field!(crate::place_field!(&mut slot, inner), values), 5);
        let value = slot.assume_init();
        assert_eq!((value.prefix, value.inner.tag, value.inner.values, value.suffix), (17, 3, [5; 3], 19));
    }
}
